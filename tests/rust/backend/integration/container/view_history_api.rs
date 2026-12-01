//!
//! 조회 이력 엔드포인트 테스트. 스토어는 대역으로 두고 라우팅, 인증, 스냅샷 규칙을 본다.
//! 실제 SQL 동작은 `view_history_store.rs`가 MySQL 컨테이너로 검증한다.
//!
//! 가정한 API (아직 구현 전이다. 설계: docs/rust-test-seams.md 3.2, 3.4, 3.13):
//! - `backend::api_router::MAX_RECENT_VIEWS: usize`
//! - `backend::api_router::app_with(deps: AppDeps) -> axum::Router`: 의존성을 대역으로 바꿔 끼우는 seam
//! - `backend::api_router::AppDeps::new(auth: AuthMode) -> AppDeps` (나머지는 실제 구현), 소비형 빌더:
//!   `with_view_history_store(Arc<dyn ViewHistoryApi>)`, `with_book_access(Arc<dyn BookAccess>)`, `with_task_runner(Arc<dyn TaskRunner>)`
//!   (구 `AppDeps { view_history_store, book_access, auth_override, admin_override, ..Default::default() }` 리터럴)
//! - `backend::api_router::AuthMode::{Split { auth: Value, admin: Value }, AuthOnly(Value)}`
//!   - `Split`은 `require_auth`와 `require_admin`을 각각 고정 payload로 바꾼다(구 `auth_override`, `admin_override`)
//!   - `AuthOnly`는 `require_auth`만 고정하고 `require_admin`은 실제 의존성이다
//! - `backend::api_router::{TaskRunner, InlineRunner}`: `InlineRunner`는 백그라운드 작업을 응답 전에 같은 스레드에서 끝낸다. 스레드 로컬 `LogCapture`가 로그를 잡으려면 필요하다
//! - `backend::api_router::ViewHistoryApi` (뼈대가 `main/traits.rs`에 둔다):
//!   `record_view(&self, email: &str, content_type: &str, book_id: i64, title: &str, category: &str) -> Result<(), ViewHistoryError>`,
//!   `list_recent_views(&self, limit: usize) -> Result<Value, ViewHistoryError>` (`ViewHistoryStore`도 구현한다)
//! - `ViewHistoryStore::get_connection(&self) -> Result<Box<dyn DbConnection>, DbError>` (구 `_get_connection() -> mysql::Conn`), `DbConnection::execute(&mut self, sql, &[DbValue]) -> Result<u64, DbError>`
//! - `backend::api_router::BookAccess`:
//!   `get_book_and_ensure_viewer_access(&self, book_id: i64, payload: &Value, content_type: &str) -> Result<BookStub, HttpStatusError>`
//! - `backend::api_router::BookStub { title: String, category: Option<String> }`, `backend::api_router::HttpStatusError { status_code: u16, detail: String }`
//! - `backend::api_router::route_dependencies(path: &str) -> Vec<&'static str>`: 라우트에 붙은 의존성 이름 (`route.dependant.dependencies` 대응)
//! - 인증 없는 요청은 401을 돌려준다.
//! - 로그는 `log::warn!`로 남기고 `common::log_capture::LogCapture`로 수집한다.

use crate::{common, mysql_fixture};
use auth_manager::auth_service::Claims;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::http::Method;
use backend::api_router::{AppDeps, AuthMode, BookAccess, BookStub, HttpStatusError, InlineRunner, MAX_RECENT_VIEWS, ViewHistoryApi, app_with, route_dependencies};
use common::TestClient;
use common::log_capture::LogCapture;
use db::view_history_store::{RecentView, RecentViews, ViewHistoryError, ViewHistoryStore};
use log::Level;
use serde_json::{Value, json};

fn payload(email: &str, role: &str, name: &str) -> Claims {
    let exp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 3600;
    Claims { email: email.into(), role: role.into(), name: name.into(), exp: exp as i64, ..Claims::default() }
}

fn admin_payload() -> Claims {
    payload("admin@test.com", "admin", "Admin")
}

fn viewer_payload() -> Claims {
    payload("viewer@test.com", "viewer", "Viewer")
}

/// `_FakeStore`: `record_view` 호출을 그대로 모아두는 스토어 대역.
struct FakeStore {
    recorded: Mutex<Vec<Value>>,
    list_result: Mutex<Value>,
    list_calls: Mutex<Vec<usize>>,
    record_error: Mutex<Option<String>>,
    list_error: Mutex<Option<String>>,
    latest: Mutex<HashMap<String, i64>>,
    latest_calls: Mutex<Vec<String>>,
    recent: Mutex<HashMap<String, Vec<i64>>>,
    recent_calls: Mutex<Vec<String>>,
}

