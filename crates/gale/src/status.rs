//! gale's `status` snapshot (R-API-1), served by `GET /api/status` and
//! carried on the state stream.

use serde::Serialize;

use crate::store::{Store, StoreError};

/// The status document. Later tickets grow it into the whole `status`
/// snapshot of R-API-1 (Capacity per Host, credential and poll health, Host
/// conditions), and call [`crate::app::AppState::refresh_status`] whenever
/// something it holds changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    /// gale's own version.
    pub version: &'static str,
    /// The database's schema version.
    pub schema: u32,
}

impl Status {
    /// The status as it stands now.
    pub async fn current(store: &Store) -> Result<Status, StoreError> {
        Ok(Status {
            version: env!("CARGO_PKG_VERSION"),
            schema: store.schema_version().await?,
        })
    }
}
