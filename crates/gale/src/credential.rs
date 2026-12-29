//! The **gale credential** (R-SEC-5, R-SEC-7, ADR 0010): the one GitHub
//! credential gale itself holds. It is a **Token** (a PAT or
//! `gh auth token`, given as a Command or a Value) or an **App** (a GitHub
//! App ID plus its private key, the key given as a Command or a Value).
//!
//! Code that needs GitHub asks one seam, [`Credential::serve`] (or
//! [`Credential::token_for`]), for "the token for owner X". With a Token
//! every owner gets the same one. With an App each owner gets its own
//! installation's token, and an owner with no installation gets none (its
//! Consumers are Unreachable).
//!
//! A Token is resolved once and held in memory. It is dropped on edit, Test
//! or Refresh, and on a 401, which the caller reports with
//! [`Credential::rejected`]: gale then resolves it once more. If that brings
//! back the same token, or fails, gale stops using the credential until the
//! Operator edits, tests or refreshes it, and `status` says why.
//!
//! An App's key is resolved the same way. gale lists the App's
//! installations (on first use, on Refresh, on Add Consumer, and when a
//! Consumer turns Unreachable: [`Credential::relist`]) and mints a 1-hour
//! token per installation, re-minted every [`REMINT_AFTER`] by
//! [`Credential::maintain`]. A failed mint keeps the last good token and
//! is tried again after [`MINT_RETRY`]. Each minted token is also written to
//! `<data-dir>/tokens/<installation-id>` (`0600`, atomic rename, kept across
//! restarts) for App-backed Runs' `--gh-token-refresh-file` (R-SEC-6): the
//! only credential gale writes to disk.
//!
//! The kind, App ID and Command live in the `credential` column of the
//! `github` row of `forges`; a Value lives only in a `0600` file under
//! `<data-dir>/secrets/forges/github/credential/`. Nothing that leaves this
//! module holds a token or the key (G-3, NF-4).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::github::{self, Check, GitHub, Installation, QueryError};
use crate::secrets::{
    self, EntryKind, Failure, GITHUB_FORGE, NewSecret, Secret, read_value, remove_if_present,
    run_command, write_value,
};
use crate::store::{Store, StoreError};

/// What a fresh install starts with (R-SEC-7).
pub const FIRST_START_COMMAND: &str = "gh auth token";

/// How far ahead of a Token's expiry gale warns.
pub const EXPIRY_WARNING: Duration = Duration::from_secs(7 * 24 * 3600);

/// How old an installation token gets before gale mints a new one: GitHub's
/// last an hour.
pub const REMINT_AFTER: Duration = Duration::from_secs(45 * 60);

/// How long gale waits after a failed mint before it tries again.
pub const MINT_RETRY: Duration = Duration::from_secs(5 * 60);

/// How often gale looks for installation tokens due a re-mint.
pub const MAINTAIN_EVERY: Duration = Duration::from_secs(30);

/// The credential's kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    Token,
    App,
}

/// The credential as stored in `forges`: never a token or the key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Stored {
    Token {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_set_at: Option<String>,
    },
    App {
        app_id: u64,
        /// The Command that prints the private key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_set_at: Option<String>,
    },
}

impl Stored {
    fn command(&self) -> Option<&String> {
        match self {
            Stored::Token { command, .. } | Stored::App { command, .. } => command.as_ref(),
        }
    }

    fn value_set_at(&self) -> Option<&String> {
        match self {
            Stored::Token { value_set_at, .. } | Stored::App { value_set_at, .. } => {
                value_set_at.as_ref()
            }
        }
    }
}

/// What to set the credential to.
#[derive(Debug, Clone)]
pub enum NewCredential {
    /// A Token, from a Command or a Value.
    Token(NewSecret),
    /// An App: its ID and its private key, from a Command or a Value.
    /// `None` keeps the key an App credential already has.
    App { app_id: u64, key: Option<NewSecret> },
}

/// How the credential is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// There is no credential.
    Missing,
    /// Not checked since gale started or since it last changed.
    Untested,
    Ok,
    Failed,
}

/// How an installation's token stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenState {
    /// None minted yet.
    None,
    /// The last mint worked.
    Ok,
    /// The last mint failed; any earlier token is still used.
    Failed,
}

/// An App installation as the API shows it: never its token.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstallationView {
    pub id: u64,
    /// The account it is installed on.
    pub owner: String,
    pub token: TokenState,
    /// Why the last mint failed, in words gale wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The REST requests its token had left this hour, when gale last
    /// asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests_left: Option<u64>,
}