impl FakeStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            recorded: Mutex::new(Vec::new()),
            list_result: Mutex::new(json!({"limit": 50, "users": []})),
            list_calls: Mutex::new(Vec::new()),
            record_error: Mutex::new(None),
            list_error: Mutex::new(None),
            latest: Mutex::new(HashMap::new()),
            latest_calls: Mutex::new(Vec::new()),
            recent: Mutex::new(HashMap::new()),
            recent_calls: Mutex::new(Vec::new()),
        })
    }

    fn recorded(&self) -> Vec<Value> {
        self.recorded.lock().unwrap().clone()
    }
}

impl ViewHistoryApi for FakeStore {
    fn record_view(&self, email: &str, content_type: &str, book_id: i64, title: &str, category: &str) -> Result<(), ViewHistoryError> {
        if let Some(message) = self.record_error.lock().unwrap().clone() {
            return Err(ViewHistoryError::Storage(message));
        }
        self.recorded.lock().unwrap().push(json!({"email": email, "content_type": content_type, "book_id": book_id, "title": title, "category": category}));
        Ok(())
    }

    fn list_recent_views(&self, limit: usize) -> Result<RecentViews, ViewHistoryError> {
        self.list_calls.lock().unwrap().push(limit);
        if let Some(message) = self.list_error.lock().unwrap().clone() {
            return Err(ViewHistoryError::Storage(message));
        }
        Ok(serde_json::from_value(self.list_result.lock().unwrap().clone()).expect("조회 이력 모양"))
    }

    fn latest_view(&self, email: &str, content_type: &str) -> Result<Option<i64>, ViewHistoryError> {
        self.latest_calls.lock().unwrap().push(format!("{email} {content_type}"));
        if let Some(message) = self.list_error.lock().unwrap().clone() {
            return Err(ViewHistoryError::Storage(message));
        }
        Ok(self.latest.lock().unwrap().get(content_type).copied())
    }

    fn recent_views(&self, email: &str, content_type: &str, limit: usize) -> Result<Vec<RecentView>, ViewHistoryError> {
        self.recent_calls.lock().unwrap().push(format!("{email} {content_type} {limit}"));
        if let Some(message) = self.list_error.lock().unwrap().clone() {
            return Err(ViewHistoryError::Storage(message));
        }
        let ids = self.recent.lock().unwrap().get(content_type).cloned().unwrap_or_default();
        Ok(ids.into_iter().map(|book_id| RecentView { book_id, ..RecentView::default() }).collect())
    }
}

type AccessFn = dyn Fn(i64, &Claims, &str) -> Result<BookStub, HttpStatusError> + Send + Sync;

/// `_get_book_and_ensure_viewer_access` 대역. 클로저가 결과를 정한다.
struct FnAccess(Box<AccessFn>);

#[async_trait]
impl BookAccess for FnAccess {
    async fn get_book_and_ensure_viewer_access(&self, book_id: i64, payload: &Claims, content_type: &str) -> Result<BookStub, HttpStatusError> {
        (self.0)(book_id, payload, content_type)
    }
}

/// `_make_book`
fn make_book(title: &str, category: &str) -> BookStub {
    BookStub { title: title.to_string(), category: Some(category.to_string()) }
}

/// `allow_book` fixture: 책 조회와 viewer 접근 검사를 통과시키고 호출 인자를 기록한다.
fn allow_book() -> (Arc<dyn BookAccess>, Arc<Mutex<Vec<Value>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let sink = calls.clone();
    let access = FnAccess(Box::new(move |book_id, payload, content_type| {
        sink.lock().unwrap().push(json!({"book_id": book_id, "payload": payload, "content_type": content_type}));
        Ok(make_book("원래 제목", "소설"))
    }));
    (Arc::new(access), calls)
}

/// `admin_client` fixture: `require_auth`와 `require_admin`을 admin payload로 고정한다.
fn admin_client(store: Arc<dyn ViewHistoryApi>, access: Option<Arc<dyn BookAccess>>) -> TestClient {
    let mut deps = AppDeps::new(AuthMode::Split { auth: admin_payload(), admin: admin_payload() }).with_view_history_store(store);
    if let Some(access) = access {
        deps = deps.with_book_access(access);
    }
    TestClient::with_app(app_with(deps))
}

mod test_record_book_view {
    use super::*;

    #[tokio::test]
    async fn test_records_book_view_with_server_side_snapshot() {
        let store = FakeStore::new();
        let (access, _calls) = allow_book();
        let client = admin_client(store.clone(), Some(access));

        let resp = client.request(Method::POST, "/books/view-history/42", None, Vec::new()).await;

        assert_eq!(resp.status, 200);
        assert_eq!(resp.json()["result"]["recorded"], json!(true));
        assert_eq!(store.recorded(), vec![json!({"email": "admin@test.com", "content_type": "book", "book_id": 42, "title": "원래 제목", "category": "소설"})]);
    }

    #[tokio::test]
    async fn test_comics_route_records_comic_type() {
        let store = FakeStore::new();
        let (access, _calls) = allow_book();
        let client = admin_client(store.clone(), Some(access));

        let resp = client.request(Method::POST, "/comics/view-history/7", None, Vec::new()).await;

        assert_eq!(resp.status, 200);
        assert_eq!(store.recorded()[0]["content_type"], json!("comic"));
        assert_eq!(store.recorded()[0]["book_id"], json!(7));
    }

