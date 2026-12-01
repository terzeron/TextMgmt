//! 조회 이력 라우트: 책·만화 조회 기록과 목록.
//!
//! 책 라우터는 루트, 만화 라우터는 `/comics` prefix에 붙으므로 경로는 `/books/view-history/{id}`와 `/comics/view-history/{id}`다.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::app_deps::AppDeps;
use super::book_routes::{book_view, hidden_categories, manager_for, parse_book_id};
use super::error_responses::{ApiError, ApiResult, RequestValidationError};
use super::request_extractors::{ApiQuery, RequireAdmin, RequireAuth};
use super::route_registry::Routes;
use auth_manager::auth_service::Claims;
use auth_manager::category_access_checker::is_hidden_category;
use book_manager::BookManagerApi;
use book_manager::book_metadata::{Book, BookLookupError};
use book_manager::cover_list::work_directory;
use db::view_history_store::MAX_RECENT_VIEWS;

pub(super) fn routes() -> Routes {
    Routes::new()
        .post("/books/view-history/{book_id}", &["require_auth"], record_book_view)
        .post("/comics/view-history/{book_id}", &["require_auth"], record_comic_view)
        .get("/view-history", &["require_admin"], list_view_history)
        .get("/view-history/latest", &["require_auth"], latest_view)
        .get("/view-history/recent", &["require_auth"], recent_views)
}

/// `/view-history/recent`가 유형마다 돌려주는 최대 항목 수.
const RECENT_PAGE_SIZE: usize = 10;

/// `book_id` 경로 값 검증. 정수가 아니면 422다.
async fn record_book_view(State(deps): State<Arc<AppDeps>>, RequireAuth(payload): RequireAuth, Path(book_id): Path<String>) -> ApiResult<Json<Value>> {
    record_view(&deps, &payload, parse_book_id(&book_id)?, "book").await
}

async fn record_comic_view(State(deps): State<Arc<AppDeps>>, RequireAuth(payload): RequireAuth, Path(book_id): Path<String>) -> ApiResult<Json<Value>> {
    record_view(&deps, &payload, parse_book_id(&book_id)?, "comic").await
}

