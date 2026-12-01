//!
//! `ViewHistoryStore`: 사용자·유형별 최근 조회 이력을 MySQL에 기록하고 되읽는다.
//! 실제 MySQL 컨테이너가 필요한 테스트는 컨테이너를 못 띄우면 건너뛴다.
//!
//! 가정한 API (설계: docs/rust-test-seams.md 3.4, 3.13):
//! - `db::view_history_store::{MAX_RECENT_VIEWS: usize, ViewHistoryStore, ViewHistoryError, create_view_history_store}`
//! - `ViewHistoryStore::new() -> Result<ViewHistoryStore, ViewHistoryError>`: `TM_MYSQL_*` 환경 변수로 접속하고 테이블을 만든다
//! - `ViewHistoryStore::record_view(&self, email: &str, content_type: &str, book_id: i64, title: &str, category: &str) -> Result<(), ViewHistoryError>`
//! - `ViewHistoryStore::list_recent_views(&self, limit: usize) -> Result<Value, ViewHistoryError>`
//! - `ViewHistoryStore::get_connection(&self) -> Result<Box<dyn DbConnection>, DbError>` (구 `_get_connection() -> mysql::Conn`)
//! - `ViewHistoryError::{CoverSourceError(String), BookManagerError(String)}` (`DbError::Other(msg)`는 `BookManagerError(msg)`로 바뀐다)
//! - `create_view_history_store() -> Result<ViewHistoryStore, ViewHistoryError>`
//! - `db::{DbConnection, DbValue, DbError, Row, ConnectionProvider}`: 구 `StoreConnection`은 `DbConnection`이다.
//!   - `trait DbConnection: Send { execute(sql, &[DbValue]) -> Result<u64, DbError>; fetch_all(..) -> Result<Vec<Row>, DbError>; fetch_one(..) -> Result<Option<Row>, DbError>; execute_batch(sql, &[Vec<DbValue>]) -> Result<u64, DbError>; commit(); rollback(); close(); }`
//!   - `DbValue::{Null, Int(i64), Text(String), DateTime(jiff::civil::DateTime)}`는 `PartialEq + Debug`이고 `From<&str>`, `From<i64>`, `From<Value>`를 가진다
//! - (mock seam) `ViewHistoryStore::with_connection_provider(ConnectionProvider) -> ViewHistoryStore`(init_db를 건너뛴다. 구 `with_connection_factory`),
//!   `ViewHistoryStore::with_max_history_rows(self, usize) -> ViewHistoryStore`(구 `set_max_history_rows`)
//! - 로그는 `log::warn!`로 남기고 `common::log_capture::LogCapture`로 수집한다.

#[path = "../../shared/log_capture.rs"]
mod log_capture;
#[path = "../../shared/mysql_fixture.rs"]
mod mysql_fixture;

use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::sleep;
use std::time::Duration;

use db::view_history_store::{MAX_RECENT_VIEWS, ViewHistoryError, ViewHistoryStore, create_view_history_store};
use db::{ConnectionProvider, DbConnection, DbError, DbValue, Row};
use log::Level;
use log_capture::LogCapture;
use serde_json::{Value, json};

/// `store` fixture: 실제 MySQL 컨테이너에 붙은 스토어. 테스트마다 테이블을 비운다.
/// 컨테이너를 못 띄우면 panic한다. 잠금은 테스트가 끝날 때까지 쥔다.
fn fixture() -> (ViewHistoryStore, MutexGuard<'static, ()>) {
    mysql_fixture::mysql_container();
    let guard = mysql_fixture::db_lock();
    let store = ViewHistoryStore::new().expect("스토어 연결");
    let mut conn = store.get_connection().expect("연결");
    conn.execute("TRUNCATE TABLE view_history", &[]).expect("TRUNCATE");
    (store, guard)
}

fn emails(result: &Value) -> Vec<String> {
    result["users"].as_array().unwrap().iter().map(|u| u["email"].as_str().unwrap().to_string()).collect()
}