    #[tokio::test]
    async fn test_ignores_client_supplied_title() {
        // 제목은 서버 레코드에서만 온다. 본문으로 위조한 값은 무시된다.
        let store = FakeStore::new();
        let (access, _calls) = allow_book();
        let client = admin_client(store.clone(), Some(access));

        let resp = client.post_json("/books/view-history/42", &json!({"title": "위조된 제목", "category": "위조 카테고리"})).await;

        assert_eq!(resp.status, 200);
        assert_eq!(store.recorded()[0]["title"], json!("원래 제목"));
        assert_eq!(store.recorded()[0]["category"], json!("소설"));
    }

    #[tokio::test]
    async fn test_enforces_viewer_access_check() {
        let store = FakeStore::new();
        let (access, calls) = allow_book();
        let client = admin_client(store.clone(), Some(access));

        client.request(Method::POST, "/books/view-history/42", None, Vec::new()).await;

        // 기록 전에 접근 검사를 반드시 거친다
        let calls = calls.lock().unwrap();
        assert_eq!(calls[0]["book_id"], json!(42));
        assert_eq!(calls[0]["content_type"], json!("book"));
    }

    #[tokio::test]
    async fn test_viewer_without_access_is_rejected_and_nothing_recorded() {
        let store = FakeStore::new();
        let forbidden = FnAccess(Box::new(|_, _, _| Err(HttpStatusError { status_code: 403, detail: "Access denied".to_string() })));
        let deps = AppDeps::new(AuthMode::AuthOnly(viewer_payload())).with_view_history_store(store.clone()).with_book_access(Arc::new(forbidden));
        let client = TestClient::with_app(app_with(deps));

        let resp = client.request(Method::POST, "/books/view-history/42", None, Vec::new()).await;

        assert_eq!(resp.status, 403);
        assert!(store.recorded().is_empty());
    }

    #[tokio::test]
    async fn test_unknown_book_returns_404_and_records_nothing() {
        let store = FakeStore::new();
        let missing = FnAccess(Box::new(|_, _, _| Err(HttpStatusError { status_code: 404, detail: "Book not found".to_string() })));
        let client = admin_client(store.clone(), Some(Arc::new(missing)));

        let resp = client.request(Method::POST, "/books/view-history/999", None, Vec::new()).await;

        assert_eq!(resp.status, 404);
        assert!(store.recorded().is_empty());
    }

    #[tokio::test]
    async fn test_requires_authentication() {
        // 인증 대역 없이 실제 앱이다.
        let client = TestClient::new();
        assert_eq!(client.request(Method::POST, "/books/view-history/1", None, Vec::new()).await.status, 401);
        assert_eq!(client.request(Method::POST, "/comics/view-history/1", None, Vec::new()).await.status, 401);
    }

    #[tokio::test]
    async fn test_store_failure_does_not_break_viewing() {
        // 이력 기록 실패는 열람을 막지 않지만 조용히 넘기지도 않는다.
        let store = FakeStore::new();
        *store.record_error.lock().unwrap() = Some("db down".to_string());
        let (access, _calls) = allow_book();
        // 스레드 로컬 LogCapture가 경고를 잡도록 InlineRunner로 같은 스레드에서 돌린다.
        let deps =
            AppDeps::new(AuthMode::Split { auth: admin_payload(), admin: admin_payload() }).with_view_history_store(store.clone()).with_book_access(access).with_task_runner(Arc::new(InlineRunner));
        let client = TestClient::with_app(app_with(deps));

        let logs = LogCapture::start(Level::Warn);
        let resp = client.request(Method::POST, "/books/view-history/42", None, Vec::new()).await;

        assert_eq!(resp.status, 200);
        assert_eq!(resp.json()["result"]["recorded"], json!(false));
        let text = logs.text();
        assert!(text.contains("조회 이력 기록 실패"), "{text}");
    }

    #[tokio::test]
    async fn test_rejects_non_integer_book_id() {
        let store = FakeStore::new();
        let (access, _calls) = allow_book();
        let client = admin_client(store.clone(), Some(access));

        assert_eq!(client.request(Method::POST, "/books/view-history/abc", None, Vec::new()).await.status, 422);
        assert!(store.recorded().is_empty());
    }
}

mod test_list_view_history {
    use super::*;

    #[tokio::test]
    async fn test_returns_store_result() {
        let store = FakeStore::new();
        *store.list_result.lock().unwrap() =
            json!({"limit": 50, "users": [{"email": "u@example.com", "last_viewed_at": 100, "book": [{"book_id": 1, "title": "책", "category": "소설", "viewed_at": 100}], "comic": []}]});
        let client = admin_client(store.clone(), None);

        let resp = client.get("/view-history").await;

        assert_eq!(resp.status, 200);
        let body = resp.json();
        assert_eq!(body["status"], json!("success"));
        assert_eq!(body["result"]["users"][0]["email"], json!("u@example.com"));
        assert_eq!(body["result"]["users"][0]["book"][0]["title"], json!("책"));
    }

