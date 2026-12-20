//! Booting gale: the data dir, token, store and HTTP app, wired together.

use axum::Router;

use crate::auth::{Guard, LOGIN_PATH, Token};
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
    /// Gale-wide and per-Consumer Secrets (R-SEC-1).
    pub secrets: Secrets,
}

impl AppState {
    /// Recomputes the `status` snapshot and publishes it if it changed.
    pub async fn refresh_status(&self) -> anyhow::Result<()> {
        let status = Status::current(&self.store).await?;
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
    /// Prepares the data dir, loads or mints the token, and opens (migrating
    /// if needed) the database.
    pub async fn boot(config: &Config) -> anyhow::Result<App> {
        let data_dir = DataDir::prepare(&config.data_dir()?)?;
        let token = Token::load_or_create(&data_dir)?;
        let store = Store::open(&data_dir.db_path()).await?;
        let events = Events::new();
        let secrets = Secrets::new(store.clone(), events.clone(), data_dir.secrets_dir());
        let state = AppState {
            store,
            events,
            secrets,
        };
        state.refresh_status().await?;
        state.secrets.publish_all().await?;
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