fn titles(result: &Value, email: &str, content_type: &str) -> Vec<String> {
    let user = result["users"].as_array().unwrap().iter().find(|u| u["email"] == email).expect("사용자");
    user[content_type].as_array().unwrap().iter().map(|item| item["title"].as_str().unwrap().to_string()).collect()
}

/// 최근 조회 목록의 응답 JSON 모양.
fn list(store: &ViewHistoryStore) -> Value {
    serde_json::to_value(store.list_recent_views(MAX_RECENT_VIEWS).unwrap()).unwrap()
}

#[test]
fn test_record_and_list_single_view() {
    let (store, _guard) = fixture();
    store.record_view("a@example.com", "book", 1, "책 하나", "소설").unwrap();

    let result = list(&store);

    assert_eq!(result["limit"], json!(MAX_RECENT_VIEWS));
    assert_eq!(emails(&result), vec!["a@example.com"]);
    let user = &result["users"][0];
    assert_eq!(user["comic"], json!([]));
    assert_eq!(user["book"].as_array().unwrap().len(), 1);
    assert_eq!(user["book"][0]["book_id"], json!(1));
    assert_eq!(user["book"][0]["title"], json!("책 하나"));
    assert_eq!(user["book"][0]["category"], json!("소설"));
    assert_eq!(user["last_viewed_at"], user["book"][0]["viewed_at"]);
}

#[test]
fn test_reviewing_same_book_does_not_duplicate() {
    let (store, _guard) = fixture();
    store.record_view("a@example.com", "book", 1, "원래 제목", "소설").unwrap();
    store.record_view("a@example.com", "book", 1, "바뀐 제목", "에세이").unwrap();

    let result = list(&store);
    let user = &result["users"][0];

    // 같은 책은 row 가 하나뿐이고 스냅샷이 최신으로 갱신된다
    assert_eq!(user["book"].as_array().unwrap().len(), 1);
    assert_eq!(user["book"][0]["title"], json!("바뀐 제목"));
    assert_eq!(user["book"][0]["category"], json!("에세이"));
}

#[test]
fn test_reviewing_moves_book_to_front() {
    let (store, _guard) = fixture();
    for (book_id, title) in [(1, "첫째"), (2, "둘째"), (3, "셋째")] {
        store.record_view("a@example.com", "book", book_id, title, "").unwrap();
        sleep(Duration::from_millis(10));
    }

    assert_eq!(titles(&list(&store), "a@example.com", "book"), vec!["셋째", "둘째", "첫째"]);

    // 가장 오래된 책을 다시 열면 맨 앞으로 온다
    sleep(Duration::from_millis(1100)); // viewed_at 은 초 단위라 순서를 확실히 벌린다
    store.record_view("a@example.com", "book", 1, "첫째", "").unwrap();

    assert_eq!(titles(&list(&store), "a@example.com", "book")[0], "첫째");
}

#[test]
fn test_keeps_only_max_recent_views_per_type() {
    let (store, _guard) = fixture();
    let overflow = MAX_RECENT_VIEWS + 5;
    for book_id in 0..overflow {
        store.record_view("a@example.com", "book", book_id as i64, &format!("책 {book_id}"), "").unwrap();
    }

    let result = list(&store);
    assert_eq!(result["users"][0]["book"].as_array().unwrap().len(), MAX_RECENT_VIEWS);

    // DB 에도 상한만 남아야 한다(초과분은 기록 시점에 정리)
    let mut conn = store.get_connection().unwrap();
    let row = conn.fetch_one("SELECT COUNT(*) AS cnt FROM view_history WHERE email = ? AND content_type = ?", &[DbValue::from("a@example.com"), DbValue::from("book")]).unwrap().unwrap();
    assert_eq!(row["cnt"], DbValue::Int(MAX_RECENT_VIEWS as i64));
}