    #[tokio::test]
    async fn test_default_limit_is_max_recent_views() {
        let store = FakeStore::new();
        let client = admin_client(store.clone(), None);

        client.get("/view-history").await;

        assert_eq!(store.list_calls.lock().unwrap()[0], MAX_RECENT_VIEWS);
    }

    #[tokio::test]
    async fn test_limit_param_is_passed_through() {
        let store = FakeStore::new();
        let client = admin_client(store.clone(), None);

        client.get("/view-history?limit=5").await;

        assert_eq!(store.list_calls.lock().unwrap()[0], 5);
    }

    #[tokio::test]
    async fn test_rejects_out_of_range_limit() {
        let store = FakeStore::new();
        let client = admin_client(store.clone(), None);

        assert_eq!(client.get("/view-history?limit=0").await.status, 422);
        assert_eq!(client.get(&format!("/view-history?limit={}", MAX_RECENT_VIEWS + 1)).await.status, 422);
        assert_eq!(client.get(&format!("/view-history?limit={MAX_RECENT_VIEWS}")).await.status, 200);
    }

    #[tokio::test]
    async fn test_store_failure_returns_503() {
        let store = FakeStore::new();
        *store.list_error.lock().unwrap() = Some("db down".to_string());
        let client = admin_client(store.clone(), None);

        assert_eq!(client.get("/view-history").await.status, 503);
    }

    #[tokio::test]
    async fn test_requires_admin() {
        let store = FakeStore::new();
        // require_admin 은 override 하지 않아 실제 의존성이 동작한다
        let deps = AppDeps::new(AuthMode::AuthOnly(viewer_payload())).with_view_history_store(store.clone());
        let client = TestClient::with_app(app_with(deps));

        let status = client.get("/view-history").await.status;
        assert!(status == 401 || status == 403, "상태 코드: {status}");
    }

    #[tokio::test]
    async fn test_unauthenticated_is_rejected() {
        // 인증 대역 없이 실제 앱이다. 인증 검사가 스토어보다 먼저라 스토어 대역은 필요 없다.
        let client = TestClient::new();
        assert_eq!(client.get("/view-history").await.status, 401);
    }

    #[test]
    fn test_declares_admin_dependency() {
        let dependencies = route_dependencies("/view-history");
        assert!(dependencies.contains(&"require_admin"), "{dependencies:?}");
    }
}

mod test_latest_view {
    use super::*;
    use book_manager::BookManagerApi;
    use book_manager::book_metadata::{Book, BookLookupError};
    use db::category_mapping::{CategoryMappingApi, MappingError};
    use std::path::PathBuf;

    const LIBRARY: &str = "/library";

    /// 책 한 권만 아는 관리자 대역. `book`이 없으면 404, `fail`이면 조회 실패다.
    struct OneBookManager {
        book: Option<Book>,
        fail: bool,
        /// `None`이면 작품 표지 조회가 실패한다.
        work_cover: Option<Option<(Book, String)>>,
        work_calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    #[async_trait]
    impl BookManagerApi for OneBookManager {
        fn path_prefix(&self) -> PathBuf {
            PathBuf::from(LIBRARY)
        }

        async fn get_book(&self, id: i64) -> Result<Book, BookLookupError> {
            if self.fail {
                return Err(BookLookupError::Failed("es down".into()));
            }
            self.book.clone().filter(|book| book.book_id == id).ok_or(BookLookupError::NotFound(id))
        }

        async fn get_work_cover(&self, category: &str, exclude_categories: &[String]) -> Result<Option<(Book, String)>, String> {
            self.work_calls.lock().unwrap().push((category.to_string(), exclude_categories.to_vec()));
            self.work_cover.clone().ok_or_else(|| "work cover lookup failed".to_string())
        }
    }

    struct Hidden(Vec<String>);

    impl CategoryMappingApi for Hidden {
        fn get_hidden_categories(&self, _content_type: &str) -> Result<Vec<String>, MappingError> {
            Ok(self.0.clone())
        }
    }

    fn book(book_id: i64, category: &str, file_path: &str, file_type: &str) -> Book {
        let time = jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", "2024-01-01T00:00:00").unwrap();
        Book {
            book_id,
            category: category.into(),
            title: "제목".into(),
            author: "저자".into(),
            file_path: PathBuf::from(LIBRARY).join(file_path),
            file_type: file_type.into(),
            file_size: 1,
            line_count: 0,
            page_count: 0,
            isbn: String::new(),
            summary: String::new(),
            created_time: time,
            updated_time: time,
            score: 0.0,
        }
    }

    fn manager(book: Option<Book>) -> Arc<dyn BookManagerApi> {
        Arc::new(OneBookManager { book, fail: false, work_cover: Some(None), work_calls: Mutex::new(Vec::new()) })
    }

