#[path = "../common/mod.rs"]
mod common;
use auth_manager::auth_service::Claims;
use backend::api_router::{AppDeps, AuthMode, CategoryMappingApi, MappingError, app_with};
use book_manager::{BookManager, BookManagerDeps};
use common::TestClient;
use common::es_fake::{FakeEsManager, Hit};
use search_manager::{CoverFileHit, CoverFileHits};
use serde_json::{Value, json};
use std::sync::Arc;

fn doc(category: &str) -> Value {
    json!({"category":category,"title":"책","author":"저자","file_path":"public/book.pdf","file_type":"pdf","file_size":100,"updated_time":"2026-10-25T00:00:00"})
}
struct Policy;
impl CategoryMappingApi for Policy {
    fn get_hidden_categories(&self, kind: &str) -> Result<Vec<String>, MappingError> {
        Ok(vec![format!("hidden-{kind}")])
    }
    fn get_latest_excluded_categories(&self, kind: &str) -> Result<Vec<String>, MappingError> {
        Ok(vec![format!("hidden-{kind}"), "old".into()])
    }
}
fn client(es: Arc<FakeEsManager>, role: &str, comics: bool) -> TestClient {
    common::setup_env();
    let managers = BookManagerDeps::new("/tmp/catalog-library".into(), es);
    let deps = AppDeps::new(AuthMode::AuthOnly(Claims { role: role.to_string(), ..Claims::default() })).with_category_mapping(Arc::new(Policy));
    let deps =
        if comics { deps.with_comics_manager(Arc::new(book_manager::comics_manager::ComicsManager::with_deps(managers))) } else { deps.with_book_manager(Arc::new(BookManager::with_deps(managers))) };
    TestClient::with_app(app_with(deps))
}

#[tokio::test]
async fn metadata_returns_relative_path_and_manager_errors() {
    for (prefix, comics) in [("", false), ("/comics", true)] {
        let es = FakeEsManager::with_doc(doc("public"));
        let client = client(es.clone(), "viewer", comics);
        let response = client.get(&format!("{prefix}/books/7")).await;
        assert_eq!(response.status, 200, "{}", response.text());
        let body = response.json();
        assert_eq!(body["status"], "success");
        assert_eq!(body["result"]["book_id"], 7);
        assert_eq!(body["result"]["file_path"], "public/book.pdf");
        assert!(body["result"].get("summary").is_none());
        assert_eq!(es.calls_of("search_by_id").len(), 1);
        es.fail("search_by_id", "lookup failed");
        assert_eq!(client.get(&format!("{prefix}/books/7")).await.json(), json!({"status":"failure","error":"lookup failed"}));
        assert_eq!(client.get(&format!("{prefix}/books/invalid")).await.status, 422);
    }
}

#[tokio::test]
async fn hidden_book_and_category_descendants_are_denied() {
    for (prefix, kind, comics) in [("", "book", false), ("/comics", "comic", true)] {
        let es = FakeEsManager::with_doc(doc(&format!("hidden-{kind}/child")));
        let client = client(es.clone(), "viewer", comics);
        for path in ["books/7".to_string(), "similar/7".into(), format!("categories/hidden-{kind}/child")] {
            assert_eq!(client.get(&format!("{prefix}/{path}")).await.status, 403, "{path}");
        }
        assert!(es.calls_of("search_similar_docs_paged").is_empty());
        assert!(es.calls_of("search_by_category").is_empty());
    }
}

#[tokio::test]
async fn categories_filter_only_hidden_trees_for_viewers() {
    for role in ["viewer", "admin"] {
        let es = FakeEsManager::new();
        es.with(|s| s.aggregate = [("hidden-book".into(), 2), ("hidden-book/child".into(), 3), ("hidden-bookish".into(), 4), ("public".into(), 1)].into());
        let client = client(es.clone(), role, false);
        let response = client.get("/categories").await;
        assert_eq!(response.status, 200);
        let result = response.json()["result"].clone();
        assert_eq!(result["public"], 1);
        assert_eq!(result["hidden-bookish"], 4);
        assert_eq!(result.get("hidden-book").is_some(), role == "admin");
        es.fail("search_and_aggregate_by_category", "aggregate failed");
        assert_eq!(client.get("/categories").await.json(), json!({"status":"failure","error":"aggregate failed"}));
    }
}