#[test]
fn test_book_and_comic_limits_are_independent() {
    let (store, _guard) = fixture();
    for book_id in 0..MAX_RECENT_VIEWS + 3 {
        store.record_view("a@example.com", "book", book_id as i64, &format!("책 {book_id}"), "").unwrap();
    }
    for book_id in 0..MAX_RECENT_VIEWS + 3 {
        store.record_view("a@example.com", "comic", book_id as i64, &format!("만화 {book_id}"), "").unwrap();
    }

    let result = list(&store);
    let user = &result["users"][0];

    assert_eq!(user["book"].as_array().unwrap().len(), MAX_RECENT_VIEWS);
    assert_eq!(user["comic"].as_array().unwrap().len(), MAX_RECENT_VIEWS);
    // 같은 book_id 라도 유형이 다르면 별개 이력이다
    assert!(user["book"].as_array().unwrap().iter().all(|item| item["title"].as_str().unwrap().starts_with("책")));
    assert!(user["comic"].as_array().unwrap().iter().all(|item| item["title"].as_str().unwrap().starts_with("만화")));
}

#[test]
fn test_users_ordered_by_most_recent_activity() {
    let (store, _guard) = fixture();
    store.record_view("old@example.com", "book", 1, "오래된 조회", "").unwrap();
    sleep(Duration::from_millis(1100));
    store.record_view("new@example.com", "comic", 2, "최근 조회", "").unwrap();

    assert_eq!(emails(&list(&store)), vec!["new@example.com", "old@example.com"]);
}

#[test]
fn test_users_are_isolated() {
    let (store, _guard) = fixture();
    store.record_view("a@example.com", "book", 1, "A 의 책", "").unwrap();
    store.record_view("b@example.com", "book", 2, "B 의 책", "").unwrap();

    let result = list(&store);

    assert_eq!(titles(&result, "a@example.com", "book"), vec!["A 의 책"]);
    assert_eq!(titles(&result, "b@example.com", "book"), vec!["B 의 책"]);
}

#[test]
fn test_limit_argument_caps_returned_items() {
    let (store, _guard) = fixture();
    for book_id in 0..5 {
        store.record_view("a@example.com", "book", book_id, &format!("책 {book_id}"), "").unwrap();
    }

    let result = store.list_recent_views(2).unwrap();

    assert_eq!(result.limit, 2);
    assert_eq!(result.users[0].book.len(), 2);
}

#[test]
fn test_snapshot_survives_when_source_book_is_gone() {
    // 책이 삭제돼도 이력은 조회 시점 제목을 그대로 보여준다(원본 join 없음).
    let (store, _guard) = fixture();
    store.record_view("a@example.com", "book", 999, "삭제될 책", "소설").unwrap();

    let result = list(&store);
    let user = &result["users"][0];

    assert_eq!(user["book"][0]["title"], json!("삭제될 책"));
    assert_eq!(user["book"][0]["book_id"], json!(999));
}

#[test]
fn test_rejects_unknown_content_type() {
    let (store, _guard) = fixture();
    match store.record_view("a@example.com", "magazine", 1, "x", "") {
        Err(ViewHistoryError::InvalidInput(message)) => assert!(message.contains("content_type"), "{message}"),
        other => panic!("ValueError(content_type)를 기대했다: {other:?}"),
    }
}

/// 실패 지점을 심은 가짜 연결이 남기는 호출 기록.
#[derive(Default)]
struct Flags {
    began: bool,
    committed: bool,
    rolled_back: bool,
}