    fn store_with(views: &[(&str, i64)]) -> Arc<FakeStore> {
        let store = FakeStore::new();
        store.latest.lock().unwrap().extend(views.iter().map(|(content_type, book_id)| (content_type.to_string(), *book_id)));
        store
    }

    fn client(payload: Claims, store: Arc<FakeStore>, books: Arc<dyn BookManagerApi>, comics: Arc<dyn BookManagerApi>, hidden: &[&str]) -> TestClient {
        let deps = AppDeps::new(AuthMode::Split { auth: payload.clone(), admin: payload })
            .with_view_history_store(store)
            .with_book_manager(books)
            .with_comics_manager(comics)
            .with_category_mapping(Arc::new(Hidden(hidden.iter().map(|h| h.to_string()).collect())));
        TestClient::with_app(app_with(deps))
    }

    #[tokio::test]
    async fn test_returns_latest_book_and_comic_with_cover_fields_for_current_user() {
        let store = store_with(&[("book", 7), ("comic", 3)]);
        let client = client(viewer_payload(), store.clone(), manager(Some(book(7, "소설", "소설/a.epub", "epub"))), manager(Some(book(3, "웹툰", "웹툰/b.pdf", "pdf"))), &[]);

        let resp = client.get("/view-history/latest").await;

        assert_eq!(resp.status, 200);
        let body = resp.json();
        assert_eq!(body["result"]["book"]["book_id"], json!(7));
        assert_eq!(body["result"]["book"]["file_type"], json!("epub"));
        assert_eq!(body["result"]["book"]["file_path"], json!("소설/a.epub"));
        assert_eq!(body["result"]["book"]["category"], json!("소설"));
        assert_eq!(body["result"]["comic"]["book_id"], json!(3));
        assert_eq!(body["result"]["comic"]["file_path"], json!("웹툰/b.pdf"));
        assert_eq!(*store.latest_calls.lock().unwrap(), vec!["viewer@test.com book".to_string(), "viewer@test.com comic".to_string()]);
    }

    #[tokio::test]
    async fn test_comic_in_a_work_shows_work_cover_and_name_but_links_last_volume() {
        let comics = Arc::new(OneBookManager {
            book: Some(book(33, "1_웹툰/작품", "1_웹툰/작품/4권.pdf", "pdf")),
            fail: false,
            work_cover: Some(Some((book(30, "1_웹툰/작품", "1_웹툰/작품/1권.epub", "epub"), "작품".into()))),
            work_calls: Mutex::new(Vec::new()),
        });
        let client = client(viewer_payload(), store_with(&[("comic", 33)]), manager(None), comics.clone(), &["숨김"]);

        let comic = client.get("/view-history/latest").await.json()["result"]["comic"].clone();

        assert_eq!(comic["book_id"], json!(33));
        assert_eq!(comic["file_path"], json!("1_웹툰/작품/4권.pdf"));
        assert_eq!(comic["display_title"], json!("작품"));
        assert_eq!(comic["cover"]["book_id"], json!(30));
        assert_eq!(comic["cover"]["file_path"], json!("1_웹툰/작품/1권.epub"));
        assert_eq!(*comics.work_calls.lock().unwrap(), vec![("1_웹툰/작품".to_string(), vec!["숨김".to_string()])]);
    }

    #[tokio::test]
    async fn test_comic_work_cover_failure_falls_back_to_last_volume_cover() {
        let comics: Arc<dyn BookManagerApi> =
            Arc::new(OneBookManager { book: Some(book(33, "1_웹툰/작품", "1_웹툰/작품/4권.pdf", "pdf")), fail: false, work_cover: None, work_calls: Mutex::new(Vec::new()) });
        let client = client(admin_payload(), store_with(&[("comic", 33)]), manager(None), comics, &[]);

        let resp = client.get("/view-history/latest").await;

        assert_eq!(resp.status, 200);
        let comic = &resp.json()["result"]["comic"];
        assert_eq!(comic["book_id"], json!(33));
        assert!(comic.get("cover").is_none(), "{comic}");
        assert!(comic.get("display_title").is_none(), "{comic}");
    }

    #[tokio::test]
    async fn test_no_history_returns_nulls() {
        let client = client(admin_payload(), FakeStore::new(), manager(None), manager(None), &[]);

        let resp = client.get("/view-history/latest").await;

        assert_eq!(resp.status, 200);
        assert_eq!(resp.json(), json!({"status": "success", "result": {"book": null, "comic": null}}));
    }

    #[tokio::test]
    async fn test_deleted_book_is_null_and_other_type_still_shown() {
        let client = client(admin_payload(), store_with(&[("book", 9), ("comic", 3)]), manager(None), manager(Some(book(3, "웹툰", "웹툰/b.pdf", "pdf"))), &[]);

        let body = client.get("/view-history/latest").await.json();

        assert_eq!(body["result"]["book"], Value::Null);
        assert_eq!(body["result"]["comic"]["book_id"], json!(3));
    }

