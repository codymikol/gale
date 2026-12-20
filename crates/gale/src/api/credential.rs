//! The gale credential (R-SEC-5, G-3):
//!
//! ```text
//! GET  /api/credential           the kind, the Command or when the Value was set, health
//! PUT  /api/credential           {"kind": "token", "command": "..."} | {"kind": "token", "value": "..."}
//! POST /api/credential/test      drop the token, resolve it, ask GitHub, say how it went
//! POST /api/credential/refresh   the same (an App also re-lists installations)
//! ```
//!
//! Every response is a [`View`]: never a token.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post};
use axum::{Extension, Router};
use serde::Deserialize;

use crate::actor::Actor;
use crate::app::AppState;
use crate::credential::{CredentialError, NewCredential, View};
use crate::error::ApiError;
use crate::secrets::{NewSecret, Secret};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/credential", get(view).put(set))
        .route("/credential/test", post(test))
        .route("/credential/refresh", post(refresh))
}

impl From<CredentialError> for ApiError {
    fn from(e: CredentialError) -> ApiError {
        ApiError::internal(e)
    }
}

async fn view(State(state): State<AppState>) -> Result<Json<View>, ApiError> {
    Ok(Json(
        state.credential.view().await.map_err(ApiError::internal)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    kind: String,
    command: Option<String>,
    value: Option<String>,
}

/// Parses a `PUT` body. Its errors never quote the body: it may hold a token.
fn parse_body(body: &[u8]) -> Result<NewCredential, ApiError> {
    let bad = |message: &str| ApiError::new(StatusCode::BAD_REQUEST, "bad_body", message);
    let usage = "Send {\"kind\": \"token\", \"command\": \"...\"} or {\"kind\": \"token\", \"value\": \"...\"}.";
    let body: Body = serde_json::from_slice(body).map_err(|_| bad(usage))?;
    if body.kind != "token" {
        return Err(bad("gale takes a Token for now: kind must be \"token\"."));
    }
    match (body.command, body.value) {
        (Some(c), None) if !c.trim().is_empty() => Ok(NewCredential::Token(NewSecret::Command(c))),
        (None, Some(v)) if !v.trim().is_empty() => Ok(NewCredential::Token(NewSecret::Value(
            Secret::new(v.trim().to_owned()),
        ))),
        (Some(_), None) => Err(bad("The Command is empty.")),
        (None, Some(_)) => Err(bad("The Value is empty.")),
        _ => Err(bad(usage)),
    }
}

async fn set(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    body: Bytes,
) -> Result<Json<View>, ApiError> {
    let new = parse_body(&body)?;
    let view = state.credential.set(new, actor).await?;
    state.refresh_status().await.map_err(ApiError::internal)?;
    Ok(Json(view))
}

async fn test(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<View>, ApiError> {
    let view = state.credential.test(actor).await?;
    state.refresh_status().await.map_err(ApiError::internal)?;
    Ok(Json(view))
}

async fn refresh(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<View>, ApiError> {
    let view = state.credential.refresh(actor).await?;
    state.refresh_status().await.map_err(ApiError::internal)?;
    Ok(Json(view))
}
