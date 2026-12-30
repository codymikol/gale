//! A Forge's gale credential (R-SEC-5, G-3, ADR 0013):
//!
//! ```text
//! GET  /api/forges/{forge}/credential          the kind, the Command or when the Value was set, health
//! PUT  /api/forges/{forge}/credential          {"kind": "token", "command": "..."} | {"kind": "token", "value": "..."}
//!                                              | {"kind": "app", "app_id": 123, "command"|"value": "<private key>"}
//!                                                (an App with neither keeps the key it has)
//! POST /api/forges/{forge}/credential/test     drop the token (or key), resolve it, ask GitHub, say how it went
//! POST /api/forges/{forge}/credential/refresh  the same; an App re-lists installations and mints their tokens
//! ```
//!
//! The only Forge so far is `github`.
//!
//! Every response is a [`View`]: never a token or the key.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post};
use axum::{Extension, Router};
use serde::Deserialize;

use super::forges;

use crate::actor::Actor;
use crate::app::AppState;
use crate::credential::{CredentialError, NewCredential, View};
use crate::error::ApiError;
use crate::secrets::{NewSecret, Secret};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/forges/{forge}/credential", get(view).put(set))
        .route("/forges/{forge}/credential/test", post(test))
        .route("/forges/{forge}/credential/refresh", post(refresh))
}

impl From<CredentialError> for ApiError {
    fn from(e: CredentialError) -> ApiError {
        match e {
            CredentialError::Invalid(why) => {
                ApiError::new(StatusCode::BAD_REQUEST, "bad_body", why)
            }
            e => ApiError::internal(e),
        }
    }
}

async fn view(
    State(state): State<AppState>,
    Path(forge): Path<String>,
) -> Result<Json<View>, ApiError> {
    forges::known(&forge)?;
    Ok(Json(
        state.credential.view().await.map_err(ApiError::internal)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    kind: String,
    app_id: Option<u64>,
    command: Option<String>,
    value: Option<String>,
}

/// Parses a `PUT` body. Its errors never quote the body: it may hold a token
/// or a key.
fn parse_body(body: &[u8]) -> Result<NewCredential, ApiError> {
    let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, "bad_body", message);
    let usage = "Send {\"kind\": \"token\", \"command\": \"...\"} or {\"kind\": \"token\", \"value\": \"...\"}, \
                 or {\"kind\": \"app\", \"app_id\": 123, \"command\" or \"value\": \"...\"}.";
    let body: Body = serde_json::from_slice(body).map_err(|_| bad(usage))?;
    let source = match (body.command, body.value) {
        (Some(c), None) if !c.trim().is_empty() => Some(NewSecret::Command(c)),
        (None, Some(v)) if !v.trim().is_empty() => {
            Some(NewSecret::Value(Secret::new(v.trim().to_owned())))
        }
        (Some(_), None) => return Err(bad("The Command is empty.")),
        (None, Some(_)) => return Err(bad("The Value is empty.")),
        (None, None) => None,
        (Some(_), Some(_)) => return Err(bad(usage)),
    };
    match (body.kind.as_str(), body.app_id, source) {
        ("token", None, Some(source)) => Ok(NewCredential::Token(source)),
        ("app", Some(app_id), key) if app_id > 0 => Ok(NewCredential::App { app_id, key }),
        ("app", _, _) => Err(bad("An App needs its App ID, a positive number.")),
        _ => Err(bad(usage)),
    }
}

async fn set(
    State(state): State<AppState>,
    Path(forge): Path<String>,
    Extension(actor): Extension<Actor>,
    body: Bytes,
) -> Result<Json<View>, ApiError> {
    forges::known(&forge)?;
    let new = parse_body(&body)?;
    let view = state.credential.set(new, actor).await?;
    poll_again(&state);
    Ok(Json(view))
}

async fn test(
    State(state): State<AppState>,
    Path(forge): Path<String>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<View>, ApiError> {
    forges::known(&forge)?;
    let view = state.credential.test(actor).await?;
    poll_again(&state);
    Ok(Json(view))
}

async fn refresh(
    State(state): State<AppState>,
    Path(forge): Path<String>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<View>, ApiError> {
    forges::known(&forge)?;
    let view = state.credential.refresh(actor).await?;
    poll_again(&state);
    Ok(Json(view))
}

/// Polls without waiting for the next timed one: a stopped poll holds
/// launches until it runs.
fn poll_again(state: &AppState) {
    state.poller.recheck_unreachable();
    let poller = state.poller.clone();
    tokio::spawn(async move { poller.poll_now().await });
}
