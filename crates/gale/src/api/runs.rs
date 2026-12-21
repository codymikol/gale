//! Runs (R-API-3):
//!
//! ```text
//! GET /api/runs?consumer=&issue=&state=&kind=&before=&limit=   {"runs": [run…], "next": cursor|null}, newest first
//! GET /api/runs/{id}                                    run
//! GET /api/runs/{id}/log?from=<cursor>                  SSE (R-API-2, see crate::run_log)
//! ```
//!
//! `state` matches a state (`running`, `settled`…) or a settled outcome
//! (`complete`, `failed`…). `before` is the cursor: the `next` of the
//! previous page.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::Serialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::run_log::Cursor;
use crate::runs::{Filter, Run, RunsError};

/// A page's default size.
const DEFAULT_LIMIT: u32 = 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/runs", get(list))
        .route("/runs/{id}", get(one))
        .route("/runs/{id}/log", get(log))
}

impl From<RunsError> for ApiError {
    fn from(e: RunsError) -> ApiError {
        match e {
            RunsError::NotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "No such Run.")
            }
            other => ApiError::internal(other),
        }
    }
}

#[derive(Serialize)]
struct Page {
    runs: Vec<Run>,
    /// Pass as `before` for the next page; `null` on the last one.
    next: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Page>, ApiError> {
    let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, "bad_query", message);
    let limit = match query.get("limit") {
        None => DEFAULT_LIMIT,
        Some(l) => l
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| bad("limit must be a positive number."))?,
    };
    let pick = |k: &str| query.get(k).filter(|v| !v.is_empty()).cloned();
    let issue = match pick("issue") {
        None => None,
        Some(n) => Some(
            n.parse::<u64>()
                .map_err(|_| bad("issue must be an issue number."))?,
        ),
    };
    let runs = state
        .runs
        .list(Filter {
            consumer: pick("consumer"),
            issue,
            state: pick("state"),
            kind: pick("kind"),
            before: pick("before"),
            limit,
        })
        .await?;
    let next = (runs.len() as u32 == limit.min(crate::runs::MAX_PAGE))
        .then(|| runs.last().map(|r| r.id.clone()))
        .flatten();
    Ok(Json(Page { runs, next }))
}

async fn one(State(state): State<AppState>, Path(id): Path<String>) -> Result<Json<Run>, ApiError> {
    Ok(Json(state.runs.get(&id).await?))
}

/// The Run's log as SSE. A browser resuming sends the last cursor as
/// `Last-Event-ID`, which wins over `from`.
async fn log(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let run = state.runs.get(&id).await?;
    let given = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| query.get("from").cloned());
    let from = match given {
        None => None,
        Some(text) => Some(Cursor::parse(&text).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_cursor",
                "That is not a log cursor.",
            )
        })?),
    };
    Ok(state.logs.stream(&run.id, from).await.into_response())
}
