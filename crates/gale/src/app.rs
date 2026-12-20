//! Booting gale: the data dir, token, store and HTTP app, wired together.

use std::sync::Arc;

use axum::Router;

use crate::auth::{Guard, LOGIN_PATH, Token};
use crate::capacity::{self, LocalProbe, MemoryProbe, Meter};
use crate::config::Config;
use crate::data_dir::DataDir;
use crate::events::{Events, Kind};
use crate::secrets::Secrets;
use crate::status::Status;
use crate::store::Store;
use crate::{api, web};

/// Shared state for handlers. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    /// The state stream's hub (R-API-1).
    pub events: Events,
    /// The `local` Host's measured memory (R-ADM-2).
    pub meter: Meter,
    /// Gale-wide and per-Consumer Secrets (R-SEC-1).
    pub secrets: Secrets,
}

impl AppState {
    /// Recomputes the `status` snapshot and publishes it if it changed.
    pub async fn refresh_status(&self) -> anyhow::Result<()> {
        let status = Status::current(self).await?;
        self.events.publish(Kind::Status, "", &status);
        Ok(())
    }
}

/// A booted gale, ready to serve.
pub struct App {
    data_dir: DataDir,
    port: u16,
    guard: Guard,
    state: AppState,
}

impl App {
    /// Prepares the data dir, loads or mints the token, opens (migrating if
    /// needed) the database, and measures the Host's Capacity.
    pub async fn boot(config: &Config) -> anyhow::Result<App> {
        App::boot_with(config, Arc::new(LocalProbe::default())).await
    }

    /// [`App::boot`], measuring Capacity with `probe`. gale measures again
    /// every [`capacity::REMEASURE_EVERY`] while the App lives.
    pub async fn boot_with(config: &Config, probe: Arc<dyn MemoryProbe>) -> anyhow::Result<App> {
        let data_dir = DataDir::prepare(&config.data_dir()?)?;
        let token = Token::load_or_create(&data_dir)?;
        let store = Store::open(&data_dir.db_path()).await?;
        let events = Events::new();
        let secrets = Secrets::new(store.clone(), events.clone(), data_dir.secrets_dir());
        let state = AppState {
            store,
            events,
            secrets,
            meter: Meter::start(probe).await,
        };
        state.refresh_status().await?;
        state.secrets.publish_all().await?;
        tokio::spawn(remeasure(state.clone()));
        Ok(App {
            guard: Guard::for_loopback(token, config.port),
            port: config.port,
            data_dir,
            state,
        })
    }

    /// The whole HTTP app: API, web app and login, behind the auth checks.
    pub fn router(&self) -> Router {
        let app = Router::new()
            .nest("/api", api::router())
            .merge(web::router())
            .with_state(self.state.clone());
        self.guard.protect(app)
    }

    /// The URL that logs the Operator in, printed on every start.
    pub fn login_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}{LOGIN_PATH}?token={}",
            self.port,
            self.guard.token().secret()
        )
    }

    pub fn token(&self) -> &Token {
        self.guard.token()
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn data_dir(&self) -> &DataDir {
        &self.data_dir
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Measures the Host again every [`capacity::REMEASURE_EVERY`] and publishes
/// `status` when Capacity changed.
async fn remeasure(state: AppState) {
    loop {
        tokio::time::sleep(capacity::REMEASURE_EVERY).await;
        if state.meter.remeasure().await
            && let Err(err) = state.refresh_status().await
        {
            tracing::error!(%err, "could not publish status");
        }
    }
}
