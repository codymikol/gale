//! The REST API under `/api` (R-API-3). Every handler sits behind the auth
//! middleware and can take the [`crate::actor::Actor`] as an extension.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::Serialize;

use crate::actions::{self, Action, Scope};
use crate::app::AppState;
use crate::error::ApiError;
use crate::status::Status;

mod secrets;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/events", get(events))
        .route("/activity", get(activity))
        .merge(secrets::router())
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
}

async fn status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    Status::current(&state.store)
        .await
        .map(Json)
        .map_err(ApiError::internal)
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