    #[tokio::test]
    async fn test_viewer_hidden_category_returns_null() {
        let client = client(viewer_payload(), store_with(&[("book", 7)]), manager(Some(book(7, "숨김/하위", "숨김/하위/a.epub", "epub"))), manager(None), &["숨김"]);

        assert_eq!(client.get("/view-history/latest").await.json()["result"]["book"], Value::Null);
    }

    #[tokio::test]
    async fn test_admin_sees_hidden_category() {
        let client = client(admin_payload(), store_with(&[("book", 7)]), manager(Some(book(7, "숨김", "숨김/a.epub", "epub"))), manager(None), &["숨김"]);

        assert_eq!(client.get("/view-history/latest").await.json()["result"]["book"]["book_id"], json!(7));
    }

    #[tokio::test]
    async fn test_store_failure_returns_503() {
        let store = FakeStore::new();
        *store.list_error.lock().unwrap() = Some("db down".to_string());
        let client = client(admin_payload(), store, manager(None), manager(None), &[]);

        assert_eq!(client.get("/view-history/latest").await.status, 503);
    }

    #[tokio::test]
    async fn test_book_lookup_failure_returns_503() {
        let failing: Arc<dyn BookManagerApi> = Arc::new(OneBookManager { book: None, fail: true, work_cover: Some(None), work_calls: Mutex::new(Vec::new()) });
        let client = client(admin_payload(), store_with(&[("book", 7)]), failing, manager(None), &[]);

        assert_eq!(client.get("/view-history/latest").await.status, 503);
    }

    #[tokio::test]
    async fn test_unauthenticated_is_rejected() {
        let client = TestClient::new();
        assert_eq!(client.get("/view-history/latest").await.status, 401);
    }

    #[test]
    fn test_declares_auth_dependency() {
        let dependencies = route_dependencies("/view-history/latest");
        assert!(dependencies.contains(&"require_auth"), "{dependencies:?}");
    }
}

mod test_recent_views {
    use super::*;
    use book_manager::BookManagerApi;
    use book_manager::book_metadata::{Book, BookLookupError};
    use db::category_mapping::{CategoryMappingApi, MappingError};
    use std::path::PathBuf;

    const LIBRARY: &str = "/library";

    /// 여러 권을 아는 관리자 대역. 없는 ID는 404, `fail`이면 조회 실패다. 호출을 기록한다.
    #[derive(Default)]
    struct MapManager {
        books: HashMap<i64, Book>,
        fail: bool,
        /// 카테고리별 작품 표지. 없으면 작품 표지가 없다.
        work_covers: HashMap<String, (Book, String)>,
        get_calls: Mutex<Vec<i64>>,
        work_calls: Mutex<Vec<String>>,
        work_excludes: Mutex<Vec<Vec<String>>>,
    }

    #[async_trait]
    impl BookManagerApi for MapManager {
        fn path_prefix(&self) -> PathBuf {
            PathBuf::from(LIBRARY)
        }

        async fn get_book(&self, id: i64) -> Result<Book, BookLookupError> {
            self.get_calls.lock().unwrap().push(id);
            if self.fail {
                return Err(BookLookupError::Failed("es down".into()));
            }
            self.books.get(&id).cloned().ok_or(BookLookupError::NotFound(id))
        }

        async fn get_work_cover(&self, category: &str, exclude_categories: &[String]) -> Result<Option<(Book, String)>, String> {
            self.work_calls.lock().unwrap().push(category.to_string());
            self.work_excludes.lock().unwrap().push(exclude_categories.to_vec());
            Ok(self.work_covers.get(category).cloned())
        }
    }

    struct Hidden(Vec<String>);

    impl CategoryMappingApi for Hidden {
        fn get_hidden_categories(&self, _content_type: &str) -> Result<Vec<String>, MappingError> {
            Ok(self.0.clone())
        }
    }

    fn book(book_id: i64, category: &str) -> Book {
        let time = jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", "2024-01-01T00:00:00").unwrap();
        Book {
            book_id,
            category: category.into(),
            title: format!("제목 {book_id}"),
            author: "저자".into(),
            file_path: PathBuf::from(LIBRARY).join(category).join(format!("{book_id}.pdf")),
            file_type: "pdf".into(),
            file_size: 1,
            line_count: 0,
            page_count: 0,
            isbn: String::new(),
            summary: String::new(),
            created_time: time,
            updated_time: time,
            score: 0.0,
        }
    }

    fn manager(books: &[(i64, &str)]) -> Arc<MapManager> {
        Arc::new(MapManager { books: books.iter().map(|(id, category)| (*id, book(*id, category))).collect(), ..MapManager::default() })
    }

    fn store_with(views: &[(&str, Vec<i64>)]) -> Arc<FakeStore> {
        let store = FakeStore::new();
        store.recent.lock().unwrap().extend(views.iter().map(|(content_type, ids)| (content_type.to_string(), ids.clone())));
        store
    }