#[tokio::test]
async fn category_list_supports_legacy_and_cursor_contracts() {
    let es = FakeEsManager::new();
    es.with(|s| s.category_docs = vec![Hit::new(1, doc("public/sub"), 0.0)]);
    let client = client(es.clone(), "viewer", false);
    let legacy = client.get("/categories/public/sub").await;
    assert_eq!(legacy.status, 200);
    assert_eq!(legacy.json()["result"][0]["book_id"], 1);
    assert!(legacy.json().get("total").is_none());
    let paged = client.get("/categories/public/sub?limit=5").await;
    assert_eq!(paged.json()["status"], "success");
    assert!(paged.json().get("total").is_some());
    assert!(paged.json().get("next_cursor").is_some());
    assert_eq!(es.calls_of("search_by_category_paged"), vec![json!(["public/sub", 5, null])]);
    assert_eq!(client.get("/categories/public?limit=5&cursor=bad").await.json(), json!({"status":"failure","error":"invalid cursor"}));
}

#[tokio::test]
async fn latest_merges_hidden_and_latest_exclusions_and_validates_limit() {
    for (prefix, kind, comics) in [("", "book", false)] {
        let es = FakeEsManager::new();
        es.with(|s| s.latest_docs = (vec![Hit::new(1, doc("public"), 0.0)], 12));
        let client = client(es.clone(), "viewer", comics);
        let response = client.get(&format!("{prefix}/latest?limit=20")).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.json()["total"], 12);
        assert_eq!(es.calls_of("search_latest_docs"), vec![json!([20, [format!("hidden-{kind}"), "old"]])]);
        for limit in ["0", "2001", "bad"] {
            assert_eq!(client.get(&format!("{prefix}/latest?limit={limit}")).await.status, 422);
        }
    }
}

#[tokio::test]
async fn comics_latest_pages_one_card_per_work_with_fallbacks() {
    let episode = |n: u32| {
        let mut doc = doc("1_웹툰/작품");
        doc["file_path"] = json!(format!("1_웹툰/작품/작품 {n}화.pdf"));
        doc["title"] = json!(format!("작품 {n}화"));
        doc
    };
    let es = FakeEsManager::new();
    es.with(|s| {
        s.cover_stats = [("1_웹툰/작품".to_string(), (51, 300.0, 0.0)), ("1_웹툰".to_string(), (1, 100.0, 0.0))].into();
        s.cover_files = CoverFileHits { hits: vec![CoverFileHit::new(30, doc("1_웹툰"), vec![json!(100), json!(0), json!("public/book.pdf")])], total: 1 };
        s.group_representatives = [("1_웹툰/작품".to_string(), vec![(1, episode(1)), (2, episode(2)), (3, episode(3))])].into();
    });
    let client = client(es.clone(), "viewer", true);

    let body = client.get("/comics/latest?limit=1&cursor=").await.json();

    assert_eq!(body["status"], "success");
    assert_eq!(body["total"], 2);
    assert!(body["next_cursor"].is_string());
    let result = body["result"].as_array().unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["book_id"], 1);
    assert_eq!(result[0]["display_title"], "작품");
    assert_eq!(result[0]["fallbacks"][0]["book_id"], 2);
    assert_eq!(result[0]["fallbacks"][0]["file_path"], "1_웹툰/작품/작품 2화.pdf");
    // 대체 표지는 경로순 두 번째 권 하나뿐이다.
    assert_eq!(result[0]["fallbacks"].as_array().unwrap().len(), 1);
    // 화면이 표지 URL에 붙이는 서버 표지 캐시 버전을 대표 권과 대체 권 모두에 싣는다.
    let version = book_manager::BookManager::COVER_CACHE_VERSION;
    assert_eq!(result[0]["cover_version"], version);
    assert_eq!(result[0]["fallbacks"][0]["cover_version"], version);
    assert_eq!(es.calls_of("search_cover_files_paged"), vec![json!([["1_웹툰"], 1, null, ["hidden-comic", "old"]])]);
    assert_eq!(es.calls_of("search_group_representatives"), vec![json!([["1_웹툰/작품"], ["hidden-comic", "old"]])]);
    assert!(es.calls_of("search_latest_docs").is_empty());
    for limit in ["0", "2001", "bad"] {
        assert_eq!(client.get(&format!("/comics/latest?limit={limit}")).await.status, 422);
    }
    es.fail("aggregate_cover_categories", "stats failed");
    assert_eq!(client.get("/comics/latest").await.json(), json!({"status":"failure","error":"stats failed"}));
}

