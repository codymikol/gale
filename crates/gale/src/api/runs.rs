//! Runs (R-API-3):
//!
//! ```text
//! GET /api/runs?consumer=&state=&kind=&before=&limit=   {"runs": [run…], "next": cursor|null}, newest first
//! GET /api/runs/{id}                                    run
//! ```
//!
//! `state` matches a state (`running`, `settled`…) or a settled outcome
//! (`complete`, `failed`…). `before` is the cursor: the `next` of the
//! previous page.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::get;
use serde::Serialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::runs::{Filter, Run, RunsError};

/// A page's default size.
const DEFAULT_LIMIT: u32 = 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/runs", get(list))
        .route("/runs/{id}", get(one))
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
    let runs = state
        .runs
        .list(Filter {
            consumer: pick("consumer"),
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