#[test]
fn test_record_view_rolls_back_and_reraises_on_db_error() {
    /// 두 번째 `execute`에서 실패하는 가짜 연결. 커서가 연결과 같은 호출 횟수와 기록을 공유한다.
    struct FailingConn {
        calls: Arc<Mutex<usize>>,
        flags: Arc<Mutex<Flags>>,
    }

    struct FailingCursor {
        calls: Arc<Mutex<usize>>,
    }

    impl FailingCursor {
        fn run(&mut self, _sql: &str, _params: &[DbValue]) -> Result<(), DbError> {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            if *calls == 2 {
                return Err(DbError::Other("trim failed".to_string()));
            }
            Ok(())
        }

        fn run_batch(&mut self, _sql: &str, _seq: &[Vec<DbValue>]) -> Result<(), DbError> {
            unreachable!("record_view는 execute_batch를 쓰지 않는다")
        }

        fn take_all(&mut self) -> Option<Vec<Row>> {
            unreachable!("record_view는 행을 읽지 않는다")
        }

        fn take_one(&mut self) -> Option<Row> {
            unreachable!("record_view는 행을 읽지 않는다")
        }

        fn rowcount(&self) -> u64 {
            0
        }
    }

    impl FailingConn {
        /// 문장 하나를 실행할 cursor 대역.
        fn open_cursor(&mut self) -> FailingCursor {
            // DbConnection에는 begin이 없다. 트랜잭션은 첫 커서를 얻을 때 시작한다고 본다.
            self.flags.lock().unwrap().began = true;
            FailingCursor { calls: self.calls.clone() }
        }
    }

    impl DbConnection for FailingConn {
        fn execute(&mut self, sql: &str, params: &[DbValue]) -> Result<u64, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.rowcount())
        }

        fn fetch_all(&mut self, sql: &str, params: &[DbValue]) -> Result<Vec<Row>, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.take_all().unwrap_or_default())
        }

        fn fetch_one(&mut self, sql: &str, params: &[DbValue]) -> Result<Option<Row>, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.take_one())
        }

        fn execute_batch(&mut self, sql: &str, rows: &[Vec<DbValue>]) -> Result<u64, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run_batch(sql, rows)?;
            Ok(cursor.rowcount())
        }

        fn commit(&mut self) -> Result<(), DbError> {
            self.flags.lock().unwrap().committed = true;
            Ok(())
        }

        fn rollback(&mut self) -> Result<(), DbError> {
            self.flags.lock().unwrap().rolled_back = true;
            Ok(())
        }

        fn close(&mut self) {}
    }

    let flags = Arc::new(Mutex::new(Flags::default()));
    let factory_flags = flags.clone();
    let provider: ConnectionProvider = Arc::new(move || Ok(Box::new(FailingConn { calls: Arc::new(Mutex::new(0)), flags: factory_flags.clone() }) as Box<dyn DbConnection>));
    let store = ViewHistoryStore::with_connection_provider(provider);

    match store.record_view("a@example.com", "book", 1, "책", "") {
        Err(ViewHistoryError::Storage(message)) => assert!(message.contains("trim failed"), "{message}"),
        other => panic!("RuntimeError(trim failed)를 기대했다: {other:?}"),
    }

    let flags = flags.lock().unwrap();
    assert!(flags.began);
    assert!(!flags.committed);
    assert!(flags.rolled_back);
}

