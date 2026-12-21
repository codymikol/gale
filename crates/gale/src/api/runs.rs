//! Runs (R-API-3):
//!
//! ```text
//! GET /api/runs?consumer=&issue=&state=&kind=&before=&limit=   {"runs": [run…], "next": cursor|null}, newest first
//! GET /api/runs/{id}                                    run
//! GET /api/runs/{id}/log?from=<cursor>                  SSE (R-API-2, see crate::run_log)
//! POST /api/runs/{id}/stop|cancel|force-kill|retry       202 run (R-RUN-6)
//! POST /api/runs/{id}/recover                           202 the new recover run
//! ```
//!
//! A control answers `202` with the Run's snapshot once it acted; the
//! outcome follows on the stream. `409 not_running` (ended, or no process
//! yet), `409 already_signalled`, `409 not_cancelling` and `409 too_soon`
//! (Force kill), `409 pid_mismatch` (R-SUP-4: nothing was sent),
//! `409 not_retryable`, `409 not_recoverable`, `409 issue_live`.
//!
//! `state` matches a state (`running`, `settled`…) or a settled outcome
//! (`complete`, `failed`…). `before` is the cursor: the `next` of the
//! previous page.

use std::collections::HashMap;

use axum::Extension;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use serde::Serialize;

use crate::actor::Actor;
use crate::app::AppState;
use crate::error::ApiError;
use crate::run_log::Cursor;
use crate::runs::{ControlError, Filter, Run, RunsError};

/// A page's default size.
const DEFAULT_LIMIT: u32 = 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/runs", get(list))
        .route("/runs/{id}", get(one))
        .route("/runs/{id}/log", get(log))
        .route("/runs/{id}/stop", post(stop))
        .route("/runs/{id}/cancel", post(cancel))
        .route("/runs/{id}/force-kill", post(force_kill))
        .route("/runs/{id}/retry", post(retry))
        .route("/runs/{id}/recover", post(recover))
}

impl From<ControlError> for ApiError {
    fn from(e: ControlError) -> ApiError {
        let conflict = |code: &'static str, message: String| {
            ApiError::new(StatusCode::CONFLICT, code, message)
        };
        match e {
            ControlError::NotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "No such Run.")
            }
            ControlError::NotRunning(m) => conflict("not_running", m),
            ControlError::AlreadySignalled(m) => conflict("already_signalled", m),
            ControlError::NotCancelling(m) => conflict("not_cancelling", m),
            ControlError::TooSoon(m) => conflict("too_soon", m),
            ControlError::PidMismatch(m) => conflict("pid_mismatch", m),
            ControlError::NotRetryable(m) => conflict("not_retryable", m),
            ControlError::NotRecoverable(m) => conflict("not_recoverable", m),
            ControlError::IssueLive(m) => conflict("issue_live", m),
            ControlError::Failed(m) => ApiError::new(StatusCode::BAD_GATEWAY, "control_failed", m),
            ControlError::Store(err) => ApiError::internal(err),
        }
    }
}

fn accepted(run: Run) -> Response {
    (StatusCode::ACCEPTED, Json(run)).into_response()
}

async fn stop(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    Ok(accepted(state.runs.stop_run(&id, actor).await?))
}

async fn cancel(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    Ok(accepted(state.runs.cancel_run(&id, actor).await?))
}

async fn force_kill(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    Ok(accepted(state.runs.force_kill_run(&id, actor).await?))
}

async fn retry(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    Ok(accepted(crate::controls::retry(&state, &id, actor).await?))
}

async fn recover(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = crate::controls::recover(&state, &id, actor).await?;
    state.admission.kick();
    Ok(accepted(run))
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
