//! 커버 목록과 표지 썸네일 응답.
//!
//! 정식 표지가 없는 책만 찾는 경로는 하위 모듈 `uncovered_book_finder`에 있다.

mod cover_browse;
mod uncovered_book_finder;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::io::Cursor;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::{DynamicImage, RgbImage};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{BookManager, BookResponse, MAX_CATEGORY_PAGE_SIZE};
use book_model::book_metadata::Book;
pub use cover_browse::work_directory;
use cover_browse::{CoverEntry, CoverGroup, CoverStats, MISSING_TIME, latest_rank, merge_cover_page, plan_cover_scope, plan_latest_works};
use search_manager::{CoverFileHits, decode_category_cursor, encode_category_cursor};
use sysdeps::FsOps;
pub use uncovered_book_finder::{CoverBooksPager, CoverPage};

const COVER_GENERATION_LIMIT: usize = 10;
/// 표지가 없다는 판정 표시 파일의 확장자. 썸네일(`.jpg`)과 같은 이름에 확장자만 다르다.
pub const NO_COVER_EXTENSION: &str = "none";
/// 대표 권의 커버를 못 만들 때 화면이 차례로 시도하는 같은 작품의 다른 권 수.
const COVER_FALLBACK_COUNT: usize = 1;

struct CoverSlots(Arc<tokio::sync::Semaphore>);
impl Default for CoverSlots {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(COVER_GENERATION_LIMIT)))
    }
}