/// The credential as `GET /api/forges/{forge}/credential` and `status` show
/// it: the kind, the App ID, the Command text or when the Value was set, and
/// its health. Never a token or the key.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct View {
    /// `None` when there is no credential.
    pub kind: Option<CredentialKind>,
    /// The App's ID, for an App.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<u64>,
    /// Where the Token (or the App's key) comes from: a Command or a Value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<EntryKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_set_at: Option<String>,
    pub status: Health,
    /// Why it failed, in words gale wrote, when `status` is `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When the Token expires (RFC 3339), if GitHub said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// A sentence when the Token expires within [`EXPIRY_WARNING`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Who App-backed Runs push as: `<app-slug>[bot]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// The App's installations, once listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installations: Option<Vec<InstallationView>>,
}

impl View {
    /// Whether gale has a credential that last worked.
    pub fn works(&self) -> bool {
        self.status == Health::Ok
    }
}

/// What [`Credential::serve`] has for an owner.
#[derive(Debug, Clone)]
pub enum Serving {
    /// The token to use for the owner's repos.
    Token(Secret),
    /// The credential is an App with no installation for the owner: its
    /// Consumers are Unreachable.
    NoInstallation,
    /// The credential failed: nothing can be asked of GitHub.
    Failed(Failure),
}

/// The App's installation token a Run (or a fetch) of an owner uses as its
/// Forge credential (R-SEC-6).
#[derive(Debug, Clone)]
pub struct AppForge {
    pub installation: u64,
    pub token: Secret,
    /// `<data-dir>/tokens/<installation-id>`, kept current by every mint:
    /// the Run's `--gh-token-refresh-file`.
    pub refresh_file: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("could not write the credential's Value file: {0}")]
    Io(#[from] std::io::Error),
    /// The change makes no sense, in words gale wrote.
    #[error("{0}")]
    Invalid(String),
}

/// One installation's token.
#[derive(Default)]
struct Held {
    token: Option<Secret>,
    /// The token before the last mint, which callers may still hold.
    previous: Option<Secret>,
    minted_at: Option<Instant>,
    /// After a failed mint: not before then.
    retry_at: Option<Instant>,
    failure: Option<String>,
    requests_left: Option<u64>,
}

#[derive(Default)]
struct Memory {
    /// Bumped on every change or drop, so a resolve that raced one does not
    /// cache a stale token.
    generation: u64,
    /// The Token, or the App's key.
    cached: Option<Secret>,
    health: Option<Result<(), String>>,
    /// Set when a re-resolve after a 401 failed: gale stops using the
    /// credential until the Operator edits, tests or refreshes it.
    stopped: bool,
    expires_at: Option<i64>,
    /// The App's slug.
    slug: Option<String>,
    /// The App's installations; `None` until listed.
    installations: Option<Vec<Installation>>,
    /// Installation tokens, by installation id.
    held: HashMap<u64, Held>,
}

impl Memory {
    fn reset(&mut self) {
        self.generation += 1;
        self.cached = None;
        self.health = None;
        self.stopped = false;
        self.expires_at = None;
        self.slug = None;
        self.installations = None;
        self.held.clear();
    }

    fn installation_of(&self, owner: &str) -> Option<Option<u64>> {
        let list = self.installations.as_ref()?;
        Some(
            list.iter()
                .find(|i| i.owner.eq_ignore_ascii_case(owner))
                .map(|i| i.id),
        )
    }
}

/// The gale credential. Cheap to clone.
#[derive(Clone)]
pub struct Credential {
    store: Store,
    github: GitHub,
    /// `<data-dir>/secrets/forges/github/credential/`: the Token's or the key's Value.
    dir: PathBuf,
    /// `<data-dir>/tokens/`: installation tokens for Runs.
    tokens: PathBuf,
    path: OsString,
    timeout: Duration,
    remint_after: Duration,
    mint_retry: Duration,
    memory: Arc<Mutex<Memory>>,
    writing: Arc<tokio::sync::Mutex<()>>,
    /// One App call (list or mint) at a time.
    app_calls: Arc<tokio::sync::Mutex<()>>,
    changed: Arc<watch::Sender<u64>>,
}

