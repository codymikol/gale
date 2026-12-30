//! Consumers (R-CON-1, R-CON-6, R-CON-7, R-API-3):
//!
//! ```text
//! GET    /api/consumers          {"consumers": [snapshot…]}
//! POST   /api/consumers          {"repo": "owner/name"} -> 202 snapshot; the clone follows on the stream
//! GET    /api/consumers/{name}   snapshot
//! PATCH  /api/consumers/{name}   {"cap": n | null}
//! DELETE /api/consumers/{name}   204; its Clone goes, its Actions stay
//! POST   /api/consumers/{name}/pause|resume    202 snapshot (R-CON-6)
//! POST   /api/consumers/{name}/retry-prepare   202 snapshot; 409 not_failed
//! POST   /api/consumers/{name}/run-next   {"issue": n} -> 202 the Queue; 409 not_eligible (R-RUN-6)
//! GET    /api/consumers/{name}/queue   the Queue as last polled (R-RUN-1)
//! ```

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::{Extension, Router};
use serde::Serialize;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::app::AppState;
use crate::consumers::{ConsumersError, Repo, Snapshot};
use crate::error::ApiError;
use crate::poll::{ItemStatus, Queue, QueueKind};
use crate::secrets::GITHUB_FORGE;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/consumers", get(list).post(add))
        .route("/consumers/{name}", get(one).patch(patch).delete(remove))
        .route("/consumers/{name}/queue", get(queue))
        .route(
            "/consumers/{name}/retry-prepare",
            axum::routing::post(retry_prepare),
        )
        .route("/consumers/{name}/pause", axum::routing::post(pause))
        .route("/consumers/{name}/resume", axum::routing::post(resume))
        .route("/consumers/{name}/run-next", axum::routing::post(run_next))
}

/// Run next (R-RUN-6, R-ADM-5): puts an eligible Queue item (one waiting
/// on the touch gate included) at the front of the order, past Pause and
/// the Consumer cap but never Capacity or the touch gate, with the
/// Capacity hold at once. The body is `{issue, kind}`; `kind` is optional
/// and, when given, must be the item's Kind. A pass follows.
async fn run_next(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let usage = "Send {\"issue\": n, \"kind\": \"dispatch\" | \"research\" | \"recover\"} naming \
                 an eligible issue of the Consumer's Queue; kind is optional.";
    let map = object(&body, usage)?;
    let issue = map
        .get("issue")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| bad_body(usage))?;
    let kind = match map.get("kind") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(QueueKind::parse)
                .ok_or_else(|| bad_body(usage))?,
        ),
    };
    if map.keys().any(|k| k != "issue" && k != "kind") {
        return Err(bad_body(usage));
    }
    state.consumers.get(&name).await?;
    let queue = state.poller.queue(&name).await;
    let eligible = queue.items.iter().any(|i| {
        i.number == issue
            && i.run.is_none()
            && kind.is_none_or(|k| k == i.kind)
            && (i.status == ItemStatus::TouchGated
                || matches!(
                    (i.kind, i.status),
                    (
                        QueueKind::Dispatch | QueueKind::Research,
                        ItemStatus::Eligible
                    ) | (QueueKind::Recover, ItemStatus::Recover)
                ))
    });
    if !eligible {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_eligible",
            format!("#{issue} is not an eligible item of {name}'s Queue."),
        ));
    }
    state.admission.run_next(&name, issue);
    actions::record(
        &state.store,
        NewAction {
            actor,
            consumer: Some(name.clone()),
            issue: Some(issue),
            run: None,
            what: "run_next".into(),
            detail: format!("Asked for #{issue} to run next."),
        },
    )
    .await
    .map_err(ApiError::internal)?;
    state.admission.kick();
    Ok((StatusCode::ACCEPTED, Json(state.poller.queue(&name).await)).into_response())
}

async fn pause(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    set_paused(state, actor, name, true).await
}

async fn resume(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    set_paused(state, actor, name, false).await
}