#[test]
fn test_list_recent_views_warns_and_skips_unknown_content_type() {
    type Executed = Arc<Mutex<Vec<(String, Vec<DbValue>)>>>;

    /// `execute`가 받은 (SQL, 파라미터)를 기록하고 `rows`를 돌려주는 가짜 연결.
    struct RowsConn {
        rows: Vec<Row>,
        executed: Executed,
    }

    struct RowsCursor {
        rows: Vec<Row>,
        executed: Executed,
    }

    impl RowsCursor {
        fn run(&mut self, sql: &str, params: &[DbValue]) -> Result<(), DbError> {
            self.executed.lock().unwrap().push((sql.to_string(), params.to_vec()));
            Ok(())
        }

        fn run_batch(&mut self, _sql: &str, _seq: &[Vec<DbValue>]) -> Result<(), DbError> {
            unreachable!()
        }

        fn take_all(&mut self) -> Option<Vec<Row>> {
            Some(self.rows.clone())
        }

        fn take_one(&mut self) -> Option<Row> {
            unreachable!()
        }

        fn rowcount(&self) -> u64 {
            0
        }
    }

    impl RowsConn {
        /// 문장 하나를 실행할 cursor 대역.
        fn open_cursor(&mut self) -> RowsCursor {
            RowsCursor { rows: self.rows.clone(), executed: self.executed.clone() }
        }
    }

    impl DbConnection for RowsConn {
        fn execute(&mut self, sql: &str, params: &[DbValue]) -> Result<u64, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.rowcount())
        }

        fn fetch_all(&mut self, sql: &str, params: &[DbValue]) -> Result<Vec<Row>, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.take_all().unwrap_or_default())
        }

        fn fetch_one(&mut self, sql: &str, params: &[DbValue]) -> Result<Option<Row>, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run(sql, params)?;
            Ok(cursor.take_one())
        }

        fn execute_batch(&mut self, sql: &str, rows: &[Vec<DbValue>]) -> Result<u64, DbError> {
            let mut cursor = self.open_cursor();
            cursor.run_batch(sql, rows)?;
            Ok(cursor.rowcount())
        }

        fn commit(&mut self) -> Result<(), DbError> {
            unreachable!("list_recent_views는 트랜잭션을 쓰지 않는다")
        }

        fn rollback(&mut self) -> Result<(), DbError> {
            unreachable!("list_recent_views는 트랜잭션을 쓰지 않는다")
        }

        fn close(&mut self) {}
    }

    let rows: Vec<Row> = vec![
        json!({"email": "book@example.com", "content_type": "magazine", "book_id": 1, "title": "잡지", "category": "", "viewed_at": 20}),
        json!({"email": "book@example.com", "content_type": "book", "book_id": 2, "title": "책", "category": "소설", "viewed_at": 10}),
    ]
    .into_iter()
    .map(|row| row.as_object().unwrap().iter().map(|(k, v)| (k.clone(), DbValue::from(v.clone()))).collect())
    .collect();
    let row_count = rows.len();
    let executed = Arc::new(Mutex::new(Vec::new()));
    let (provider_rows, provider_executed) = (rows.clone(), executed.clone());
    let provider: ConnectionProvider = Arc::new(move || Ok(Box::new(RowsConn { rows: provider_rows.clone(), executed: provider_executed.clone() }) as Box<dyn DbConnection>));
    let store = ViewHistoryStore::with_connection_provider(provider).with_max_history_rows(row_count);
    let logs = LogCapture::start(Level::Warn);

    let result = serde_json::to_value(store.list_recent_views(MAX_RECENT_VIEWS).unwrap()).unwrap();

    assert_eq!(executed.lock().unwrap()[0].1, vec![DbValue::Int(row_count as i64)]);
    assert_eq!(
        result,
        json!({
            "limit": MAX_RECENT_VIEWS,
            "users": [{
                "email": "book@example.com",
                "last_viewed_at": 10,
                "book": [{"book_id": 2, "title": "책", "category": "소설", "viewed_at": 10}],
                "comic": [],
            }],
        })
    );
    let text = logs.text();
    assert!(text.contains("조회 이력이 상한"), "{text}");
    assert!(text.contains("알 수 없는 content_type"), "{text}");
}

#[test]
fn test_empty_store_returns_no_users() {
    let (store, _guard) = fixture();
    assert_eq!(list(&store), json!({"limit": MAX_RECENT_VIEWS, "users": []}));
}

#[test]
fn test_long_title_is_stored() {
    let (store, _guard) = fixture();
    let long_title = "가".repeat(500);
    store.record_view("a@example.com", "book", 1, &long_title, "").unwrap();

    assert_eq!(list(&store)["users"][0]["book"][0]["title"], json!(long_title));
}