impl Credential {
    /// The credential kept in `store`, with a Value under `secrets_root`
    /// (`<data-dir>/secrets`) and installation tokens in
    /// `<data-dir>/tokens`, checked against `github`. Commands run with
    /// `path` as their `PATH`.
    pub fn new(store: Store, secrets_root: PathBuf, github: GitHub, path: OsString) -> Credential {
        let tokens = secrets_root
            .parent()
            .unwrap_or(&secrets_root)
            .join("tokens");
        Credential {
            store,
            github,
            dir: secrets_root
                .join("forges")
                .join(secrets::GITHUB_FORGE)
                .join("credential"),
            tokens,
            path,
            timeout: secrets::COMMAND_TIMEOUT,
            remint_after: REMINT_AFTER,
            mint_retry: MINT_RETRY,
            memory: Arc::default(),
            writing: Arc::default(),
            app_calls: Arc::default(),
            changed: Arc::new(watch::channel(0).0),
        }
    }

    /// Re-mints installation tokens `remint_after` old, and retries a failed
    /// mint after `mint_retry` (tests shorten both).
    pub fn with_timing(mut self, remint_after: Duration, mint_retry: Duration) -> Credential {
        self.remint_after = remint_after;
        self.mint_retry = mint_retry;
        self
    }

    fn token_file(&self) -> PathBuf {
        self.dir.join("token")
    }

    fn key_file(&self) -> PathBuf {
        self.dir.join("app-key")
    }

    /// `<data-dir>/tokens/<installation>`.
    pub fn refresh_file(&self, installation: u64) -> PathBuf {
        self.tokens.join(installation.to_string())
    }