#[tokio::test]
async fn search_forwards_filters_and_preserves_total_score_and_errors() {
    for (prefix, kind, comics) in [("", "book", false), ("/comics", "comic", true)] {
        let es = FakeEsManager::new();
        es.with(|s| s.keyword_paged = (vec![Hit::new(1, doc("public"), 2.5)], 42));
        let client = client(es.clone(), "viewer", comics);
        let response = client.get(&format!("{prefix}/search/hello?limit=7&offset=14&category=public&exclude_categories=old,%20hidden-{kind},,")).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.json()["total"], 42);
        assert_eq!(es.calls_of("search_by_keyword_paged"), vec![json!({"keyword":"hello","size":7,"offset":14,"category":"public","exclude_categories":["old",format!("hidden-{kind}")]})]);
        es.fail("search_by_keyword_paged", "search failed");
        assert_eq!(client.get(&format!("{prefix}/search/hello")).await.json(), json!({"status":"failure","error":"search failed"}));
    }
}

#[tokio::test]
async fn similar_filters_hidden_results_and_falls_back_to_original() {
    let es = FakeEsManager::with_doc(doc("public"));
    es.with(|s| s.similar_paged = (vec![Hit::new(2, doc("hidden-book/child"), 1.0), Hit::new(3, doc("public"), 1.0)], 99));
    let client = client(es.clone(), "viewer", false);
    let response = client.get("/similar/1?offset=10&limit=5").await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["total"], 1);
    assert_eq!(response.json()["result"][0]["book_id"], 3);
    let args = es.calls_of("search_similar_docs_paged");
    assert_eq!(args[0]["size"], 5);
    assert_eq!(args[0]["offset"], 10);
    es.with(|s| s.similar_paged = (vec![], 0));
    let response = client.get("/similar/1").await;
    assert_eq!(response.json()["status"], "success");
    assert_eq!(response.json()["total"], 1);
    assert_eq!(response.json()["result"][0]["book_id"], 1);
    // 결과가 모두 숨긴 카테고리면 원래 책으로 대신한다.
    es.with(|s| s.similar_paged = (vec![Hit::new(2, doc("hidden-book/child"), 1.0)], 1));
    let response = client.get("/similar/1").await;
    assert_eq!(response.json()["result"][0]["book_id"], 1);
}

#[tokio::test]
async fn latest_is_unavailable_without_the_exclusion_policy_store() {
    common::setup_env();
    let managers = BookManagerDeps::new("/tmp/catalog-library".into(), FakeEsManager::new());
    // 관리자는 숨김 목록 없이 지나가고, 최신 목록 제외 정책을 읽을 때 저장소가 필요하다.
    let deps = AppDeps::new(AuthMode::AuthOnly(Claims { role: "admin".to_string(), ..Claims::default() }))
        .with_category_mapping_factory(|| Err("mapping store down".into()))
        .with_book_manager(Arc::new(BookManager::with_deps(managers)));
    assert_eq!(TestClient::with_app(app_with(deps)).get("/latest").await.status, 503);
}

#[tokio::test]
async fn all_catalog_routes_require_auth() {
    let client = TestClient::with_app(app_with(AppDeps::new(AuthMode::Cookies)));
    for prefix in ["", "/comics"] {
        for path in ["/books/1", "/categories", "/categories/public", "/latest", "/similar/1", "/search/hello"] {
            assert_eq!(client.get(&format!("{prefix}{path}")).await.status, 401, "{prefix}{path}");
        }
    }
}
