//! 표지 판정, MySQL cache, 목록 조회 계약.

// 공통 모듈은 container.rs가 한 번만 올린다. 여기서 다시 올리면 MySQL 컨테이너·DB_LOCK이 두 벌이 되어
// 도중에 TM_MYSQL_*가 두 번째 컨테이너로 바뀌고 다른 테스트가 엉뚱한 DB를 읽는다.
use crate::{common, mysql_fixture};
use auth_manager::auth_service::Claims;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use book_manager::book_metadata::Book as CoverBook;
use book_manager::{BookManager, BookManagerDeps, CoverBooksPager, CoverPage, CoverPageOpts};
use common::{
    epub::{EpubSpec, make_epub},
    es_fake::FakeEsManager,
    image::solid,
    pdf::{write_blank_pdf, write_image_pdf},
};
use cover_manager::cover_status::{CoverStatusCache, STANDARD_COVER_SIZES, has_cover_like_image, has_official_cover, pdf_first_image_size};
use serde_json::json;

static LOCK: Mutex<()> = Mutex::new(());

#[test]
fn cache_invalidates_when_file_metadata_changes_and_does_not_store_errors() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("file.pdf");
    std::fs::write(&file, b"same").unwrap();
    let cache = CoverStatusCache::new();
    assert!(!cache.get_or_compute(&file, &|| Ok(false)).unwrap());
    let now = std::fs::metadata(&file).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(now + Duration::from_secs(1)).unwrap();
    assert!(cache.get_or_compute(&file, &|| Err("decode failed".into())).is_err());
    assert!(cache.get_or_compute(&file, &|| Ok(true)).unwrap());
    assert!(CoverStatusCache::new().get_or_compute(&file, &|| panic!("persisted row should be reused")).unwrap());
}

#[test]
fn cache_rejects_a_missing_file_before_opening_mysql() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = CoverStatusCache::new();
    assert!(cache.get_or_compute(&tmp.path().join("missing"), &|| panic!("no file")).is_err());
}

#[test]
fn pdf_uses_first_drawn_image_not_first_resource() {
    use lopdf::{Object, Stream, dictionary};
    let tmp = tempfile::tempdir().unwrap();
    let pdf = make_pdf(&tmp.path().join("order.pdf"), Some((480, 623)));
    common::pdf::edit_pdf(&pdf, |doc| {
        let unused = doc.add_object(Stream::new(dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>11,"Height"=>22}, vec![]));
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let objects = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap().get_mut(b"XObject").unwrap().as_dict_mut().unwrap();
        let drawn = objects.get(b"Im0").unwrap().clone();
        *objects = dictionary! {"FirstButUnused"=>Object::Reference(unused),"Im0"=>drawn};
    });
    assert_eq!(pdf_first_image_size(&pdf, &LOCK).unwrap(), Some((480, 623)));
}

#[test]
fn inline_image_counts_without_xobject_resources() {
    use lopdf::{
        Object, Stream,
        content::{Content, Operation},
        dictionary,
    };
    let tmp = tempfile::tempdir().unwrap();
    let pdf = tmp.path().join("inline.pdf");
    let mut fixture = common::pdf::PdfBuilder::new();
    let page = fixture.add_page(480, 623);
    let image = Stream::new(dictionary! {"W"=>480,"H"=>623,"BPC"=>8,"CS"=>"RGB"}, vec![42; 480 * 623 * 3]);
    let data = Content { operations: vec![Operation::new("BI", vec![Object::Stream(image)])] }.encode().unwrap();
    fixture.content(page, &data);
    fixture.save(&pdf);
    assert_eq!(pdf_first_image_size(&pdf, &LOCK).unwrap(), Some((480, 623)));
    assert!(has_official_cover(&pdf, "pdf", &LOCK).unwrap());
}