    /// Ticks whenever the credential's health or settings change, so
    /// `status` can follow.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// Re-mints due installation tokens every [`MAINTAIN_EVERY`], for as
    /// long as gale runs.
    pub fn start(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(MAINTAIN_EVERY).await;
                if let Err(err) = this.maintain().await {
                    tracing::error!(%err, "could not re-mint installation tokens");
                }
            }
        });
    }

    /// The credential as the API shows it.
    pub async fn view(&self) -> Result<View, StoreError> {
        let stored = self.stored().await?;
        let memory = self.memory.lock().unwrap();
        let Some(stored) = stored else {
            return Ok(View {
                kind: None,
                app_id: None,
                from: None,
                command: None,
                value_set_at: None,
                status: Health::Missing,
                reason: None,
                expires_at: None,
                warning: None,
                bot: None,
                installations: None,
            });
        };
        let (status, reason) = match &memory.health {
            None => (Health::Untested, None),
            Some(Ok(())) => (Health::Ok, None),
            Some(Err(r)) => (Health::Failed, Some(r.clone())),
        };
        let from = Some(if stored.command().is_some() {
            EntryKind::Command
        } else {
            EntryKind::Value
        });
        let command = stored.command().cloned();
        let value_set_at = stored.value_set_at().cloned();
        if let Stored::App { app_id, .. } = stored {
            let installations = memory.installations.as_ref().map(|list| {
                list.iter()
                    .map(|i| {
                        let held = memory.held.get(&i.id);
                        InstallationView {
                            id: i.id,
                            owner: i.owner.clone(),
                            token: match held {
                                Some(h) if h.failure.is_some() => TokenState::Failed,
                                Some(h) if h.token.is_some() => TokenState::Ok,
                                _ => TokenState::None,
                            },
                            reason: held.and_then(|h| h.failure.clone()),
                            requests_left: held.and_then(|h| h.requests_left),
                        }
                    })
                    .collect()
            });
            return Ok(View {
                kind: Some(CredentialKind::App),
                app_id: Some(app_id),
                from,
                command,
                value_set_at,
                status,
                reason,
                expires_at: None,
                warning: None,
                bot: memory.slug.as_ref().map(|s| format!("{s}[bot]")),
                installations,
            });
        }
        let now = unix_now();
        let warning = memory.expires_at.and_then(|at| {
            let left = at - now;
            (left <= EXPIRY_WARNING.as_secs() as i64).then(|| {
                if left <= 0 {
                    "The Token has expired. Give gale a new one.".to_owned()
                } else {
                    format!(
                        "The Token expires on {}. Give gale a new one before then.",
                        &github::rfc3339(at)[..10]
                    )
                }
            })
        });
        Ok(View {
            kind: Some(CredentialKind::Token),
            app_id: None,
            from,
            command,
            value_set_at,
            status,
            reason,
            expires_at: memory.expires_at.map(github::rfc3339),
            warning,
            bot: None,
            installations: None,
        })
    }

    /// Whether there is a credential at all.
    pub async fn is_configured(&self) -> Result<bool, StoreError> {
        Ok(self.stored().await?.is_some())
    }

    /// Whether the credential is an App.
    pub async fn is_app(&self) -> Result<bool, StoreError> {
        Ok(matches!(self.stored().await?, Some(Stored::App { .. })))
    }

    /// Sets the credential and records it as an Action by `actor`.
    pub async fn set(&self, new: NewCredential, actor: Actor) -> Result<View, CredentialError> {
        let _writing = self.writing.lock().await;
        let detail = match new {
            NewCredential::Token(NewSecret::Command(command)) => {
                let detail =
                    format!("Set the gale credential to a Token from the Command `{command}`.");
                self.write(Stored::Token {
                    command: Some(command),
                    value_set_at: None,
                })
                .await?;
                remove_if_present(&self.token_file())?;
                remove_if_present(&self.key_file())?;
                detail
            }
            NewCredential::Token(NewSecret::Value(value)) => {
                write_value(&self.token_file(), &value)?;
                let set_at = secrets::now(&self.store).await?;
                self.write(Stored::Token {
                    command: None,
                    value_set_at: Some(set_at),
                })
                .await?;
                remove_if_present(&self.key_file())?;
                "Set the gale credential to a Token given as a new Value.".to_owned()
            }
            NewCredential::App { app_id, key } => {
                let (command, value_set_at, how) = match key {
                    Some(NewSecret::Command(command)) => {
                        remove_if_present(&self.key_file())?;
                        let how = format!("its private key from the Command `{command}`");
                        (Some(command), None, how)
                    }
                    Some(NewSecret::Value(value)) => {
                        write_value(&self.key_file(), &value)?;
                        let set_at = secrets::now(&self.store).await?;
                        (
                            None,
                            Some(set_at),
                            "its private key given as a new Value".into(),
                        )
                    }
                    None => match self.stored().await? {
                        Some(Stored::App {
                            command,
                            value_set_at,
                            ..
                        }) => (command, value_set_at, "the private key it had".into()),
                        _ => {
                            return Err(CredentialError::Invalid(
                                "Give the App's private key as a Command or a Value.".into(),
                            ));
                        }
                    },
                };
                self.write(Stored::App {
                    app_id,
                    command,
                    value_set_at,
                })
                .await?;
                remove_if_present(&self.token_file())?;
                format!("Set the gale credential to the GitHub App {app_id}, with {how}.")
            }
        };
        self.memory.lock().unwrap().reset();
        self.record("credential_set", detail, actor).await?;
        self.notify();
        Ok(self.view().await?)
    }

    /// On a fresh install with no credential, sets it to a Token from
    /// [`FIRST_START_COMMAND`] as gale's own Action (R-SEC-7). Returns
    /// whether it did.
    pub async fn prefill(&self) -> Result<bool, CredentialError> {
        if self.is_configured().await? {
            return Ok(false);
        }
        self.set(
            NewCredential::Token(NewSecret::Command(FIRST_START_COMMAND.into())),
            Actor::Gale,
        )
        .await?;
        Ok(true)
    }

    /// Test: drops the token (or the App's key and tokens), resolves it
    /// afresh, asks GitHub whether it works and records the outcome as an
    /// Action. An App also re-lists its installations and mints each one a
    /// token.
    pub async fn test(&self, actor: Actor) -> Result<View, CredentialError> {
        self.check(actor, "credential_test", "Tested").await
    }

    /// Refresh: the same as Test (for an App: "Refresh installations").
    pub async fn refresh(&self, actor: Actor) -> Result<View, CredentialError> {
        self.check(actor, "credential_refresh", "Refreshed").await
    }

    async fn check(&self, actor: Actor, what: &str, verb: &str) -> Result<View, CredentialError> {
        let Some(stored) = self.stored().await? else {
            return Ok(self.view().await?);
        };
        let outcome = match stored {
            Stored::App { app_id, .. } => self.check_app(app_id).await?,
            Stored::Token { .. } => self.check_token().await?,
        };
        if let Err(why) = &outcome {
            tracing::warn!(reason = %why, "the gale credential failed its check");
        }
        let said = match &outcome {
            Ok(()) => "ok".to_owned(),
            Err(why) => format!("failed ({why})"),
        };
        self.record(what, format!("{verb} the gale credential: {said}."), actor)
            .await?;
        self.notify();
        Ok(self.view().await?)
    }

    async fn check_token(&self) -> Result<Result<(), String>, StoreError> {
        let generation = {
            let mut m = self.memory.lock().unwrap();
            m.generation += 1;
            m.cached = None;
            m.stopped = false;
            m.generation
        };
        let outcome = match self.resolve_now().await? {
            Err(failure) => Err(failure.reason().to_owned()),
            Ok(token) => match self.github.check(&token).await {
                Check::Accepted { expires_at } => {
                    let mut m = self.memory.lock().unwrap();
                    if m.generation == generation {
                        m.cached = Some(token);
                        m.expires_at = expires_at;
                    }
                    Ok(())
                }
                Check::Rejected => Err("GitHub rejected the token (401)".to_owned()),
                Check::Failed(why) => Err(why),
            },
        };
        let mut m = self.memory.lock().unwrap();
        if m.generation == generation {
            m.health = Some(outcome.clone());
        }
        Ok(outcome)
    }

    /// Drops the key, lists the installations again and mints each a token.
    async fn check_app(&self, app_id: u64) -> Result<Result<(), String>, StoreError> {
        let _calls = self.app_calls.lock().await;
        let generation = {
            let mut m = self.memory.lock().unwrap();
            m.generation += 1;
            m.cached = None;
            m.stopped = false;
            m.generation
        };
        let listed = self.list(generation, app_id).await?;
        if listed.is_ok() {
            let ids: Vec<u64> = self
                .memory
                .lock()
                .unwrap()
                .installations
                .iter()
                .flatten()
                .map(|i| i.id)
                .collect();
            for id in ids {
                let _ = self.mint(generation, app_id, id).await?;
            }
        }
        Ok(listed)
    }

    /// Lists the App's installations again (on Add Consumer and when a
    /// Consumer turns Unreachable, R-SEC-5). Nothing for a Token.
    pub async fn relist(&self) -> Result<(), StoreError> {
        let Some(Stored::App { app_id, .. }) = self.stored().await? else {
            return Ok(());
        };
        let _calls = self.app_calls.lock().await;
        let generation = {
            let m = self.memory.lock().unwrap();
            if m.stopped {
                return Ok(());
            }
            m.generation
        };
        let _ = self.list(generation, app_id).await?;
        Ok(())
    }

    /// Mints a new token for every installation whose token is
    /// [`REMINT_AFTER`] old (or that has none), unless a failed mint asked
    /// it to wait. Nothing for a Token, or before the first listing.
    pub async fn maintain(&self) -> Result<(), StoreError> {
        let Some(Stored::App { app_id, .. }) = self.stored().await? else {
            return Ok(());
        };
        let _calls = self.app_calls.lock().await;
        let (generation, due) = {
            let m = self.memory.lock().unwrap();
            if m.stopped {
                return Ok(());
            }
            let now = Instant::now();
            let due: Vec<u64> = m
                .installations
                .iter()
                .flatten()
                .filter(|i| {
                    let held = m.held.get(&i.id);
                    let old = held
                        .and_then(|h| h.minted_at)
                        .is_none_or(|at| now.duration_since(at) >= self.remint_after);
                    let waiting = held.and_then(|h| h.retry_at).is_some_and(|at| now < at);
                    old && !waiting
                })
                .map(|i| i.id)
                .collect();
            (m.generation, due)
        };
        for id in due {
            let _ = self.mint(generation, app_id, id).await?;
        }
        Ok(())
    }

    /// What the credential has for repos owned by `owner`.
    pub async fn serve(&self, owner: &str) -> Result<Serving, StoreError> {
        match self.stored().await? {
            Some(Stored::App { app_id, .. }) => Ok(match self.serve_app(app_id, owner).await? {
                AppServe::Token(token, _) => Serving::Token(token),
                AppServe::NoInstallation => Serving::NoInstallation,
                AppServe::Failed(f) => Serving::Failed(f),
            }),
            _ => Ok(match self.serve_token().await? {
                Ok(token) => Serving::Token(token),
                Err(f) => Serving::Failed(f),
            }),
        }
    }

    /// The token for repos owned by `owner`: with a Token, the held one (or
    /// else resolved now and held), the same for every owner; with an App,
    /// the owner's installation's. An owner with no installation is an
    /// `Err`.
    pub async fn token_for(&self, owner: &str) -> Result<Result<Secret, Failure>, StoreError> {
        Ok(match self.serve(owner).await? {
            Serving::Token(token) => Ok(token),
            Serving::NoInstallation => Err(Failure::new(format!(
                "the GitHub App has no installation for {owner}"
            ))),
            Serving::Failed(f) => Err(f),
        })
    }

    /// The App's installation token for `owner`'s Runs and fetches (R-SEC-6):
    /// `None` when the credential is not an App or the App has no
    /// installation for `owner`.
    pub async fn app_forge(
        &self,
        owner: &str,
    ) -> Result<Result<Option<AppForge>, Failure>, StoreError> {
        let Some(Stored::App { app_id, .. }) = self.stored().await? else {
            return Ok(Ok(None));
        };
        Ok(match self.serve_app(app_id, owner).await? {
            AppServe::Token(token, installation) => Ok(Some(AppForge {
                installation,
                token,
                refresh_file: self.refresh_file(installation),
            })),
            AppServe::NoInstallation => Ok(None),
            AppServe::Failed(f) => Err(Failure::new(format!(
                "the GitHub App's token for {owner} did not mint ({f})"
            ))),
        })
    }

    async fn serve_token(&self) -> Result<Result<Secret, Failure>, StoreError> {
        let generation = {
            let m = self.memory.lock().unwrap();
            if let Some(token) = &m.cached {
                return Ok(Ok(token.clone()));
            }
            if m.stopped {
                return Ok(Err(Failure::new(stopped_reason(&m))));
            }
            m.generation
        };
        self.resolve_and_hold(generation).await
    }

    /// The fast path from memory, else lists and mints as needed.
    async fn serve_app(&self, app_id: u64, owner: &str) -> Result<AppServe, StoreError> {
        if let Some(served) = self.served_from_memory(owner) {
            return Ok(served);
        }
        let _calls = self.app_calls.lock().await;
        if let Some(served) = self.served_from_memory(owner) {
            return Ok(served);
        }
        let generation = self.memory.lock().unwrap().generation;
        let listed = self.memory.lock().unwrap().installations.is_some();
        if !listed && let Err(why) = self.list(generation, app_id).await? {
            return Ok(AppServe::Failed(Failure::new(why)));
        }
        let installation = self.memory.lock().unwrap().installation_of(owner).flatten();
        let Some(id) = installation else {
            return Ok(AppServe::NoInstallation);
        };
        Ok(match self.mint(generation, app_id, id).await? {
            Ok(token) => AppServe::Token(token, id),
            Err(why) => AppServe::Failed(Failure::new(why)),
        })
    }

    fn served_from_memory(&self, owner: &str) -> Option<AppServe> {
        let m = self.memory.lock().unwrap();
        if m.stopped {
            return Some(AppServe::Failed(Failure::new(stopped_reason(&m))));
        }
        match m.installation_of(owner)? {
            None => Some(AppServe::NoInstallation),
            Some(id) => {
                let held = m.held.get(&id)?;
                match (&held.token, &held.failure, held.retry_at) {
                    (Some(token), _, _) => Some(AppServe::Token(token.clone(), id)),
                    // A failed mint waits before the next try.
                    (None, Some(why), Some(at)) if Instant::now() < at => {
                        Some(AppServe::Failed(Failure::new(why.clone())))
                    }
                    _ => None,
                }
            }
        }
    }

    /// Lists the App's installations and its slug, and notes how it went.
    async fn list(&self, generation: u64, app_id: u64) -> Result<Result<(), String>, StoreError> {
        let outcome = match self.jwt(generation, app_id).await? {
            Err(why) => Err(why),
            Ok(jwt) => match (
                self.github.app_slug(&jwt).await,
                self.github.installations(&jwt).await,
            ) {
                (Ok(slug), Ok(list)) => Ok((slug, list)),
                (Err(e), _) | (_, Err(e)) => Err(app_error(e)),
            },
        };
        let health = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
        {
            let mut m = self.memory.lock().unwrap();
            if m.generation != generation {
                return Ok(health);
            }
            if let Ok((slug, list)) = outcome {
                m.held.retain(|id, _| list.iter().any(|i| i.id == *id));
                m.slug = Some(slug);
                m.installations = Some(list);
            }
            m.health = Some(health.clone());
        }
        if let Err(why) = &health {
            tracing::warn!(reason = %why, "listing the GitHub App's installations failed");
        }
        self.notify();
        Ok(health)
    }

    /// Mints a token for the installation `id`, writes its refresh file and
    /// holds it; a failure keeps the last good token and waits
    /// [`MINT_RETRY`] before the next try.
    async fn mint(
        &self,
        generation: u64,
        app_id: u64,
        id: u64,
    ) -> Result<Result<Secret, String>, StoreError> {
        let minted = match self.jwt(generation, app_id).await? {
            Err(why) => Err(why),
            Ok(jwt) => self.github.mint(&jwt, id).await.map_err(app_error),
        };
        let minted = match minted {
            Ok(m) => match write_value(&self.refresh_file(id), &m.token) {
                Ok(()) => Ok(m),
                Err(err) => {
                    tracing::error!(%err, installation = id, "could not write an installation token file");
                    Err("gale could not write the token file".to_owned())
                }
            },
            Err(why) => Err(why),
        };
        let requests_left = match &minted {
            Ok(m) => self.github.requests_left(&m.token).await,
            Err(_) => None,
        };
        {
            let mut m = self.memory.lock().unwrap();
            if m.generation == generation {
                let held = m.held.entry(id).or_default();
                match &minted {
                    Ok(new) => {
                        held.previous = held.token.replace(new.token.clone());
                        held.minted_at = Some(Instant::now());
                        held.retry_at = None;
                        held.failure = None;
                        held.requests_left = requests_left;
                    }
                    Err(why) => {
                        held.retry_at = Some(Instant::now() + self.mint_retry);
                        held.failure = Some(why.clone());
                    }
                }
            }
        }
        match &minted {
            Ok(_) => tracing::info!(installation = id, "minted an installation token"),
            Err(why) => {
                tracing::warn!(installation = id, reason = %why, "minting an installation token failed")
            }
        }
        self.notify();
        Ok(match minted {
            Ok(m) => Ok(m.token),
            // The last good token stays in use.
            Err(why) => {
                let m = self.memory.lock().unwrap();
                m.held.get(&id).and_then(|h| h.token.clone()).ok_or(why)
            }
        })
    }

    /// A JWT for the App, from its key (held, or resolved now and held).
    async fn jwt(
        &self,
        generation: u64,
        app_id: u64,
    ) -> Result<Result<String, String>, StoreError> {
        let held = self.memory.lock().unwrap().cached.clone();
        let key = match held {
            Some(key) => key,
            None => match self.resolve_now().await? {
                Ok(key) => {
                    let mut m = self.memory.lock().unwrap();
                    if m.generation == generation {
                        m.cached = Some(key.clone());
                    }
                    key
                }
                Err(f) => return Ok(Err(format!("the App's private key did not resolve ({f})"))),
            },
        };
        Ok(github::app_jwt(app_id, key.expose(), unix_now()))
    }

    /// GitHub answered 401 to `token`: drops it and resolves the credential
    /// once more (for an App, mints that installation a new token). If that
    /// fails or gives back the same token, gale stops using the credential
    /// until the Operator edits, tests or refreshes it.
    pub async fn rejected(&self, token: &Secret) -> Result<Result<Secret, Failure>, StoreError> {
        if let Some(Stored::App { app_id, .. }) = self.stored().await? {
            return self.rejected_app(app_id, token).await;
        }
        let generation = {
            let mut m = self.memory.lock().unwrap();
            match &m.cached {
                // Someone else already replaced it: use theirs.
                Some(held) if held != token => return Ok(Ok(held.clone())),
                _ => {}
            }
            if m.stopped {
                return Ok(Err(Failure::new(stopped_reason(&m))));
            }
            m.generation += 1;
            m.cached = None;
            m.generation
        };
        tracing::warn!("GitHub rejected the gale credential; resolving it once more");
        let outcome = self.resolve_and_hold(generation).await?;
        let failure = match &outcome {
            Ok(again) if again == token => Some(Failure::new("GitHub rejected the token (401)")),
            Ok(_) => None,
            Err(f) => Some(f.clone()),
        };
        let Some(failure) = failure else {
            return Ok(outcome);
        };
        self.stop(generation, &failure);
        Ok(Err(failure))
    }

    async fn rejected_app(
        &self,
        app_id: u64,
        token: &Secret,
    ) -> Result<Result<Secret, Failure>, StoreError> {
        let _calls = self.app_calls.lock().await;
        let (generation, id) = {
            let mut m = self.memory.lock().unwrap();
            if m.stopped {
                return Ok(Err(Failure::new(stopped_reason(&m))));
            }
            let generation = m.generation;
            let mut found = None;
            for (id, held) in m.held.iter_mut() {
                if held.token.as_ref() == Some(token) {
                    held.token = None;
                    found = Some(*id);
                } else if held.previous.as_ref() == Some(token)
                    && let Some(current) = &held.token
                {
                    return Ok(Ok(current.clone()));
                }
            }
            (generation, found)
        };
        let failure = match id {
            None => Failure::new("GitHub rejected the token (401)"),
            Some(id) => {
                tracing::warn!(
                    installation = id,
                    "GitHub rejected an installation token; minting another"
                );
                match self.mint(generation, app_id, id).await? {
                    Ok(new) if new != *token => return Ok(Ok(new)),
                    Ok(_) => Failure::new("GitHub rejected the token (401)"),
                    Err(why) => Failure::new(why),
                }
            }
        };
        self.stop(generation, &failure);
        Ok(Err(failure))
    }

    fn stop(&self, generation: u64, failure: &Failure) {
        {
            let mut m = self.memory.lock().unwrap();
            if m.generation == generation {
                m.cached = None;
                m.stopped = true;
                m.health = Some(Err(failure.reason().to_owned()));
            }
        }
        tracing::warn!(reason = %failure, "gale stopped using its credential");
        self.notify();
    }

    /// Resolves the Token and, unless it changed meanwhile, holds it and
    /// notes how it went.
    async fn resolve_and_hold(
        &self,
        generation: u64,
    ) -> Result<Result<Secret, Failure>, StoreError> {
        let outcome = self.resolve_now().await?;
        let changed = {
            let mut m = self.memory.lock().unwrap();
            if m.generation != generation {
                return Ok(outcome);
            }
            let health = outcome
                .as_ref()
                .map(|_| ())
                .map_err(|f| f.reason().to_owned());
            m.cached = outcome.as_ref().ok().cloned();
            let changed = m.health.as_ref() != Some(&health);
            m.health = Some(health);
            changed
        };
        if let Err(f) = &outcome {
            tracing::warn!(reason = %f, "the gale credential failed to resolve");
        }
        if changed {
            self.notify();
        }
        Ok(outcome)
    }

    /// Runs the Command or reads the Value file: the Token, or the App's
    /// key.
    async fn resolve_now(&self) -> Result<Result<Secret, Failure>, StoreError> {
        Ok(match self.stored().await? {
            None => Err(Failure::new("there is no gale credential")),
            Some(stored) => match (stored.command(), &stored) {
                (Some(command), _) => run_command(command, self.timeout, &self.path).await,
                (None, Stored::Token { .. }) => read_value(&self.token_file()),
                (None, Stored::App { .. }) => read_value(&self.key_file()),
            },
        })
    }

    async fn stored(&self) -> Result<Option<Stored>, StoreError> {
        let text = self
            .store
            .call(|conn| {
                conn.query_row(
                    "SELECT credential FROM forges WHERE name = ?1",
                    [GITHUB_FORGE],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })
            .await?;
        Ok(text.flatten().and_then(|t| serde_json::from_str(&t).ok()))
    }

    async fn write(&self, stored: Stored) -> Result<(), StoreError> {
        let text = serde_json::to_string(&stored).expect("the credential serialises");
        self.store
            .call(move |conn| {
                // RETURNING makes a missing row an error, not a lost credential.
                conn.query_row(
                    "UPDATE forges SET credential = ?1 WHERE name = ?2 RETURNING name",
                    params![text, GITHUB_FORGE],
                    |_| Ok(()),
                )
            })
            .await
    }

    async fn record(&self, what: &str, detail: String, actor: Actor) -> Result<(), StoreError> {
        actions::record(
            &self.store,
            NewAction {
                actor,
                consumer: None,
                issue: None,
                run: None,
                what: what.to_owned(),
                detail,
            },
        )
        .await?;
        Ok(())
    }
}

/// What the App has for an owner.
enum AppServe {
    Token(Secret, u64),
    NoInstallation,
    Failed(Failure),
}

fn app_error(e: QueryError) -> String {
    match e {
        QueryError::Rejected => "GitHub rejected the App's ID or private key (401)".to_owned(),
        QueryError::Failed(why) => why,
    }
}

fn stopped_reason(m: &Memory) -> String {
    match &m.health {
        Some(Err(r)) => r.clone(),
        _ => "GitHub rejected the token (401)".to_owned(),
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