// 같은 라이브러리를 마운트한 replica도 합계 10개만 추출한다.
// 잠금 파일을 지우면 다른 inode에 잠금이 갈리므로 생성한 파일은 유지한다.
fn acquire_cover_slot(cache_dir: &Path) -> io::Result<File> {
    let dir = cache_dir.join(".generation_slots");
    std::fs::create_dir_all(&dir)?;
    let mut slots = (0..COVER_GENERATION_LIMIT).map(|slot| OpenOptions::new().read(true).append(true).create(true).open(dir.join(format!("{slot}.lock")))).collect::<io::Result<Vec<_>>>()?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        for index in 0..slots.len() {
            match slots[index].try_lock() {
                Ok(()) => return Ok(slots.swap_remove(index)),
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "커버 생성 대기 시간이 초과되었습니다"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `get_cover_books_paged` 입력.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoverPageOpts {
    /// 비어 있거나 `None`이면 라이브러리 루트다.
    pub category: Option<String>,
    pub size: usize,
    pub cursor: Option<String>,
    pub exclude_categories: Vec<String>,
}

/// 커서 한 칸(`[수정, 생성, 경로]`)이 맞는 모양인가. `null`이거나 세 칸 배열이어야 한다.
fn cursor_member(value: &Value) -> Option<Option<Vec<Value>>> {
    match value {
        Value::Null => Some(None),
        Value::Array(list) if list.len() == 3 => Some(Some(list.clone())),
        _ => None,
    }
}

/// 정렬값(JSON)을 ES 검색 인자 `(수정, 생성, 경로)`로 바꾼다. 비어 있으면(null) ES가 값 없는 문서에 주는 `i64::MIN`이다.
fn search_after_triple(values: &[Value]) -> (i64, i64, String) {
    let time = |v: &Value| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(i64::MIN);
    (time(&values[0]), time(&values[1]), values[2].as_str().map_or_else(|| values[2].to_string(), str::to_string))
}

impl BookManager {
    pub const COVER_THUMBNAIL_WIDTHS: [u32; 2] = [100, 200];
    pub const COVER_THUMBNAIL_WIDTH: u32 = 200;
    pub const COVER_JPEG_QUALITY: u8 = 85;
    pub const COVER_CACHE_VERSION: u32 = 10;

    /// EPUB 커버나 PDF 첫 쪽을 JPEG 썸네일로 돌려준다. 표지가 없거나 만들 수 없으면 404다.
    pub async fn get_cover(&self, book_id: i64, width: Option<i64>) -> BookResponse {
        let width = normalize_cover_width(width);
        log::debug!("# get_cover(book_id={book_id}, width={width})");
        let doc = match self.find_doc_async(book_id).await {
            Ok(Some(doc)) => doc,
            Ok(None) => return BookResponse::text(404, format!("Book not found: {book_id}")),
            Err(e) => return BookResponse::text(500, format!("Book lookup failed: {e}")),
        };
        let book = match self.try_make_book(book_id, &doc, 0.0) {
            Ok(book) => book,
            Err(e) => return BookResponse::text(500, format!("Book conversion failed: {e}")),
        };
        if book.file_type != "epub" && book.file_type != "pdf" {
            return BookResponse::text(404, format!("Cover not supported for type: {}", book.file_type));
        }
        let source = match self.fs.is_file(&book.file_path).and_then(|is_file| if is_file { self.fs.metadata(&book.file_path).map(Some) } else { Ok(None) }) {
            Ok(Some(meta)) => meta,
            Ok(None) => return BookResponse::text(404, format!("File not found: {}", book.file_path.display())),
            Err(e) => {
                log::error!("Cover file access failed for book_id={book_id} ({}): {e}", book.file_path.display());
                return BookResponse::text(503, format!("Storage access error ({}): {}", super::strerror(&e), book.file_path.display()));
            }
        };

        let headers = vec![("Cache-Control".to_string(), "private, max-age=86400".to_string())];
        let jpeg = |body: Vec<u8>| BookResponse { status_code: 200, media_type: Some("image/jpeg".to_string()), headers: headers.clone(), body };
        // 표지가 없다는 판정도 캐시한다. 브라우저는 404를 저장하고, 서버는 표시 파일로 추출을 건너뛴다.
        // 표지가 생기면 원본 revision이나 캐시 버전이 바뀌어 다른 이름이 되므로 이 판정은 저절로 쓰이지 않는다.
        let no_cover = || BookResponse { headers: headers.clone(), ..BookResponse::text(404, format!("Cover not found: {book_id}")) };
        let cache_dir = self.path_prefix.join(".cover_cache");
        let cache_file = cover_cache_file(&cache_dir, &book, &source, width);
        let no_cover_file = cache_file.with_extension(NO_COVER_EXTENSION);
        if let Ok(bytes) = std::fs::read(&cache_file) {
            return jpeg(bytes);
        }
        if no_cover_file.is_file() {
            return no_cover();
        }

        let (path, file_type) = (book.file_path.clone(), book.file_type.clone());
        let thumbnailer = self.thumbnailer();
        let permit = self.state::<CoverSlots>().0.clone().acquire_owned().await.expect("private semaphore stays open");
        let extracted = tokio::task::spawn_blocking(move || -> io::Result<Option<Vec<u8>>> {
            // HTTP handler가 취소되어도 추출·캐시 저장이 끝나야 슬롯이 반환된다.
            let _permit = permit;
            let _slot = acquire_cover_slot(&cache_dir)?;
            if let Ok(bytes) = std::fs::read(&cache_file) {
                return Ok(Some(bytes));
            }
            if no_cover_file.is_file() {
                return Ok(None);
            }
            let data = match thumbnailer {
                Some(extractor) => extractor.extract_cover_thumbnail(&path, &file_type, Some(width)),
                None => extract_cover_thumbnail(&path, &file_type, Some(width)),
            };
            let (target, bytes): (&Path, &[u8]) = match &data {
                Some(bytes) => (&cache_file, bytes),
                None => (&no_cover_file, b""),
            };
            if let Err(error) = std::fs::write(target, bytes) {
                log::warn!("Cover cache write failed ({}): {error}", target.display());
            }
            Ok(data)
        })
        .await;
        match extracted {
            Ok(Ok(Some(data))) => jpeg(data),
            Ok(Ok(None)) => no_cover(),
            Ok(Err(error)) => {
                log::error!("Cover generation slot failed for book_id={book_id}: {error}");
                BookResponse::text(503, "커버 생성을 잠시 후 다시 시도해 주세요")
            }
            Err(error) => {
                // 손상 파일 등은 여기로 온다. 화면은 포맷명 상자로 대체한다. 다시 시도할 수 있게 판정을 캐시하지 않는다.
                log::warn!("Cover extraction failed for book_id={book_id} ({}): {error}", book.file_path.display());
                BookResponse::text(404, format!("Cover not found: {book_id}"))
            }
        }
    }

    /// 커버 목록용 책을 최신순으로 한 페이지 조회한다. epub, pdf만 대상이다. 작품 디렉터리는 대표 한 권으로 묶는다.
    pub async fn get_cover_books_paged(&self, opts: CoverPageOpts) -> Result<CoverPage, String> {
        let category = opts.category.clone().unwrap_or_default();
        log::debug!("# get_cover_books_paged(category='{category}', size={}, cursor={:?}, exclude_categories={:?})", opts.size, opts.cursor, opts.exclude_categories);
        self.cover_page(opts, move |stats, excluded| plan_cover_scope(stats, &category, excluded)).await
    }

    /// 최신 만화를 최신순으로 한 페이지 조회한다. 작품 디렉터리(`숫자_이름/작품`)는 대표 한 권으로 묶는다.
    /// 대표 권은 커버 목록과 같은 규칙으로 작품 전체에서 고르고, 작품 순서는 작품 안의 가장 최근 시각이다.
    pub async fn get_latest_comic_covers(&self, opts: CoverPageOpts) -> Result<CoverPage, String> {
        log::debug!("# get_latest_comic_covers(size={}, cursor={:?}, exclude_categories={:?})", opts.size, opts.cursor, opts.exclude_categories);
        self.cover_page(opts, plan_latest_works).await
    }

    /// 카테고리가 속한 작품 디렉터리(`숫자_이름/작품`)의 대표 권과 작품명. 작품 디렉터리가 아니거나 권이 없으면 `None`이다.
    /// 대표 권은 최신 만화 목록과 같은 규칙(경로순 첫 권)으로 고른다.
    pub async fn get_work_cover(&self, category: &str, exclude_categories: &[String]) -> Result<Option<(Book, String)>, String> {
        let Some((key, name)) = work_directory(category) else { return Ok(None) };
        let (keys, excluded) = (vec![key.clone()], exclude_categories.to_vec());
        let representatives = self.blocking(move |es| es.search_group_representatives(&keys, &excluded)).await.map_err(|e| e.to_string())?;
        Ok(self.group_cover_books(representatives.get(&key).map_or(&[][..], Vec::as_slice))?.map(|(book, _)| (book, name)))
    }

    /// 계획(`plan`)이 나눈 작품 묶음과 개별 파일을 최신순으로 합쳐 한 페이지를 만든다.
    async fn cover_page(&self, opts: CoverPageOpts, plan: impl FnOnce(&CoverStats, &[String]) -> (Vec<String>, Vec<CoverGroup>)) -> Result<CoverPage, String> {
        let invalid = || Err("invalid cursor".to_string());
        let cursor = opts.cursor.clone().unwrap_or_default();
        let size = opts.size.clamp(1, MAX_CATEGORY_PAGE_SIZE as usize);
        let (mut group_after, mut file_after): (Option<Vec<Value>>, Option<Vec<Value>>) = (None, None);
        if !cursor.is_empty() {
            let Some(Value::Array(decoded)) = decode_category_cursor(&cursor).map(Value::Array) else { return invalid() };
            let [group, file] = &decoded[..] else { return invalid() };
            let (Some(g), Some(f)) = (cursor_member(group), cursor_member(file)) else { return invalid() };
            (group_after, file_after) = (g, f);
        }
        let excluded = opts.exclude_categories.clone();

        let stats_result = self.blocking(|es| es.aggregate_cover_categories()).await;
        let stats: CoverStats = match stats_result {
            Ok(stats) => stats
                .into_iter()
                .map(|(name, (count, updated, created))| {
                    let optional = |v: f64| (v > MISSING_TIME).then_some(v);
                    (name, (count as u64, optional(updated), optional(created)))
                })
                .collect(),
            Err(e) => return Err(e.to_string()),
        };
        let (file_categories, groups) = plan(&stats, &excluded);
        let remaining: Vec<CoverGroup> = match &group_after {
            Some(after) => {
                let rank_after = latest_rank(after[0].as_f64(), after[1].as_f64(), after[2].as_str().unwrap_or(""));
                groups.iter().filter(|g| g.rank() > rank_after).cloned().collect()
            }
            None => groups.clone(),
        };
        let (cats, excl, after, take) = (file_categories, excluded.clone(), file_after.as_deref().map(search_after_triple), size as i64);
        let CoverFileHits { hits: files, total: files_total } = match self.blocking(move |es| es.search_cover_files_paged(&cats, take, after, &excl)).await {
            Ok(result) => result,
            Err(e) => return Err(e.to_string()),
        };
        let page_groups: Vec<CoverGroup> = remaining.iter().take(size).cloned().collect();
        let (entries, groups_used, files_used) = merge_cover_page(&page_groups, &files, size);
        let used_groups: Vec<&CoverGroup> = entries.iter().filter_map(|e| if let CoverEntry::Group(g) = e { Some(g) } else { None }).collect();
        let (keys, excl) = (used_groups.iter().map(|g| g.key.clone()).collect::<Vec<_>>(), excluded.clone());
        let representatives: HashMap<String, Vec<(i64, Value)>> = match self.blocking(move |es| es.search_group_representatives(&keys, &excl)).await {
            Ok(r) => r,
            Err(e) => return Err(e.to_string()),
        };

        let mut items: Vec<(Book, String)> = Vec::new();
        let mut fallbacks: HashMap<i64, Vec<Book>> = HashMap::new();
        for entry in &entries {
            match entry {
                CoverEntry::File(hit) => match self.try_make_book(hit.id, &hit.source, 0.0) {
                    Ok(book) => items.push((book, String::new())),
                    Err(error) => return Err(error),
                },
                CoverEntry::Group(group) => {
                    if let Some((book, others)) = self.group_cover_books(representatives.get(&group.key).map_or(&[][..], Vec::as_slice))? {
                        if !others.is_empty() {
                            fallbacks.insert(book.book_id, others);
                        }
                        items.push((book, group.name.clone()));
                    }
                }
            }
        }
        let next_group_after = used_groups.last().map(|g| Value::Array(g.cursor_values())).or_else(|| group_after.clone().map(Value::Array)).unwrap_or(Value::Null);
        let next_file_after = if files_used > 0 { Value::Array(files[files_used - 1].sort.clone()) } else { file_after.clone().map(Value::Array).unwrap_or(Value::Null) };
        let has_more = remaining.len() > groups_used || files_used < files.len() || files.len() == size;
        let next_cursor = has_more.then(|| encode_category_cursor(&[next_group_after, next_file_after]));
        Ok(CoverPage { items, total: Some(groups.len() + files_total.max(0) as usize), next_cursor, fallbacks })
    }

    /// 작품 디렉터리의 대표 후보를 (대표 책, 대체 책들)로 만든다. 후보가 없으면 `None`이다.
    /// 후보는 파일 경로순이다. 일련번호를 자릿수 맞춰 붙이므로 맨 앞이 첫 회차이고, 그 권이 대표다.
    /// 대표 문서가 깨졌으면 오류다. 대체 문서가 깨졌으면 그 권만 빼고 로그를 남긴다.
    fn group_cover_books(&self, hits: &[(i64, Value)]) -> Result<Option<(Book, Vec<Book>)>, String> {
        let mut candidates = hits.iter().take(1 + COVER_FALLBACK_COUNT);
        let Some((book_id, doc)) = candidates.next() else { return Ok(None) };
        let representative = self.try_make_book(*book_id, doc, 0.0)?;
        let others = candidates.filter_map(|(id, doc)| self.try_make_book(*id, doc, 0.0).map_err(|error| log::warn!("대체 커버 후보를 건너뛴다(book_id={id}): {error}")).ok()).collect();
        Ok(Some((representative, others)))
    }
}

/// 표지 썸네일 캐시 파일 경로. `get_cover`가 이 이름으로 쓰고 읽는다.
/// book_id는 재사용 가능한 inode다. 경로와 원본 revision까지 구분해 다른 책의 표지를 피한다. ctime은 mtime을 보존한 덮어쓰기도 잡는다.
pub fn cover_cache_file(cache_dir: &Path, book: &Book, source: &std::fs::Metadata, width: u32) -> PathBuf {
    let source_key = format!(
        "[{}, {}, {}, {}, {}, {}, {}]",
        serde_json::to_string(&book.file_path.to_string_lossy()).unwrap_or_default(),
        serde_json::to_string(&book.file_type).unwrap_or_default(),
        source.dev(),
        source.ino(),
        source.size(),
        source.mtime() * 1_000_000_000 + source.mtime_nsec(),
        source.ctime() * 1_000_000_000 + source.ctime_nsec()
    );
    let digest = Sha256::digest(source_key.as_bytes());
    let revision: String = digest.iter().map(|b| format!("{b:02x}")).collect::<String>().chars().take(32).collect();
    cache_dir.join(format!("{}.v{}.w{width}.{revision}.jpg", book.book_id, BookManager::COVER_CACHE_VERSION))
}

/// 표지 썸네일 캐시 파일이 어느 폭으로든 있는가. 원본은 stat만 하고 내용은 읽지 않는다.
fn has_cover_cache(fs: &dyn FsOps, path_prefix: &Path, book: &Book) -> bool {
    let Ok(source) = fs.metadata(&book.file_path) else { return false };
    let cache_dir = path_prefix.join(".cover_cache");
    source.is_file() && BookManager::COVER_THUMBNAIL_WIDTHS.iter().any(|&width| cover_cache_file(&cache_dir, book, &source, width).is_file())
}

/// 허용한 썸네일 폭만 통과시킨다. 임의 값이 캐시 파일을 무한히 늘리지 못하게 한다.
pub fn normalize_cover_width(width: Option<i64>) -> u32 {
    match width {
        Some(w) if BookManager::COVER_THUMBNAIL_WIDTHS.iter().any(|&allowed| i64::from(allowed) == w) => w as u32,
        _ => BookManager::COVER_THUMBNAIL_WIDTH,
    }
}

/// EPUB 표지 멤버 찾기(`find_epub_cover_member`).
/// EPUB 표지 이미지나 PDF 앞쪽 표지 쪽을 JPEG 썸네일로 만든다. 만들 수 없으면 `None`이다.
pub fn extract_cover_thumbnail(file_path: &Path, file_type: &str, width: Option<u32>) -> Option<Vec<u8>> {
    let width = normalize_cover_width(width.map(i64::from));
    match file_type {
        "epub" => cover_manager::epub_cover::extract_epub_thumbnail(file_path, Some(width)),
        "pdf" => cover_manager::pdf_cover::render_pdf_cover(file_path).and_then(|img| encode_cover_jpeg(&img, width)),
        _ => None,
    }
}

/// `thumbnail((width, width * 10))`: 상자 안에 비율을 지켜 줄이고(키우지 않는다) JPEG로 쓴다.
fn encode_cover_jpeg(img: &RgbImage, width: u32) -> Option<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    let (bound_w, bound_h) = (width, width * 10);
    let resized = if w <= bound_w && h <= bound_h {
        DynamicImage::ImageRgb8(img.clone())
    } else {
        let scale = (f64::from(bound_w) / f64::from(w)).min(f64::from(bound_h) / f64::from(h));
        let (nw, nh) = (((f64::from(w) * scale).round() as u32).max(1), ((f64::from(h) * scale).round() as u32).max(1));
        DynamicImage::ImageRgb8(image::imageops::resize(img, nw, nh, image::imageops::FilterType::Lanczos3))
    };
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), BookManager::COVER_JPEG_QUALITY);
    resized.write_with_encoder(encoder).ok()?;
    Some(out)
}
