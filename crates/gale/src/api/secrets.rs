//! Gale-wide Secrets (R-SEC-1, R-SEC-4):
//!
//! ```text
//! GET    /api/secrets                   the gale-wide snapshot
//! PUT    /api/secrets/{secret}          {"command": "..."} | {"value": "..."}
//! DELETE /api/secrets/{secret}
//! POST   /api/secrets/{secret}/test     drop the cache, resolve, say how it went
//! POST   /api/secrets/{secret}/refresh  the same, for a rotated value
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

async fn list(State(state): State<AppState>) -> Result<Json<Snapshot>, ApiError> {
    Ok(Json(state.secrets.snapshot(&Scope::Gale).await?))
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

async fn set(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
    body: Bytes,
) -> Result<Json<Entry>, ApiError> {
    let name = name(&secret)?;
    let new = parse_body(&body)?;
    Ok(Json(
        state.secrets.set(&Scope::Gale, &name, new, actor).await?,
    ))
}

async fn delete(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<StatusCode, ApiError> {
    let name = name(&secret)?;
    state.secrets.delete(&Scope::Gale, &name, actor).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<Json<Entry>, ApiError> {
    let name = name(&secret)?;
    Ok(Json(state.secrets.test(&Scope::Gale, &name, actor).await?))
}

async fn refresh(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(secret): Path<String>,
) -> Result<Json<Entry>, ApiError> {
    let name = name(&secret)?;
    Ok(Json(
        state.secrets.refresh(&Scope::Gale, &name, actor).await?,
    ))
}