#[test]
fn test_latest_view_picks_most_recent_per_type_for_one_user() {
    let (store, _guard) = fixture();
    let store = store.with_clock(Arc::new(StepClock(Mutex::new(1_000.0))));
    store.record_view("a@example.com", "book", 1, "책 1", "소설").unwrap();
    store.record_view("a@example.com", "book", 4, "책 4", "소설").unwrap();
    store.record_view("a@example.com", "comic", 2, "만화", "웹툰").unwrap();
    store.record_view("b@example.com", "book", 3, "남의 책", "소설").unwrap();

    assert_eq!(store.latest_view("a@example.com", "book").unwrap(), Some(4));
    assert_eq!(store.latest_view("a@example.com", "comic").unwrap(), Some(2));

    store.record_view("a@example.com", "book", 1, "책 1", "소설").unwrap();
    assert_eq!(store.latest_view("a@example.com", "book").unwrap(), Some(1));
    assert_eq!(store.latest_view("b@example.com", "comic").unwrap(), None);
}

#[test]
fn test_latest_view_rejects_unknown_content_type() {
    let (store, _guard) = fixture();
    assert!(matches!(store.latest_view("a@example.com", "movie"), Err(ViewHistoryError::InvalidInput(_))));
}

#[test]
fn test_latest_view_is_none_without_history() {
    let (store, _guard) = fixture();
    assert_eq!(store.latest_view("nobody@example.com", "book").unwrap(), None);
}

#[test]
fn test_recent_views_returns_one_users_type_newest_first_up_to_limit() {
    let (store, _guard) = fixture();
    let store = store.with_clock(Arc::new(StepClock(Mutex::new(1_000.0))));
    store.record_view("a@example.com", "book", 1, "책 1", "소설").unwrap();
    store.record_view("a@example.com", "book", 2, "책 2", "시").unwrap();
    store.record_view("a@example.com", "book", 3, "책 3", "소설").unwrap();
    store.record_view("a@example.com", "comic", 9, "만화", "웹툰").unwrap();
    store.record_view("b@example.com", "book", 4, "남의 책", "소설").unwrap();

    let views = store.recent_views("a@example.com", "book", 2).unwrap();

    let ids: Vec<i64> = views.iter().map(|view| view.book_id).collect();
    assert_eq!(ids, vec![3, 2]);
    assert_eq!(views[1].title, "책 2");
    assert_eq!(views[1].category, "시");
    assert_eq!(views[1].viewed_at, 1_002);
    assert_eq!(store.recent_views("b@example.com", "comic", 5).unwrap(), Vec::new());
}

#[test]
fn test_recent_views_rejects_unknown_content_type() {
    let (store, _guard) = fixture();
    assert!(matches!(store.recent_views("a@example.com", "movie", 5), Err(ViewHistoryError::InvalidInput(_))));
}

/// 부를 때마다 1초씩 흐르는 시계. 같은 초에 기록한 이력의 순서를 고정한다.
struct StepClock(Mutex<f64>);

impl sysdeps::Clock for StepClock {
    fn now(&self) -> f64 {
        let mut now = self.0.lock().unwrap();
        *now += 1.0;
        *now
    }
    fn monotonic(&self) -> f64 {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, _seconds: f64) {}
}

#[test]
fn test_factory_returns_store() {
    mysql_fixture::mysql_container();
    let _guard = mysql_fixture::db_lock();
    assert!(create_view_history_store().is_ok());
}

struct FixedClock(f64);

impl sysdeps::Clock for FixedClock {
    fn now(&self) -> f64 {
        self.0
    }
    fn monotonic(&self) -> f64 {
        self.0
    }
    fn sleep(&self, _seconds: f64) {}
}

#[test]
fn test_injected_clock_sets_viewed_at_and_select_statements_count_rows() {
    let (store, _guard) = fixture();
    let store = store.with_clock(Arc::new(FixedClock(1_700_000_000.0)));
    store.record_view("a@example.com", "book", 1, "책", "소설").unwrap();
    assert_eq!(list(&store)["users"][0]["book"][0]["viewed_at"], json!(1_700_000_000_i64));
    // 행을 돌려주는 문장을 execute로 실행하면 읽은 행 수를 돌려준다.
    assert_eq!(store.get_connection().unwrap().execute("SELECT 1 AS one", &[]).unwrap(), 1);
}