#[test]
fn pdf_cover_status_handles_tree_errors_and_inherited_resources() {
    use lopdf::Object;

    let tmp = tempfile::tempdir().unwrap();
    let inherited = make_pdf(&tmp.path().join("inherited.pdf"), Some((480, 623)));
    common::pdf::edit_pdf(&inherited, |doc| {
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let resources = page.remove(b"Resources").unwrap();
        let parent = page.get(b"Parent").unwrap().as_reference().unwrap();
        doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap().set("Resources", resources);
    });
    assert_eq!(pdf_first_image_size(&inherited, &LOCK).unwrap(), Some((480, 623)));

    let cyclic = make_pdf(&tmp.path().join("cycle.pdf"), None);
    common::pdf::edit_pdf(&cyclic, |doc| {
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.remove(b"Resources");
        page.set("Parent", Object::Reference(page_id));
    });
    assert!(pdf_first_image_size(&cyclic, &LOCK).unwrap_err().contains("순환"));

    let no_tree_links = make_pdf(&tmp.path().join("no-tree-links.pdf"), None);
    common::pdf::edit_pdf(&no_tree_links, |doc| {
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.remove(b"Resources");
        page.remove(b"Parent");
        page.set("Contents", Object::Null);
    });
    assert_eq!(pdf_first_image_size(&no_tree_links, &LOCK).unwrap(), None);
}

#[test]
fn pdf_cover_status_skips_non_images_and_rejects_zero_sized_inline_images() {
    use lopdf::{
        Object, Stream,
        content::{Content, Operation},
        dictionary,
    };

    let tmp = tempfile::tempdir().unwrap();
    let non_image = make_pdf(&tmp.path().join("form.pdf"), Some((480, 623)));
    common::pdf::edit_pdf(&non_image, |doc| {
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let resources = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
        let xobjects = resources.get_mut(b"XObject").unwrap().as_dict_mut().unwrap();
        let image_id = xobjects.get(b"Im0").unwrap().as_reference().unwrap();
        doc.get_object_mut(image_id).unwrap().as_stream_mut().unwrap().dict.set("Subtype", "Form");
        let content = doc.add_object(Stream::new(dictionary! {}, b"/Im0 Do".to_vec()));
        doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap().set("Contents", content);
    });
    assert_eq!(pdf_first_image_size(&non_image, &LOCK).unwrap(), None);

    let zero_image = tmp.path().join("zero-inline.pdf");
    let mut fixture = common::pdf::PdfBuilder::new();
    let page = fixture.add_page(10, 10);
    let image = Stream::new(dictionary! {"W"=>0,"H"=>10,"BPC"=>8,"CS"=>"RGB"}, vec![]);
    fixture.content(page, &Content { operations: vec![Operation::new("BI", vec![Object::Stream(image)])] }.encode().unwrap());
    fixture.save(&zero_image);
    assert!(pdf_first_image_size(&zero_image, &LOCK).unwrap_err().contains("0입니다"));
}

#[test]
fn pdf_first_image_size_rejects_invalid_documents_and_page_content() {
    use lopdf::Document;

    let tmp = tempfile::tempdir().unwrap();
    let invalid = tmp.path().join("invalid.pdf");
    std::fs::write(&invalid, b"not a PDF").unwrap();
    assert!(pdf_first_image_size(&invalid, &LOCK).is_err());

    let empty = tmp.path().join("empty.pdf");
    Document::with_version("1.5").save(&empty).unwrap();
    assert_eq!(pdf_first_image_size(&empty, &LOCK).unwrap(), None);

    let invalid_resources = make_pdf(&tmp.path().join("invalid-resources.pdf"), None);
    common::pdf::edit_pdf(&invalid_resources, |doc| {
        let page_id = doc.get_pages()[&1];
        doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap().set("Resources", 42);
    });
    assert!(pdf_first_image_size(&invalid_resources, &LOCK).is_err());
}

#[test]
fn default_cover_cache_can_be_constructed_without_connecting() {
    let _cache = CoverStatusCache::default();
}

fn make_pdf(path: &Path, size: Option<(u32, u32)>) -> PathBuf {
    match size {
        None => write_blank_pdf(path, 100, 100),
        Some((w, h)) => write_image_pdf(path, &[solid(w, h, [30, 30, 200])]),
    }
    path.to_path_buf()
}

