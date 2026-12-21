//! Gale-wide and per-Consumer Secrets (R-SEC-1, R-SEC-4):
//!
//! ```text
//! GET    /api/secrets                   the gale-wide snapshot
//! PUT    /api/secrets/{secret}          {"command": "..."} | {"value": "..."}
//! DELETE /api/secrets/{secret}
//! POST   /api/secrets/{secret}/test     drop the cache, resolve, say how it went
//! POST   /api/secrets/{secret}/refresh  the same, for a rotated value
//!
//! GET|PUT|DELETE|POST /api/consumers/{name}/secrets[/{secret}[/test|/refresh]]
//!                                       the same, for a Consumer's own entries
//! ```
//!
//! Every response is an [`Entry`] or a [`Snapshot`]: never a value, never a
//! command's output.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post, put};
use axum::{Extension, Router};
use serde::Deserialize;

use crate::actor::Actor;
use crate::app::AppState;
use crate::error::ApiError;
use crate::secrets::{Entry, Name, NewSecret, Scope, Secret, SecretsError, Snapshot};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/secrets", get(list))
        .route("/secrets/{secret}", put(set).delete(delete))
        .route("/secrets/{secret}/test", post(test))
        .route("/secrets/{secret}/refresh", post(refresh))
        .route("/consumers/{name}/secrets", get(consumer_list))
        .route(
            "/consumers/{name}/secrets/{secret}",
            put(consumer_set).delete(consumer_delete),
        )
        .route(
            "/consumers/{name}/secrets/{secret}/test",
            post(consumer_test),
        )
        .route(
            "/consumers/{name}/secrets/{secret}/refresh",
            post(consumer_refresh),
        )
}

impl From<SecretsError> for ApiError {
    fn from(e: SecretsError) -> ApiError {
        match e {
            SecretsError::NotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "No such Secret.")
            }
            other => ApiError::internal(other),
        }
    }
}

fn name(raw: &str) -> Result<Name, ApiError> {
    Name::parse(raw).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "A Secret name is an environment variable name: A-Z, 0-9 and _, not starting with a digit.",
        )
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    command: Option<String>,
    value: Option<String>,
}

/// Parses a `PUT` body. Its errors never quote the body: it may hold a Value.
pub(crate) fn parse_body(body: &[u8]) -> Result<NewSecret, ApiError> {
    let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, "bad_body", message);
    let usage = "Send {\"command\": \"...\"} or {\"value\": \"...\"}.";
    let body: Body = serde_json::from_slice(body).map_err(|_| bad(usage))?;
    match (body.command, body.value) {
        (Some(c), None) if !c.trim().is_empty() => Ok(NewSecret::Command(c)),
        (None, Some(v)) if !v.is_empty() => Ok(NewSecret::Value(Secret::new(v))),
        (Some(_), None) => Err(bad("The Command is empty.")),
        (None, Some(_)) => Err(bad("The Value is empty.")),
        _ => Err(bad(usage)),
    }
}

/// The scope a request names: gale-wide, or an existing Consumer's own.
async fn scope(state: &AppState, consumer: Option<String>) -> Result<Scope, ApiError> {
    match consumer {
        None => Ok(Scope::Gale),
        Some(name) => {
            state.consumers.get(&name).await?;
            Ok(Scope::Consumer(name))
        }
    }
}

async fn list_in(state: AppState, consumer: Option<String>) -> Result<Json<Snapshot>, ApiError> {
    let scope = scope(&state, consumer).await?;
    Ok(Json(state.secrets.snapshot(&scope).await?))
}

async fn set_in(
    state: AppState,
    actor: Actor,
    consumer: Option<String>,
    secret: String,
    body: Bytes,
) -> Result<Json<Entry>, ApiError> {
    let scope = scope(&state, consumer).await?;
    let name = name(&secret)?;
    let new = parse_body(&body)?;
    let entry = state.secrets.set(&scope, &name, new, actor).await?;
    // A fixed Secret may clear Secrets unavailable (R-SEC-3).
    state.admission.kick();
    Ok(Json(entry))
}

async fn delete_in(
    state: AppState,
    actor: Actor,
    consumer: Option<String>,
    secret: String,
) -> Result<StatusCode, ApiError> {
    let scope = scope(&state, consumer).await?;
    let name = name(&secret)?;
    state.secrets.delete(&scope, &name, actor).await?;
    state.admission.kick();
    Ok(StatusCode::NO_CONTENT)
}

async fn check_in(
    state: AppState,
    actor: Actor,
    consumer: Option<String>,
    secret: String,
    refresh: bool,
) -> Result<Json<Entry>, ApiError> {
    let scope = scope(&state, consumer).await?;
    let name = name(&secret)?;
    let entry = if refresh {
        state.secrets.refresh(&scope, &name, actor).await?
    } else {
        state.secrets.test(&scope, &name, actor).await?
    };
    state.admission.kick();
    Ok(Json(entry))
}

async fn list(State(state): State<AppState>) -> Result<Json<Snapshot>, ApiError> {
    list_in(state, None).await
}

async fn set(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
    body: Bytes,
) -> Result<Json<Entry>, ApiError> {
    set_in(state, actor, None, secret, body).await
}

async fn delete(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<StatusCode, ApiError> {
    delete_in(state, actor, None, secret).await
}

async fn test(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<Json<Entry>, ApiError> {
    check_in(state, actor, None, secret, false).await
}

async fn refresh(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<Json<Entry>, ApiError> {
    check_in(state, actor, None, secret, true).await
}

async fn consumer_list(
    State(state): State<AppState>,
    Path(consumer): Path<String>,
) -> Result<Json<Snapshot>, ApiError> {
    list_in(state, Some(consumer)).await
}

async fn consumer_set(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((consumer, secret)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Entry>, ApiError> {
    set_in(state, actor, Some(consumer), secret, body).await
}

async fn consumer_delete(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((consumer, secret)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    delete_in(state, actor, Some(consumer), secret).await
}

async fn consumer_test(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((consumer, secret)): Path<(String, String)>,
) -> Result<Json<Entry>, ApiError> {
    check_in(state, actor, Some(consumer), secret, false).await
}

async fn consumer_refresh(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((consumer, secret)): Path<(String, String)>,
) -> Result<Json<Entry>, ApiError> {
    check_in(state, actor, Some(consumer), secret, true).await
}