    fn client(payload: Claims, store: Arc<FakeStore>, books: Arc<MapManager>, comics: Arc<MapManager>, hidden: &[&str]) -> TestClient {
        let deps = AppDeps::new(AuthMode::Split { auth: payload.clone(), admin: payload })
            .with_view_history_store(store)
            .with_book_manager(books)
            .with_comics_manager(comics)
            .with_category_mapping(Arc::new(Hidden(hidden.iter().map(|h| h.to_string()).collect())));
        TestClient::with_app(app_with(deps))
    }

    fn ids(items: &Value) -> Vec<i64> {
        items.as_array().unwrap().iter().map(|item| item["book_id"].as_i64().unwrap()).collect()
    }

    #[tokio::test]
    async fn test_returns_own_books_and_comics_newest_first() {
        let store = store_with(&[("book", vec![7, 5]), ("comic", vec![3])]);
        let client = client(viewer_payload(), store.clone(), manager(&[(5, "소설"), (7, "소설")]), manager(&[(3, "웹툰")]), &[]);

        let resp = client.get("/view-history/recent").await;

        assert_eq!(resp.status, 200);
        let result = resp.json()["result"].clone();
        assert_eq!(ids(&result["book"]), vec![7, 5]);
        assert_eq!(result["book"][0]["file_path"], json!("소설/7.pdf"));
        assert_eq!(ids(&result["comic"]), vec![3]);
        assert_eq!(*store.recent_calls.lock().unwrap(), vec![format!("viewer@test.com book {MAX_RECENT_VIEWS}"), format!("viewer@test.com comic {MAX_RECENT_VIEWS}")]);
    }

    #[tokio::test]
    async fn test_stops_after_ten_visible_items() {
        let all: Vec<(i64, &str)> = (1..=12).map(|id| (id, "소설")).collect();
        let books = manager(&all);
        let client = client(admin_payload(), store_with(&[("book", (1..=12).collect())]), books.clone(), manager(&[]), &[]);

        let result = client.get("/view-history/recent").await.json()["result"].clone();

        assert_eq!(ids(&result["book"]), (1..=10).collect::<Vec<i64>>());
        assert_eq!(*books.get_calls.lock().unwrap(), (1..=10).collect::<Vec<i64>>());
    }