#[test]
fn test_pdf_with_standard_cover_size_is_covered() {
    let mut sizes = STANDARD_COVER_SIZES.to_vec();
    sizes.sort();
    for size in sizes {
        let tmp = tempfile::tempdir().unwrap();
        let pdf = make_pdf(&tmp.path().join("a.pdf"), Some(size));

        assert_eq!(pdf_first_image_size(&pdf, &LOCK).unwrap(), Some(size), "size={size:?}");
        assert!(has_official_cover(&pdf, "pdf", &LOCK).unwrap(), "size={size:?}");
    }
}

#[test]
fn test_pdf_with_other_first_image_is_uncovered() {
    let tmp = tempfile::tempdir().unwrap();
    let pdf = make_pdf(&tmp.path().join("a.pdf"), Some((690, 1600)));

    assert!(!has_official_cover(&pdf, "pdf", &LOCK).unwrap());
}

#[test]
fn test_pdf_without_image_is_uncovered() {
    let tmp = tempfile::tempdir().unwrap();
    let pdf = make_pdf(&tmp.path().join("a.pdf"), None);

    assert_eq!(pdf_first_image_size(&pdf, &LOCK).unwrap(), None);
    assert!(!has_official_cover(&pdf, "pdf", &LOCK).unwrap());
}

#[test]
fn test_unsupported_type_is_not_reported_uncovered() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(has_official_cover(&tmp.path().join("a.txt"), "txt", &LOCK).unwrap());
}