/// 열람 뷰어 진입을 1건 기록한다. 제목·카테고리는 클라이언트를 믿지 않고 서버 레코드에서 뜬다.
/// 접근 검사를 먼저 하므로 viewer가 볼 수 없는 책을 기록하거나 존재 확인 수단으로 쓰는 것도 막힌다.
async fn record_view(deps: &AppDeps, payload: &Claims, book_id: i64, content_type: &str) -> ApiResult<Json<Value>> {
    log::debug!("# record_book_view(book_id={book_id})");
    let book = deps.book_access().get_book_and_ensure_viewer_access(book_id, payload, content_type).await?;
    let email = payload.email.as_str();
    let recorded = deps
        .view_history()
        .map_err(|e| e.to_string())
        .and_then(|store| store.record_view(email, content_type, book_id, &book.title, book.category.as_deref().unwrap_or("")).map_err(|e| e.to_string()));
    // 이력 기록 실패가 열람을 막아서는 안 된다. 실패는 로그로 드러내고 응답에도 표시한다.
    if let Err(e) = &recorded {
        log::warn!("조회 이력 기록 실패 (content_type={content_type}, book_id={book_id}): {e}");
    }
    Ok(Json(json!({"status": "success", "result": {"recorded": recorded.is_ok()}})))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

/// 사용자별 최근 조회 목록(책/만화 각각)을 돌려준다.
async fn list_view_history(State(deps): State<Arc<AppDeps>>, RequireAdmin(_): RequireAdmin, ApiQuery(query): ApiQuery<LimitQuery>) -> ApiResult<Json<Value>> {
    let max = MAX_RECENT_VIEWS as i64;
    let limit = query.limit.unwrap_or(max);
    if limit < 1 {
        return Err(RequestValidationError::single(&["query", "limit"], "Input should be greater than or equal to 1", json!(limit)).into());
    }
    if limit > max {
        return Err(RequestValidationError::single(&["query", "limit"], &format!("Input should be less than or equal to {max}"), json!(limit)).into());
    }
    let result = deps.view_history().map_err(|e| e.to_string()).and_then(|store| store.list_recent_views(limit as usize).map_err(|e| e.to_string()));
    match result {
        Ok(result) => Ok(Json(json!({"status": "success", "result": result}))),
        Err(e) => {
            log::error!("view_history_store.list_recent_views() failed: {e}");
            Err(ApiError::unavailable())
        }
    }
}

/// 로그인한 사용자가 마지막으로 연 책 1권과 만화 1권을 표지 표시용 책 정보와 함께 돌려준다.
/// 유형마다 이력이 없거나, 책이 사라졌거나, viewer가 더는 볼 수 없는 카테고리면 그 유형은 null이다.
async fn latest_view(State(deps): State<Arc<AppDeps>>, RequireAuth(payload): RequireAuth) -> ApiResult<Json<Value>> {
    let book = latest_of(&deps, &payload, "book").await?;
    let comic = latest_of(&deps, &payload, "comic").await?;
    Ok(Json(json!({"status": "success", "result": {"book": book, "comic": comic}})))
}

/// 한 유형의 최근 조회 책. 보여 줄 수 없으면 `None`이다.
async fn latest_of(deps: &AppDeps, payload: &Claims, content_type: &str) -> ApiResult<Option<Value>> {
    let book_id = match deps.view_history().map_err(|e| e.to_string()).and_then(|store| store.latest_view(&payload.email, content_type).map_err(|e| e.to_string())) {
        Ok(Some(book_id)) => book_id,
        Ok(None) => return Ok(None),
        Err(e) => {
            log::error!("view_history_store.latest_view() failed: {e}");
            return Err(ApiError::unavailable());
        }
    };
    let comics = content_type == "comic";
    let manager = manager_for(deps, comics)?;
    let hidden = hidden_categories(deps, payload, comics)?;
    let Some(book) = lookup_visible(manager.as_ref(), &hidden, book_id).await? else { return Ok(None) };
    Ok(Some(cover_view(manager.as_ref(), &book, &hidden, comics).await))
}

/// 로그인한 사용자가 최근에 연 책과 만화를 유형마다 많아야 `RECENT_PAGE_SIZE`건, 최근순으로 돌려준다.
/// 항목 모양은 `/view-history/latest`와 같다. 만화는 같은 작품의 여러 권을 마지막에 본 권 1건으로 합친다.
async fn recent_views(State(deps): State<Arc<AppDeps>>, RequireAuth(payload): RequireAuth) -> ApiResult<Json<Value>> {
    let book = recent_of(&deps, &payload, "book").await?;
    let comic = recent_of(&deps, &payload, "comic").await?;
    Ok(Json(json!({"status": "success", "result": {"book": book, "comic": comic}})))
}

/// 한 유형의 최근 조회 목록. 사라졌거나 숨김 카테고리인 책은 건너뛰고 뒤 항목으로 채운다.
async fn recent_of(deps: &AppDeps, payload: &Claims, content_type: &str) -> ApiResult<Vec<Value>> {
    let views = match deps.view_history().map_err(|e| e.to_string()).and_then(|store| store.recent_views(&payload.email, content_type, MAX_RECENT_VIEWS).map_err(|e| e.to_string())) {
        Ok(views) => views,
        Err(e) => {
            log::error!("view_history_store.recent_views() failed: {e}");
            return Err(ApiError::unavailable());
        }
    };
    if views.is_empty() {
        return Ok(Vec::new());
    }
    let comics = content_type == "comic";
    let manager = manager_for(deps, comics)?;
    let hidden = hidden_categories(deps, payload, comics)?;
    let mut seen_works = HashSet::new();
    let mut out = Vec::new();
    for view in views {
        if out.len() == RECENT_PAGE_SIZE {
            break;
        }
        let Some(book) = lookup_visible(manager.as_ref(), &hidden, view.book_id).await? else { continue };
        if comics {
            // 작품 디렉터리가 아니면 권마다 따로 센다.
            let key = work_directory(&book.category).map_or(format!("#{}", book.book_id), |(key, _)| key);
            if !seen_works.insert(key) {
                continue;
            }
        }
        out.push(cover_view(manager.as_ref(), &book, &hidden, comics).await);
    }
    Ok(out)
}

/// 이력의 책을 다시 조회한다. 책이 사라졌거나 숨김 카테고리면 `None`이다. 그 밖의 조회 실패는 503이다.
async fn lookup_visible(manager: &dyn BookManagerApi, hidden: &[String], book_id: i64) -> ApiResult<Option<Book>> {
    let book = match manager.get_book(book_id).await {
        Ok(book) => book,
        Err(BookLookupError::NotFound(_)) => return Ok(None),
        Err(e) => {
            log::warn!("최근 조회 책을 찾지 못했다: book_id={book_id}, {e}");
            return Err(ApiError::unavailable());
        }
    };
    Ok((!is_hidden_category(&book.category, hidden)).then_some(book))
}

/// 표지 표시용 책 정보.
/// 만화가 작품 디렉터리 안에 있으면 표지는 작품 대표 권(`cover`), 제목은 작품명(`display_title`)으로 싣는다. 링크 대상은 이 권 그대로다.
async fn cover_view(manager: &dyn BookManagerApi, book: &Book, hidden: &[String], comics: bool) -> Value {
    let mut view = json!(book_view(book, manager));
    if comics {
        match manager.get_work_cover(&book.category, hidden).await {
            Ok(Some((cover, work_name))) => {
                view["cover"] = json!(book_view(&cover, manager));
                view["display_title"] = json!(work_name);
            }
            Ok(None) => {}
            // 작품 표지를 못 찾아도 이 권의 표지로 보여 준다.
            Err(e) => log::warn!("최근 조회 만화의 작품 표지를 찾지 못했다: book_id={}, {e}", book.book_id),
        }
    }
    view
}
