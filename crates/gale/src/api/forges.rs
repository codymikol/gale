//! The Forges gale knows (R-API-3, ADR 0013):
//!
//! ```text
//! GET /api/forges          {"forges": [{"name", "kind", "base_url"}…]}
//! GET /api/forges/{forge}  one of them
//! ```
//!
//! `github` is built in, has no `base_url`, and is so far the only one.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::get;
use serde::Serialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::secrets::GITHUB_FORGE;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/forges", get(list))
        .route("/forges/{forge}", get(view))
}

#[derive(Serialize)]
struct Forge {
    name: String,
    kind: String,
    base_url: Option<String>,
}

#[derive(Serialize)]
struct List {
    forges: Vec<Forge>,
}

async fn all(state: &AppState) -> Result<Vec<Forge>, ApiError> {
    state
        .store
        .call(|conn| {
            conn.prepare("SELECT name, kind, base_url FROM forges ORDER BY name")?
                .query_map([], |r| {
                    Ok(Forge {
                        name: r.get(0)?,
                        kind: r.get(1)?,
                        base_url: r.get(2)?,
                    })
                })?
                .collect()
        })
        .await
        .map_err(ApiError::internal)
}

async fn list(State(state): State<AppState>) -> Result<Json<List>, ApiError> {
    Ok(Json(List {
        forges: all(&state).await?,
    }))
}

async fn view(
    State(state): State<AppState>,
    Path(forge): Path<String>,
) -> Result<Json<Forge>, ApiError> {
    let found = all(&state).await?.into_iter().find(|f| f.name == forge);
    found.map(Json).ok_or_else(no_such_forge)
}

/// `404` unless `forge` names a Forge gale knows.
pub(super) fn known(forge: &str) -> Result<(), ApiError> {
    if forge == GITHUB_FORGE {
        return Ok(());
    }
    Err(no_such_forge())
}

fn no_such_forge() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "No such Forge.")
}