#[test]
fn test_cache_reuses_result_until_file_changes() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let pdf = make_pdf(&tmp.path().join("a.pdf"), Some((690, 1600)));
    let cache = CoverStatusCache::new();
    let calls = AtomicUsize::new(0);

    let compute = || {
        calls.fetch_add(1, Ordering::SeqCst);
        has_official_cover(&pdf, "pdf", &LOCK)
    };

    assert!(!cache.get_or_compute(&pdf, &compute).unwrap());
    assert!(!cache.get_or_compute(&pdf, &compute).unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    make_pdf(&pdf, Some((480, 623)));
    assert!(cache.get_or_compute(&pdf, &compute).unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// 구 `BookManager::without_es(path)`. ES는 쓰지 않으므로 빈 `FakeEsManager`를 넘긴다.
fn deps(tmp: &Path) -> BookManagerDeps {
    BookManagerDeps::new(tmp.to_path_buf(), FakeEsManager::new())
}

fn make_manager(tmp: &Path) -> BookManager {
    BookManager::with_deps(deps(tmp))
}

fn book(name: &str, tmp: &Path, size: (u32, u32)) -> CoverBook {
    common::setup_env();
    CoverBook::new(1, &json!({"category":"", "title":name, "author":"", "file_path":make_pdf(&tmp.join(name),Some(size)), "file_type":"pdf", "file_size":0, "updated_time":"2026-01-01T00:00:00"}), 0.0)
}

fn opts(size: Option<usize>, cursor: Option<&str>) -> CoverPageOpts {
    CoverPageOpts { size: size.unwrap_or(60), cursor: cursor.map(str::to_string), ..Default::default() }
}

/// 원본 테스트의 `(항목, 전체 수, 다음 커서, 오류)` 쪽.
type RawPage = (Vec<(CoverBook, String)>, usize, Option<String>, Option<String>);

fn page(raw: RawPage) -> Result<CoverPage, String> {
    let (items, total, next_cursor, error) = raw;
    error.map_or(Ok(CoverPage { items, total: Some(total), next_cursor, ..CoverPage::default() }), Err)
}

/// 미표지 목록 결과를 원본 테스트 모양으로 펼친 것. 전체 수는 모르면 `None`이다.
type Unpaged = (Vec<(CoverBook, String)>, Option<usize>, Option<String>, Option<String>);

/// `Result<CoverPage, _>`를 원본 테스트의 `(항목, 전체 수, 다음 커서, 오류)`로 펼친다.
fn unpage(result: Result<CoverPage, String>) -> Unpaged {
    match result {
        Ok(page) => (page.items, page.total, page.next_cursor, None),
        Err(error) => (Vec::new(), None, None, Some(error)),
    }
}

/// 스크립트한 페이지를 차례로 돌려주고, 받은 커서를 기록하는 pager.
fn scripted(pages: Vec<RawPage>) -> (CoverBooksPager, Arc<Mutex<Vec<Option<String>>>>) {
    let queue = Arc::new(Mutex::new(VecDeque::from(pages)));
    let cursors = Arc::new(Mutex::new(Vec::new()));
    let (q, c) = (queue.clone(), cursors.clone());
    let pager: CoverBooksPager = Arc::new(move |opts: CoverPageOpts| {
        c.lock().unwrap().push(opts.cursor);
        let raw = q.lock().unwrap().pop_front().expect("스크립트한 페이지를 모두 썼다");
        Box::pin(async move { page(raw) })
    });
    (pager, cursors)
}

fn names(items: &[(CoverBook, String)]) -> Vec<&str> {
    items.iter().map(|entry| entry.0.title.as_str()).collect()
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_uncovered_page_collects_across_scan_pages_and_keeps_scan_cursor() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let covered = book("covered.pdf", tmp.path(), (480, 623));
    let plain1 = book("plain1.pdf", tmp.path(), (690, 1600));
    let plain2 = book("plain2.pdf", tmp.path(), (690, 1600));
    let (pager, cursors) = scripted(vec![(vec![(covered, String::new()), (plain1, String::new())], 3, Some("c1".into()), None), (vec![(plain2, String::new())], 3, Some("c2".into()), None)]);
    let manager = BookManager::with_deps(deps(tmp.path()).with_cover_books_pager(pager));

    let (items, total, next_cursor, error) = unpage(manager.get_uncovered_books_paged(opts(Some(2), None)).await);

    assert_eq!(error, None);
    assert_eq!(names(&items), ["plain1.pdf", "plain2.pdf"]);
    assert_eq!(total, None);
    assert_eq!(next_cursor.as_deref(), Some("c2"));
    assert_eq!(cursors.lock().unwrap()[1].as_deref(), Some("c1"));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_uncovered_page_ends_when_list_ends() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let covered = book("covered.pdf", tmp.path(), (480, 623));
    let (pager, _cursors) = scripted(vec![(vec![(covered, String::new())], 1, None, None)]);
    let manager = BookManager::with_deps(deps(tmp.path()).with_cover_books_pager(pager));

    let (items, total, next_cursor, error) = unpage(manager.get_uncovered_books_paged(opts(Some(5), None)).await);

    assert!(items.is_empty());
    assert_eq!((total, next_cursor, error), (None, None, None));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_uncovered_page_stops_at_budget_even_without_items() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let covered = book("covered.pdf", tmp.path(), (480, 623));
    let (pager, cursors) = scripted(vec![(vec![(covered.clone(), String::new())], 9, Some("c1".into()), None), (vec![(covered, String::new())], 9, Some("c2".into()), None)]);
    let manager = BookManager::with_deps(deps(tmp.path()).with_uncovered_scan_budget_seconds(-1.0).with_cover_books_pager(pager));

    let (items, _total, next_cursor, error) = unpage(manager.get_uncovered_books_paged(opts(Some(5), None)).await);

    assert!(items.is_empty());
    assert_eq!((next_cursor.as_deref(), error), (Some("c1"), None));
    assert_eq!(cursors.lock().unwrap().len(), 1);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_uncovered_page_stops_at_page_cap_and_returns_resume_cursor() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    let tmp = tempfile::tempdir().unwrap();
    let covered = book("covered.pdf", tmp.path(), (480, 623));
    let (pager, cursors) = scripted(vec![
        (vec![(covered.clone(), String::new())], 9, Some("c1".into()), None),
        (vec![(covered.clone(), String::new())], 9, Some("c2".into()), None),
        (vec![(covered, String::new())], 9, Some("c3".into()), None),
    ]);
    let manager = BookManager::with_deps(deps(tmp.path()).with_uncovered_max_scan_pages(2).with_cover_books_pager(pager));

    let (items, _total, next_cursor, _error) = unpage(manager.get_uncovered_books_paged(opts(Some(5), None)).await);

    assert!(items.is_empty());
    assert_eq!(next_cursor.as_deref(), Some("c2"));
    assert_eq!(cursors.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn test_uncovered_scans_run_at_most_two_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let (r, p) = (running.clone(), peak.clone());
    let slow_page: CoverBooksPager = Arc::new(move |_cursor| {
        let (r, p) = (r.clone(), p.clone());
        Box::pin(async move {
            let now = r.fetch_add(1, Ordering::SeqCst) + 1;
            p.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            r.fetch_sub(1, Ordering::SeqCst);
            Ok(CoverPage::default())
        })
    });
    let manager = Arc::new(BookManager::with_deps(deps(tmp.path()).with_cover_books_pager(slow_page)));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let manager = manager.clone();
        tasks.spawn(async move { manager.get_uncovered_books_paged(opts(None, None)).await });
    }
    while let Some(result) = tasks.join_next().await {
        result.unwrap().unwrap();
    }

    assert_eq!(peak.load(Ordering::SeqCst), BookManager::UNCOVERED_MAX_CONCURRENT_SCANS);
}

#[tokio::test]
async fn test_uncovered_page_passes_through_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let (pager, _cursors) = scripted(vec![(Vec::new(), 0, None, Some("invalid cursor".into()))]);
    let manager = BookManager::with_deps(deps(tmp.path()).with_cover_books_pager(pager));

    let (items, total, next_cursor, error) = unpage(manager.get_uncovered_books_paged(opts(None, Some("x"))).await);

    assert!(items.is_empty());
    assert_eq!((total, next_cursor, error.as_deref()), (None, None, Some("invalid cursor")));
}

#[test]
fn test_unreadable_file_is_not_reported_uncovered() {
    let tmp = tempfile::tempdir().unwrap();
    let mut broken = book("exists.pdf", tmp.path(), (480, 623));
    broken.file_path = tmp.path().join("missing.pdf");
    let manager = make_manager(tmp.path());

    assert_eq!(manager.uncovered_flags(&[broken]), [false]);
}

#[test]
fn test_pdf_without_pages_has_no_first_image() {
    let tmp = tempfile::tempdir().unwrap();
    let pdf = tmp.path().join("empty.pdf");
    common::pdf::PdfBuilder::new().save(&pdf);
    assert_eq!(pdf_first_image_size(&pdf, &LOCK).unwrap(), None);
    assert!(!has_official_cover(&pdf, "pdf", &LOCK).unwrap());
}

#[test]
fn test_epub_is_judged_by_cover_metadata() {
    for cover in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let path = make_epub(&tmp.path().join("book.epub"), &EpubSpec::cover("3.0", cover));

        assert_eq!(has_official_cover(&path, "epub", &LOCK).unwrap(), cover, "cover={cover}");
    }
}