/// Pauses or Resumes a Consumer; a pass follows (R-ADM-6).
async fn set_paused(
    state: AppState,
    actor: Actor,
    name: String,
    paused: bool,
) -> Result<Response, ApiError> {
    let (snapshot, changed) = state.consumers.set_paused(&name, paused, actor).await?;
    if changed {
        state.admission.kick();
    }
    Ok((StatusCode::ACCEPTED, Json(snapshot)).into_response())
}

async fn queue(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<Queue>, ApiError> {
    state.consumers.get(&name).await?;
    Ok(Json(state.poller.queue(&name).await))
}

async fn retry_prepare(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let snapshot = state.consumers.retry_prepare(&name, actor).await?;
    Ok((StatusCode::ACCEPTED, Json(snapshot)).into_response())
}

impl From<ConsumersError> for ApiError {
    fn from(e: ConsumersError) -> ApiError {
        match e {
            ConsumersError::NotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "No such Consumer.")
            }
            ConsumersError::Exists(repo) => ApiError::new(
                StatusCode::CONFLICT,
                "consumer_exists",
                format!("{repo} is already a Consumer."),
            ),
            ConsumersError::NotFailed => ApiError::new(
                StatusCode::CONFLICT,
                "not_failed",
                "Its tip has not failed Prepare, so there is nothing to retry.",
            ),
            other => ApiError::internal(other),
        }
    }
}

fn bad_body(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_body", message)
}

#[derive(Serialize)]
struct List {
    consumers: Vec<Snapshot>,
}

async fn list(State(state): State<AppState>) -> Result<Json<List>, ApiError> {
    Ok(Json(List {
        consumers: state.consumers.list().await?,
    }))
}

async fn one(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<Snapshot>, ApiError> {
    Ok(Json(state.consumers.get(&name).await?))
}

fn object(
    body: &[u8],
    usage: &str,
) -> Result<serde_json::Map<String, serde_json::Value>, ApiError> {
    match serde_json::from_slice(body) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        _ => Err(bad_body(usage)),
    }
}

async fn add(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let usage = "Send {\"repo\": \"owner/name\"}.";
    let map = object(&body, usage)?;
    let repo = match (map.len(), map.get("repo")) {
        (1, Some(serde_json::Value::String(r))) => r,
        _ => return Err(bad_body(usage)),
    };
    let repo = Repo::parse(repo).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_repo",
            "A repo is GitHub's owner/name, such as acme/api.",
        )
    })?;
    // An App re-lists its installations first, so a fresh one serves the
    // clone (R-SEC-5).
    // Consumers are added on the GitHub Forge only.
    let mut pollers = state.poller.each().iter();
    if let Some(github) = pollers.find(|p| p.forge_name() == GITHUB_FORGE) {
        github.forge().relist().await;
    }
    let snapshot = state.consumers.add(repo, actor).await?;
    Ok((StatusCode::ACCEPTED, Json(snapshot)).into_response())
}

async fn patch(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<Json<Snapshot>, ApiError> {
    let usage = "Send {\"cap\": n} with n at least 1, or {\"cap\": null} for no limit.";
    let map = object(&body, usage)?;
    let cap = match (map.len(), map.get("cap")) {
        (1, Some(serde_json::Value::Null)) => None,
        (1, Some(v)) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n >= 1 => Some(n),
            _ => return Err(bad_body(usage)),
        },
        _ => return Err(bad_body(usage)),
    };
    let snapshot = state.consumers.set_cap(&name, cap, actor).await?;
    state.admission.kick();
    Ok(Json(snapshot))
}

async fn remove(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    // No Run may start while it goes (R-CON-7).
    let _launching = state.runs.hold_launches().await;
    let live = state.runs.live_for(&name);
    if !live.is_empty() {
        let named: Vec<String> = live
            .iter()
            .map(|r| format!("#{} (Run {}, {})", r.issue, r.id, r.status))
            .collect();
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "has_live_runs",
            format!(
                "{name} has live Runs: {}. Remove it once they have ended.",
                named.join(", ")
            ),
        ));
    }
    state.consumers.remove(&name, actor).await?;
    Ok(StatusCode::NO_CONTENT)
}
