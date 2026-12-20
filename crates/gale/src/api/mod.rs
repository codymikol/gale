//! The REST API under `/api` (R-API-3). Every handler sits behind the auth
//! middleware and can take the [`crate::actor::Actor`] as an extension.

use axum::Router;
use axum::extract::State;
use axum::response::Json;
use axum::routing::get;
use serde::Serialize;

use crate::app::AppState;
use crate::error::ApiError;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
}

/// The minimal status document. Later tickets grow it into the `status`
/// snapshot of R-API-1 (Capacity per Host, credential and poll health, Host
/// conditions).
#[derive(Debug, Serialize)]
pub struct Status {
    /// gale's own version.
    pub version: &'static str,
    /// The database's schema version.
    pub schema: u32,
}

async fn status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    let schema = state
        .store
        .schema_version()
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(Status {
        version: env!("CARGO_PKG_VERSION"),
        schema,
    }))
}