#[test]
fn test_cover_like_image_excludes_only_tall_strips() {
    let tmp = tempfile::tempdir().unwrap();
    // 정식 표지 크기가 아니어도 표지 모양이면 참이다. 세로가 가로의 2배 이상이면 웹툰 컷으로 본다.
    for (size, expected) in [((580, 838), true), ((480, 623), true), ((690, 1379), true), ((690, 1380), false), ((720, 6023), false)] {
        let path = make_pdf(&tmp.path().join(format!("{}x{}.pdf", size.0, size.1)), Some(size));
        assert_eq!(has_cover_like_image(&path, "pdf", &LOCK).unwrap(), expected, "size={size:?}");
    }
    assert!(!has_cover_like_image(&make_pdf(&tmp.path().join("blank.pdf"), None), "pdf", &LOCK).unwrap());
    for cover in [false, true] {
        let path = make_epub(&tmp.path().join(format!("{cover}.epub")), &EpubSpec::cover("3.0", cover));
        assert_eq!(has_cover_like_image(&path, "epub", &LOCK).unwrap(), cover, "cover={cover}");
    }
    assert!(!has_cover_like_image(&tmp.path().join("a.zip"), "zip", &LOCK).unwrap());
    assert!(has_cover_like_image(&tmp.path().join("missing.pdf"), "pdf", &LOCK).is_err());
    assert!(has_cover_like_image(&tmp.path().join("missing.epub"), "epub", &LOCK).is_err());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn uncovered_http_uses_real_book_and_comic_managers() {
    use backend::api_router::{AppDeps, AuthMode, app_with};
    common::setup_env();
    tokio::task::spawn_blocking(mysql_fixture::mysql_container).await.unwrap();
    let _db_guard = mysql_fixture::db_lock();
    for prefix in ["", "/comics"] {
        let book_root = CoverBook::path_prefix();
        let tmp = tempfile::tempdir_in(&book_root).unwrap();
        let make = |name: &str, size: (u32, u32)| {
            let path = tmp.path().join(name);
            make_pdf(&path, Some(size));
            let relative = path.strip_prefix(&book_root).unwrap();
            CoverBook::new(1, &json!({"category":"", "title":name, "author":"", "file_path":relative, "file_type":"pdf", "file_size":0, "updated_time":"2026-01-01T00:00:00"}), 0.0)
        };
        let covered = make("covered.pdf", (480, 623));
        let plain = make("plain.pdf", (690, 1600));
        let (pager, _) = scripted(vec![(vec![(covered, String::new()), (plain, "작품 제목".into())], 2, None, None)]);
        let managers = deps(&book_root).with_cover_books_pager(pager);
        let deps = AppDeps::new(AuthMode::Fixed(Claims::with_role("admin")));
        let deps = if prefix.is_empty() {
            deps.with_book_manager(Arc::new(BookManager::with_deps(managers)))
        } else {
            deps.with_comics_manager(Arc::new(book_manager::comics_manager::ComicsManager::with_deps(managers)))
        };
        let client = common::TestClient::with_app(app_with(deps));
        let response = client.get(&format!("{prefix}/browse?uncovered=true&limit=2")).await;
        assert_eq!(response.status, 200, "{}", response.text());
        let body = response.json();
        assert_eq!(body["status"], "success");
        assert_eq!(body["total"], serde_json::Value::Null);
        assert_eq!(body["result"].as_array().unwrap().len(), 1);
        assert_eq!(body["result"][0]["title"], "plain.pdf");
        assert_eq!(body["result"][0]["file_path"], tmp.path().strip_prefix(&book_root).unwrap().join("plain.pdf").to_string_lossy().as_ref());
        assert_eq!(body["result"][0]["display_title"], "작품 제목");
        assert_eq!(body["next_cursor"], serde_json::Value::Null);
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn covered_latest_comics_http_keeps_cover_like_representatives_with_fallbacks() {
    use backend::api_router::{AppDeps, AuthMode, app_with};
    common::setup_env();
    tokio::task::spawn_blocking(mysql_fixture::mysql_container).await.unwrap();
    let _db_guard = mysql_fixture::db_lock();
    let book_root = CoverBook::path_prefix();
    let tmp = tempfile::tempdir_in(&book_root).unwrap();
    let make = |id: i64, name: &str, size: Option<(u32, u32)>| {
        let path = tmp.path().join(name);
        let file_type = match size {
            Some(size) => {
                make_pdf(&path, Some(size));
                "pdf"
            }
            None => {
                std::fs::write(&path, b"zip").unwrap();
                "zip"
            }
        };
        let relative = path.strip_prefix(&book_root).unwrap();
        CoverBook::new(id, &json!({"category":"", "title":name, "author":"", "file_path":relative, "file_type":file_type, "file_size":0, "updated_time":"2026-01-01T00:00:00"}), 0.0)
    };
    let covered = make(1, "covered.pdf", Some((480, 623)));
    let fallback = make(2, "covered-2.pdf", Some((690, 1600)));
    let plain = make(3, "plain.pdf", Some((690, 1600)));
    // 서버가 표지를 그릴 수 없는 포맷은 뺀다.
    let archive = make(4, "archive.zip", None);
    let pages = Arc::new(Mutex::new(VecDeque::from([CoverPage {
        items: vec![(plain, "작품 나".into()), (archive, String::new()), (covered, "작품 가".into())],
        total: Some(3),
        next_cursor: None,
        fallbacks: [(1, vec![fallback]), (3, vec![make(5, "plain-2.pdf", Some((480, 623)))])].into(),
    }])));
    let pager: CoverBooksPager = Arc::new(move |_opts: CoverPageOpts| {
        let page = pages.lock().unwrap().pop_front().expect("스크립트한 페이지를 모두 썼다");
        Box::pin(async move { Ok(page) })
    });
    let managers = deps(&book_root).with_cover_books_pager(pager);
    let deps = AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_comics_manager(Arc::new(book_manager::comics_manager::ComicsManager::with_deps(managers)));
    let client = common::TestClient::with_app(app_with(deps));

    let response = client.get("/comics/latest?covered=true&limit=2").await;

    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let result = body["result"].as_array().unwrap();
    assert_eq!(result.len(), 1, "{body}");
    assert_eq!(result[0]["title"], "covered.pdf");
    assert_eq!(result[0]["display_title"], "작품 가");
    assert_eq!(result[0]["fallbacks"][0]["book_id"], 2);
    assert_eq!(body["next_cursor"], serde_json::Value::Null);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn covered_latest_comics_scan_real_latest_page_and_skip_unjudgeable_volumes() {
    mysql_fixture::mysql_container();
    let _db_guard = mysql_fixture::db_lock();
    common::setup_env();
    let tmp = tempfile::tempdir().unwrap();
    let doc = |path: &str, category: &str| json!({"category":category, "title":path, "author":"", "file_path":path, "file_type":"pdf", "file_size":0, "updated_time":"2026-01-01T00:00:00"});
    std::fs::create_dir_all(tmp.path().join("1_웹툰/가")).unwrap();
    make_pdf(&tmp.path().join("1_웹툰/가/가 1화.pdf"), Some((480, 623)));
    let es = FakeEsManager::new();
    es.with(|s| {
        s.cover_stats = [("1_웹툰/가".to_string(), (1, 100.0, 0.0)), ("1_웹툰/나".to_string(), (1, 200.0, 0.0))].into();
        // 작품 나의 대표 권은 파일이 없어 판정할 수 없다. 표지 있는 목록에 올리지 않는다.
        s.group_representatives =
            [("1_웹툰/가".to_string(), vec![(10, doc("1_웹툰/가/가 1화.pdf", "1_웹툰/가"))]), ("1_웹툰/나".to_string(), vec![(20, doc("1_웹툰/나/나 1화.pdf", "1_웹툰/나"))])].into();
    });
    let manager = BookManager::with_deps(BookManagerDeps::new(tmp.path().to_path_buf(), es));

    let page = manager.get_covered_latest_comic_covers(opts(Some(5), None)).await.unwrap();

    assert_eq!(page.items.iter().map(|(book, name)| (book.book_id, name.as_str())).collect::<Vec<_>>(), vec![(10, "가")]);
    assert_eq!(page.total, None);
}

struct BrowseManager(Mutex<Vec<serde_json::Value>>);
#[async_trait::async_trait]
impl backend::api_router::BookManagerApi for BrowseManager {
    async fn get_cover_books_paged(&self, category: &str, size: i64, cursor: &str, excluded: Option<&[String]>) -> Result<CoverPage, String> {
        self.0.lock().unwrap().push(json!([category, size, cursor, excluded]));
        Ok(CoverPage { items: vec![], total: Some(17), next_cursor: Some("next".into()), ..CoverPage::default() })
    }
}
struct Hidden;
impl backend::api_router::CategoryMappingApi for Hidden {
    fn get_hidden_categories(&self, kind: &str) -> Result<Vec<String>, backend::api_router::MappingError> {
        Ok(vec![if kind == "comic" { "hidden-comic".into() } else { "hidden-book".into() }])
    }
}

struct FailingHidden(backend::api_router::MappingError);
impl backend::api_router::CategoryMappingApi for FailingHidden {
    fn get_hidden_categories(&self, _kind: &str) -> Result<Vec<String>, backend::api_router::MappingError> {
        Err(self.0.clone())
    }
}

struct BrowseOutcomes;
#[async_trait::async_trait]
impl backend::api_router::BookManagerApi for BrowseOutcomes {
    async fn get_cover_books_paged(&self, _category: &str, _size: i64, _cursor: &str, _excluded: Option<&[String]>) -> Result<CoverPage, String> {
        Err("cover query failed".into())
    }

    async fn get_uncovered_books_paged(&self, _category: &str, _size: i64, _cursor: &str, _excluded: Option<&[String]>) -> Result<CoverPage, String> {
        Ok(CoverPage { items: vec![], total: None, next_cursor: Some("next-uncovered".into()), ..CoverPage::default() })
    }
}

#[tokio::test]
async fn browse_passes_hidden_categories_and_blocks_hidden_descendants() {
    use backend::api_router::{AppDeps, AuthMode, app_with};
    let manager = Arc::new(BrowseManager(Mutex::new(vec![])));
    let deps = AppDeps::new(AuthMode::AuthOnly(Claims::with_role("viewer"))).with_book_manager(manager.clone()).with_comics_manager(manager.clone()).with_category_mapping(Arc::new(Hidden));
    let client = common::TestClient::with_app(app_with(deps));
    for (prefix, hidden) in [("", "hidden-book"), ("/comics", "hidden-comic")] {
        assert_eq!(client.get(&format!("{prefix}/browse?category={hidden}/child")).await.status, 403);
        let response = client.get(&format!("{prefix}/browse?category=public&limit=30&cursor=old")).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.json(), json!({"status":"success","result":[],"total":17,"next_cursor":"next"}));
        assert_eq!(manager.0.lock().unwrap().last().unwrap(), &json!(["public", 30, "old", [hidden]]));
    }
    assert_eq!(manager.0.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn browse_requires_auth_and_validates_limits() {
    use backend::api_router::{AppDeps, AuthMode, app_with};
    let client = common::TestClient::with_app(app_with(AppDeps::new(AuthMode::Cookies)));
    assert_eq!(client.get("/browse").await.status, 401);
    let manager = Arc::new(BrowseManager(Mutex::new(vec![])));
    let client = common::TestClient::with_app(app_with(AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_book_manager(manager.clone())));
    for query in ["limit=0", "limit=-1", "limit=10001", "uncovered=invalid"] {
        assert_eq!(client.get(&format!("/browse?{query}")).await.status, 422);
    }
    assert_eq!(client.get("/browse").await.status, 200);
    assert_eq!(manager.0.lock().unwrap().as_slice(), &[json!(["", 60, "", []])]);
}

#[tokio::test]
async fn browse_handles_manager_initialization_and_query_errors() {
    use backend::api_router::{AppDeps, AuthMode, app_with};

    let unavailable = AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_book_manager_factory(|| Err("manager unavailable".into()));
    let response = common::TestClient::with_app(app_with(unavailable)).get("/browse").await;
    assert_eq!(response.status, 503);

    let deps = AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_book_manager(Arc::new(BrowseOutcomes));
    let client = common::TestClient::with_app(app_with(deps));
    let failed = client.get("/browse").await;
    assert_eq!(failed.status, 200);
    assert_eq!(failed.json(), json!({"status":"failure","error":"cover query failed"}));

    let uncovered = client.get("/browse?uncovered=true&category=public&limit=7&cursor=old").await;
    assert_eq!(uncovered.status, 200);
    assert_eq!(uncovered.json(), json!({"status":"success","result":[],"total":null,"next_cursor":"next-uncovered"}));
}

#[tokio::test]
async fn browse_translates_hidden_category_store_errors() {
    use backend::api_router::{AppDeps, AuthMode, MappingError, app_with};

    for (error, expected_status, expected_detail) in
        [(MappingError::Http(429, "slow down".into()), 429, "slow down"), (MappingError::Other("database failed".into()), 500, "서버 내부 오류가 발생했습니다")]
    {
        let deps = AppDeps::new(AuthMode::AuthOnly(Claims::with_role("viewer"))).with_book_manager(Arc::new(BrowseManager(Mutex::new(vec![])))).with_category_mapping(Arc::new(FailingHidden(error)));
        let response = common::TestClient::with_app(app_with(deps)).get("/browse").await;
        assert_eq!(response.status, expected_status);
        assert_eq!(response.json()["detail"], expected_detail);
    }

    let unavailable_mapping = AppDeps::new(AuthMode::AuthOnly(Claims::with_role("viewer")))
        .with_book_manager(Arc::new(BrowseManager(Mutex::new(vec![]))))
        .with_category_mapping_factory(|| Err("mapping unavailable".into()));
    let response = common::TestClient::with_app(app_with(unavailable_mapping)).get("/browse").await;
    assert_eq!(response.status, 503);
}
