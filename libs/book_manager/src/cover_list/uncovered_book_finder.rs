//! 표지가 없는 책을 제한된 시간·페이지 수 안에서 조회한다.
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::CoverPageOpts;
use crate::{BookManager, BookManagerDeps, MAX_CATEGORY_PAGE_SIZE};
use book_model::book_metadata::Book;
use cover_manager::cover_status::{CoverStatusCache, has_cover_like_image, has_official_cover};

/// 표지 목록 한 쪽. `items`는 (대표 책, 작품 디렉터리 이름 또는 "")이다.
/// `total`은 표지 목록에서만 채운다. 미표지 목록은 전체를 훑지 않으므로 모른다.
/// `fallbacks`는 대표 책 ID별로, 대표 커버를 못 만들 때 차례로 쓸 같은 작품의 다른 권이다.
#[derive(Debug, Clone, Default)]
pub struct CoverPage {
    pub items: Vec<(Book, String)>,
    pub total: Option<usize>,
    pub next_cursor: Option<String>,
    pub fallbacks: HashMap<i64, Vec<Book>>,
}
pub type CoverBooksPager = Arc<dyn Fn(CoverPageOpts) -> Pin<Box<dyn Future<Output = Result<CoverPage, String>> + Send>> + Send + Sync>;

#[derive(Clone)]
struct Options {
    pager: Option<CoverBooksPager>,
    budget_seconds: f64,
    max_pages: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self { pager: None, budget_seconds: 10.0, max_pages: 20 }
    }
}

struct ScanSlots(tokio::sync::Semaphore);
impl Default for ScanSlots {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(BookManager::UNCOVERED_MAX_CONCURRENT_SCANS))
    }
}

impl BookManagerDeps {
    fn uncovered_options(&self) -> Options {
        self.ext.get::<Options>().map(|v| (*v).clone()).unwrap_or_default()
    }

    pub fn with_cover_books_pager(self, pager: CoverBooksPager) -> Self {
        let options = Options { pager: Some(pager), ..self.uncovered_options() };
        self.with_ext(options)
    }
    pub fn with_uncovered_scan_budget_seconds(self, seconds: f64) -> Self {
        let options = Options { budget_seconds: seconds, ..self.uncovered_options() };
        self.with_ext(options)
    }
    pub fn with_uncovered_max_scan_pages(self, pages: usize) -> Self {
        let options = Options { max_pages: pages.max(1), ..self.uncovered_options() };
        self.with_ext(options)
    }
}

/// PDF 판정은 한 번에 하나씩 돈다.
static PDF_LOCK: Mutex<()> = Mutex::new(());

/// 권마다 정식 표지가 있는지. 판정하지 못하면 `None`이다.
fn cover_flags(books: &[Book]) -> Vec<Option<bool>> {
    let cache = CoverStatusCache::new();
    books
        .iter()
        .map(|book| match cache.get_or_compute(&book.file_path, &|| has_official_cover(&book.file_path, &book.file_type, &PDF_LOCK)) {
            Ok(covered) => Some(covered),
            Err(error) => {
                log::warn!("Cover status failed for {}: {error}", book.file_path.display());
                None
            }
        })
        .collect()
}

/// 미표지로 볼 권. 판정하지 못한 권은 미표지 목록에 올리지 않는다.
fn flags(books: &[Book]) -> Vec<bool> {
    cover_flags(books).into_iter().map(|covered| covered == Some(false)).collect()
}

/// 첫 화면에 표지로 보여 줄 만한 권. 긴 세로 컷(웹툰)만 빼므로 정식 표지 판정보다 느슨하다. 판정하지 못한 권은 뺀다.
/// 기준이 정식 표지와 달라 `cover_status` 캐시를 쓰지 않는다.
fn cover_like_flags(books: &[Book]) -> Vec<bool> {
    books
        .iter()
        .map(|book| {
            has_cover_like_image(&book.file_path, &book.file_type, &PDF_LOCK).unwrap_or_else(|error| {
                log::warn!("Cover image check failed for {}: {error}", book.file_path.display());
                false
            })
        })
        .collect()
}

/// 스캔이 남길 권.
#[derive(Clone, Copy)]
enum ScanKeep {
    /// 커버 목록에서 정식 표지가 없는 권.
    Uncovered,
    /// 최신 만화에서 대표 권 첫 이미지가 표지 모양(긴 세로 컷이 아님)인 작품.
    CoveredLatestComics,
}

impl BookManager {
    pub const UNCOVERED_MAX_CONCURRENT_SCANS: usize = 2;

    pub fn uncovered_flags(&self, books: &[Book]) -> Vec<bool> {
        flags(books)
    }

    pub async fn get_uncovered_books_paged(&self, opts: CoverPageOpts) -> Result<CoverPage, String> {
        self.scan_cover_pages(opts, ScanKeep::Uncovered).await
    }

    /// 최신 만화 중 대표 권 첫 이미지가 표지 모양(긴 세로 컷이 아님)인 것만 최신순으로 모은다. 미표지 목록과 같은 시간·페이지 상한을 쓴다.
    pub async fn get_covered_latest_comic_covers(&self, opts: CoverPageOpts) -> Result<CoverPage, String> {
        self.scan_cover_pages(opts, ScanKeep::CoveredLatestComics).await
    }

    async fn scan_cover_pages(&self, mut opts: CoverPageOpts, keep: ScanKeep) -> Result<CoverPage, String> {
        opts.size = opts.size.clamp(1, MAX_CATEGORY_PAGE_SIZE as usize);
        let options = self.ext::<Options>().map(|v| (*v).clone()).unwrap_or_default();
        let start = Instant::now();
        let slots = self.state::<ScanSlots>();
        let _permit = slots.0.acquire().await.expect("private semaphore stays open");
        let mut items = Vec::new();
        let mut fallbacks = HashMap::new();
        let mut next = None;
        for _ in 0..options.max_pages {
            let page = match (&options.pager, keep) {
                (Some(pager), _) => pager(opts.clone()).await,
                (None, ScanKeep::Uncovered) => self.get_cover_books_paged(opts.clone()).await,
                (None, ScanKeep::CoveredLatestComics) => self.get_latest_comic_covers(opts.clone()).await,
            }?;
            let books: Vec<Book> = page.items.iter().map(|(book, _)| book.clone()).collect();
            let kept = tokio::task::spawn_blocking(move || match keep {
                ScanKeep::Uncovered => flags(&books),
                ScanKeep::CoveredLatestComics => cover_like_flags(&books),
            })
            .await
            .map_err(|error| format!("표지 판정 실패: {error}"))?;
            let mut page_fallbacks = page.fallbacks;
            for (entry, kept) in page.items.into_iter().zip(kept) {
                // 크기를 넘겨도 버리지 않는다. 커서는 이미 이 페이지 뒤로 넘어가서 버리면 다시 못 받는다.
                if !kept {
                    continue;
                }
                // 미표지 목록은 표지 없는 권을 찾는 화면이라 다른 권 커버로 대체하지 않는다.
                if matches!(keep, ScanKeep::CoveredLatestComics)
                    && let Some(others) = page_fallbacks.remove(&entry.0.book_id)
                {
                    fallbacks.insert(entry.0.book_id, others);
                }
                items.push(entry);
            }
            next = page.next_cursor;
            if next.as_deref().is_none_or(str::is_empty) || items.len() >= opts.size || start.elapsed().as_secs_f64() > options.budget_seconds {
                break;
            }
            opts.cursor = next.clone();
        }
        Ok(CoverPage { items, total: None, next_cursor: next, fallbacks })
    }
}
