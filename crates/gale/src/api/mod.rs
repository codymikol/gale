//! The REST API under `/api` (R-API-3). Every handler sits behind the auth
//! middleware and can take the [`crate::actor::Actor`] as an extension.

use std::collections::HashMap;

use axum::Extension;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::Serialize;

use crate::actions::{self, Action, Scope};
use crate::actor::Actor;
use crate::app::AppState;
use crate::error::ApiError;
use crate::events::Kind;
use crate::settings::{self, Settings};
use crate::status::Status;

mod consumers;
mod credential;
mod forges;
mod runs;
mod secrets;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/events", get(events))
        .route("/activity", get(activity))
        .route("/notices", get(notices))
        .route("/settings", get(get_settings).put(put_settings))
        .route("/pause", axum::routing::post(pause))
        .route("/resume", axum::routing::post(resume))
        .merge(consumers::router())
        .merge(secrets::router())
        .merge(credential::router())
        .merge(forges::router())
        .merge(runs::router())
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
}

async fn status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    Status::current(&state)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

/// `GET /api/settings` (G-3).
async fn get_settings(State(state): State<AppState>) -> Result<Json<Settings>, ApiError> {
    settings::load(&state.store)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

/// `PUT /api/settings` (G-3): replaces every setting. Each changed field is
/// an Action, and `status` follows on the stream.
async fn put_settings(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    body: Result<Json<Settings>, JsonRejection>,
) -> Result<Json<Settings>, ApiError> {
    let bad = |message: String| ApiError::new(StatusCode::BAD_REQUEST, "bad_settings", message);
    let Json(new) = body.map_err(|e| bad(e.body_text()))?;
    if let Some(why) = new.invalid() {
        return Err(bad(why.into()));
    }
    let (saved, changed) = settings::save(&state.store, actor, new)
        .await
        .map_err(ApiError::internal)?;
    if changed {
        state.refresh_status().await.map_err(ApiError::internal)?;
        state.admission.kick();
        // A Consumer's Footprint includes the per-Run overhead.
        for consumer in state.consumers.list().await? {
            state
                .events
                .publish(Kind::Consumer, &consumer.name, &consumer);
        }
    }
    Ok(Json(saved))
}

/// `POST /api/pause` (G-2): nothing new launches until Resume.
async fn pause(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Response, ApiError> {
    set_paused(state, actor, true).await
}

/// `POST /api/resume` (G-2).
async fn resume(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Response, ApiError> {
    set_paused(state, actor, false).await
}

/// Pauses or Resumes all of gale: an Action, then `status` and a pass.
/// Answers `202` with the `status` snapshot.
async fn set_paused(state: AppState, actor: Actor, paused: bool) -> Result<Response, ApiError> {
    let changed = settings::set_paused(&state.store, paused, actor)
        .await
        .map_err(ApiError::internal)?;
    if changed {
        state.refresh_status().await.map_err(ApiError::internal)?;
        state.admission.kick();
    }
    let status = Status::current(&state).await.map_err(ApiError::internal)?;
    Ok((StatusCode::ACCEPTED, Json(status)).into_response())
}

#[derive(Debug, Serialize)]
struct Activity {
    actions: Vec<Action>,
}

/// `GET /api/activity?issue=<consumer>/<n> | ?consumer=<name>[&limit=]`:
/// the Action timeline, newest first.
async fn activity(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Activity>, ApiError> {
    let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, "bad_query", message);
    let scope = match (query.get("issue"), query.get("consumer")) {
        (Some(issue), None) => {
            let (consumer, n) = issue
                .rsplit_once('/')
                .and_then(|(c, n)| Some((c, n.parse().ok()?)))
                .filter(|(c, _)| !c.is_empty())
                .ok_or_else(|| bad("issue must be <consumer>/<number>."))?;
            Scope::Issue {
                consumer: consumer.to_owned(),
                issue: n,
            }
        }
        (None, Some(consumer)) => Scope::Consumer(consumer.clone()),
        _ => return Err(bad("Give exactly one of issue or consumer.")),
    };
    let limit = match query.get("limit") {
        None => actions::DEFAULT_LIMIT,
        Some(l) => l
            .parse()
            .map_err(|_| bad("limit must be a positive number."))?,
    };
    let actions = actions::list(&state.store, scope, limit)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(Activity { actions }))
}

/// The state stream (R-API-1). A client resuming sends `Last-Event-ID`.
async fn events(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let last_seen = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    state.events.sse(last_seen).into_response()
}

#[derive(serde::Deserialize)]
struct NoticesQuery {
    limit: Option<u32>,
}

/// `GET /api/notices[?limit=]` (R-NOT-1): the most recent Notices, newest
/// first; 50 unless asked, at most 500.
async fn notices(
    State(state): State<AppState>,
    query: Result<Query<NoticesQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<crate::notices::Snapshot>, ApiError> {
    let Query(q) =
        query.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "bad_query", e.body_text()))?;
    let limit = q
        .limit
        .unwrap_or(crate::notices::RECENT)
        .clamp(1, crate::notices::MAX_PAGE);
    let notices = state
        .notices
        .recent(limit)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(crate::notices::Snapshot { notices }))
}