    #[tokio::test]
    async fn test_skips_missing_and_hidden_books_and_fills_from_later_items() {
        let mut all: Vec<(i64, &str)> = (1..=12).filter(|id| *id != 2).map(|id| (id, "소설")).collect();
        all[1] = (3, "숨김/하위");
        let client = client(viewer_payload(), store_with(&[("book", (1..=12).collect())]), manager(&all), manager(&[]), &["숨김"]);

        let result = client.get("/view-history/recent").await.json()["result"].clone();

        assert_eq!(ids(&result["book"]), vec![1, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }

    #[tokio::test]
    async fn test_volumes_of_one_work_collapse_to_last_viewed_volume() {
        let comics = manager(&[(33, "1_웹툰/작품"), (32, "1_웹툰/작품"), (31, "1_웹툰/작품/외전"), (40, "웹툰"), (41, "웹툰")]);
        let client = client(admin_payload(), store_with(&[("comic", vec![33, 40, 32, 41, 31])]), manager(&[]), comics.clone(), &[]);

        let result = client.get("/view-history/recent").await.json()["result"].clone();

        assert_eq!(ids(&result["comic"]), vec![33, 40, 41]);
        let work_calls = comics.work_calls.lock().unwrap();
        assert_eq!(work_calls.iter().filter(|category| category.starts_with("1_웹툰/작품")).count(), 1, "{work_calls:?}");
    }

    #[tokio::test]
    async fn test_comic_items_carry_work_cover_and_name() {
        let mut comics = MapManager { books: [(33, book(33, "1_웹툰/작품"))].into(), ..MapManager::default() };
        comics.work_covers.insert("1_웹툰/작품".into(), (book(30, "1_웹툰/작품"), "작품".into()));
        let comics = Arc::new(comics);
        let client = client(viewer_payload(), store_with(&[("comic", vec![33])]), manager(&[]), comics.clone(), &["숨김"]);

        let comic = client.get("/view-history/recent").await.json()["result"]["comic"][0].clone();

        assert_eq!(comic["book_id"], json!(33));
        assert_eq!(comic["display_title"], json!("작품"));
        assert_eq!(comic["cover"]["book_id"], json!(30));
        // 숨김 카테고리 권이 작품 대표 표지로 나오지 않도록 viewer의 숨김 목록을 넘긴다.
        assert_eq!(*comics.work_excludes.lock().unwrap(), vec![vec!["숨김".to_string()]]);
    }

    #[tokio::test]
    async fn test_no_history_returns_empty_lists() {
        let client = client(admin_payload(), FakeStore::new(), manager(&[]), manager(&[]), &[]);

        let resp = client.get("/view-history/recent").await;

        assert_eq!(resp.status, 200);
        assert_eq!(resp.json(), json!({"status": "success", "result": {"book": [], "comic": []}}));
    }

    #[tokio::test]
    async fn test_store_failure_returns_503() {
        let store = FakeStore::new();
        *store.list_error.lock().unwrap() = Some("db down".to_string());
        let client = client(admin_payload(), store, manager(&[]), manager(&[]), &[]);

        assert_eq!(client.get("/view-history/recent").await.status, 503);
    }

    #[tokio::test]
    async fn test_book_lookup_failure_returns_503() {
        let failing = Arc::new(MapManager { fail: true, ..MapManager::default() });
        let client = client(admin_payload(), store_with(&[("book", vec![7])]), failing, manager(&[]), &[]);

        assert_eq!(client.get("/view-history/recent").await.status, 503);
    }

    #[tokio::test]
    async fn test_unauthenticated_is_rejected() {
        let client = TestClient::new();
        assert_eq!(client.get("/view-history/recent").await.status, 401);
    }

    #[test]
    fn test_declares_auth_dependency() {
        let dependencies = route_dependencies("/view-history/recent");
        assert!(dependencies.contains(&"require_auth"), "{dependencies:?}");
    }
}

/// 엔드포인트가 실제 MySQL 스토어에 쓰고, admin 조회로 되읽히는지 확인한다.
///
/// 책 조회만 대역으로 두고 스토어는 진짜를 쓴다(스토어 대역 테스트와 실제 SQL 테스트
/// 사이의 배선 공백을 닫는다).
// DB 잠금은 테스트 전체 동안 잡아야 한다. 테스트마다 런타임과 스레드가 따로라서 await 중에 잡고 있어도 교착하지 않는다.
#[allow(clippy::await_holding_lock)]
mod test_end_to_end_with_real_store {
    use super::*;

    /// `real_store` fixture. 컨테이너를 못 띄우면 panic한다.
    async fn real_store() -> (Arc<ViewHistoryStore>, std::sync::MutexGuard<'static, ()>) {
        // testcontainers의 blocking 러너는 tokio 런타임 안에서 직접 부를 수 없다.
        tokio::task::spawn_blocking(mysql_fixture::mysql_container).await.expect("컨테이너 기동");
        let guard = mysql_fixture::db_lock();
        let store = ViewHistoryStore::new().expect("스토어 연결");
        let mut conn = store.get_connection().expect("연결");
        conn.execute("TRUNCATE TABLE view_history", &[]).expect("TRUNCATE");
        (Arc::new(store), guard)
    }

    #[tokio::test]
    async fn test_recorded_view_is_visible_to_admin() {
        let (store, _guard) = real_store().await;
        let access = FnAccess(Box::new(|book_id, _, content_type| {
            let title = if content_type == "comic" { "만화 제목" } else { "책 제목" };
            Ok(make_book(&format!("{title} {book_id}"), "분류"))
        }));
        let client = admin_client(store.clone(), Some(Arc::new(access)));

        assert_eq!(client.request(Method::POST, "/books/view-history/1", None, Vec::new()).await.json()["result"]["recorded"], json!(true));
        assert_eq!(client.request(Method::POST, "/comics/view-history/2", None, Vec::new()).await.json()["result"]["recorded"], json!(true));
        // 같은 책 재조회는 중복 row 를 만들지 않는다
        assert_eq!(client.request(Method::POST, "/books/view-history/1", None, Vec::new()).await.json()["result"]["recorded"], json!(true));

        let result = client.get("/view-history").await.json()["result"].clone();

        assert_eq!(result["limit"], json!(MAX_RECENT_VIEWS));
        assert_eq!(result["users"].as_array().unwrap().len(), 1);
        let user = &result["users"][0];
        assert_eq!(user["email"], json!("admin@test.com"));
        let book_titles: Vec<&str> = user["book"].as_array().unwrap().iter().map(|item| item["title"].as_str().unwrap()).collect();
        let comic_titles: Vec<&str> = user["comic"].as_array().unwrap().iter().map(|item| item["title"].as_str().unwrap()).collect();
        assert_eq!(book_titles, vec!["책 제목 1"]);
        assert_eq!(comic_titles, vec!["만화 제목 2"]);
    }

    #[tokio::test]
    async fn test_limit_narrows_returned_items() {
        let (store, _guard) = real_store().await;
        let access = FnAccess(Box::new(|book_id, _, _| Ok(make_book(&format!("책 {book_id}"), "분류"))));
        let client = admin_client(store.clone(), Some(Arc::new(access)));
        for book_id in 0..4 {
            client.request(Method::POST, &format!("/books/view-history/{book_id}"), None, Vec::new()).await;
        }

        let result = client.get("/view-history?limit=2").await.json()["result"].clone();

        assert_eq!(result["users"][0]["book"].as_array().unwrap().len(), 2);
    }
}
