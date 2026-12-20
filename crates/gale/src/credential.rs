//! The **gale credential** (R-SEC-5, R-SEC-7, ADR 0010): the one GitHub
//! credential gale itself holds. So far it is a **Token**: a PAT or
//! `gh auth token`, given as a Command or a Value.
//!
//! Code that needs GitHub asks one seam, [`Credential::token_for`], for "the
//! token for owner X"; with a Token every owner gets the same one. The token
//! is resolved once and held in memory. It is dropped on edit, Test or
//! Refresh, and on a 401, which the caller reports with
//! [`Credential::rejected`]: gale then resolves it once more. If that brings
//! back the same token, or fails, gale stops using the credential until the
//! Operator edits, tests or refreshes it, and `status` says why.
//!
//! The kind and Command live in the `settings` table under `credential`; a
//! Value lives only in the `0600` file `<data-dir>/secrets/credential/token`.
//! Nothing that leaves this module holds the token (G-3, NF-4).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::github::{self, Check, GitHub};
use crate::secrets::{
    self, EntryKind, Failure, NewSecret, Secret, read_value, remove_if_present, run_command,
    write_value,
};
use crate::store::{Store, StoreError};

/// What a fresh install starts with (R-SEC-7).
pub const FIRST_START_COMMAND: &str = "gh auth token";

/// How far ahead of a Token's expiry gale warns.
pub const EXPIRY_WARNING: Duration = Duration::from_secs(7 * 24 * 3600);

/// The `settings` key holding the credential's kind and Command.
const KEY: &str = "credential";

/// The credential's kinds. The App kind comes later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    Token,
}

/// The credential as stored in `settings`: never the token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Stored {
    Token {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_set_at: Option<String>,
    },
}

/// What to set the credential to.
#[derive(Debug, Clone)]
pub enum NewCredential {
    /// A Token, from a Command or a Value.
    Token(NewSecret),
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

/// The credential as `GET /api/credential` and `status` show it: the kind,
/// the Command text or when the Value was set, and its health. Never a token.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct View {
    /// `None` when there is no credential.
    pub kind: Option<CredentialKind>,
    /// Where the Token comes from: a Command or a Value.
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
}

impl View {
    /// Whether gale has a credential that last worked.
    pub fn works(&self) -> bool {
        self.status == Health::Ok
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("could not write the credential's Value file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Default)]
struct Memory {
    /// Bumped on every change or drop, so a resolve that raced one does not
    /// cache a stale token.
    generation: u64,
    cached: Option<Secret>,
    health: Option<Result<(), String>>,
    /// Set when a re-resolve after a 401 failed: gale stops using the
    /// credential until the Operator edits, tests or refreshes it.
    stopped: bool,
    expires_at: Option<i64>,
}

/// The gale credential. Cheap to clone.
#[derive(Clone)]
pub struct Credential {
    store: Store,
    github: GitHub,
    file: PathBuf,
    path: OsString,
    timeout: Duration,
    memory: Arc<Mutex<Memory>>,
    writing: Arc<tokio::sync::Mutex<()>>,
    changed: Arc<watch::Sender<u64>>,
}

impl Credential {
    /// The credential kept in `store`, with a Value under `secrets_root`
    /// (`<data-dir>/secrets`), checked against `github`. Commands run with
    /// `path` as their `PATH`.
    pub fn new(store: Store, secrets_root: PathBuf, github: GitHub, path: OsString) -> Credential {
        Credential {
            store,
            github,
            file: secrets_root.join("credential").join("token"),
            path,
            timeout: secrets::COMMAND_TIMEOUT,
            memory: Arc::default(),
            writing: Arc::default(),
            changed: Arc::new(watch::channel(0).0),
        }
    }

    /// Ticks whenever the credential's health or settings change, so
    /// `status` can follow.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The credential as the API shows it.
    pub async fn view(&self) -> Result<View, StoreError> {
        let stored = self.stored().await?;
        let memory = self.memory.lock().unwrap();
        let Some(Stored::Token {
            command,
            value_set_at,
        }) = stored
        else {
            return Ok(View {
                kind: None,
                from: None,
                command: None,
                value_set_at: None,
                status: Health::Missing,
                reason: None,
                expires_at: None,
                warning: None,
            });
        };
        let (status, reason) = match &memory.health {
            None => (Health::Untested, None),
            Some(Ok(())) => (Health::Ok, None),
            Some(Err(r)) => (Health::Failed, Some(r.clone())),
        };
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
            from: Some(if command.is_some() {
                EntryKind::Command
            } else {
                EntryKind::Value
            }),
            command,
            value_set_at,
            status,
            reason,
            expires_at: memory.expires_at.map(github::rfc3339),
            warning,
        })
    }

    /// Whether there is a credential at all.
    pub async fn is_configured(&self) -> Result<bool, StoreError> {
        Ok(self.stored().await?.is_some())
    }

    /// Sets the credential and records it as an Action by `actor`.
    pub async fn set(&self, new: NewCredential, actor: Actor) -> Result<View, CredentialError> {
        let _writing = self.writing.lock().await;
        let NewCredential::Token(token) = new;
        let detail = match token {
            NewSecret::Command(command) => {
                let detail =
                    format!("Set the gale credential to a Token from the Command `{command}`.");
                self.write(Stored::Token {
                    command: Some(command),
                    value_set_at: None,
                })
                .await?;
                remove_if_present(&self.file)?;
                detail
            }
            NewSecret::Value(value) => {
                write_value(&self.file, &value)?;
                let set_at = secrets::now(&self.store).await?;
                self.write(Stored::Token {
                    command: None,
                    value_set_at: Some(set_at),
                })
                .await?;
                "Set the gale credential to a Token given as a new Value.".to_owned()
            }
        };
        {
            let mut m = self.memory.lock().unwrap();
            m.generation += 1;
            m.cached = None;
            m.health = None;
            m.stopped = false;
            m.expires_at = None;
        }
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

    /// Test: drops the token, resolves it afresh, asks GitHub whether it
    /// works and records the outcome as an Action.
    pub async fn test(&self, actor: Actor) -> Result<View, CredentialError> {
        self.check(actor, "credential_test", "Tested").await
    }

    /// Refresh: the same as Test for a Token (an App also re-lists its
    /// installations).
    pub async fn refresh(&self, actor: Actor) -> Result<View, CredentialError> {
        self.check(actor, "credential_refresh", "Refreshed").await
    }

    async fn check(&self, actor: Actor, what: &str, verb: &str) -> Result<View, CredentialError> {
        if !self.is_configured().await? {
            return Ok(self.view().await?);
        }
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
        {
            let mut m = self.memory.lock().unwrap();
            if m.generation == generation {
                m.health = Some(outcome.clone());
            }
        }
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

    /// The token for repos owned by `owner`: the held one, or else resolved
    /// now and held. With a Token, every owner gets the same one.
    pub async fn token_for(&self, _owner: &str) -> Result<Result<Secret, Failure>, StoreError> {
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

    /// GitHub answered 401 to `token`: drops it and resolves the credential
    /// once more. If that fails or gives back the same token, gale stops
    /// using the credential until the Operator edits, tests or refreshes it.
    pub async fn rejected(&self, token: &Secret) -> Result<Result<Secret, Failure>, StoreError> {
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
        Ok(Err(failure))
    }

    /// Resolves the credential and, unless it changed meanwhile, holds the
    /// token and notes how it went.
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

    /// Runs the Command or reads the Value file.
    async fn resolve_now(&self) -> Result<Result<Secret, Failure>, StoreError> {
        Ok(match self.stored().await? {
            None => Err(Failure::new("there is no gale credential")),
            Some(Stored::Token {
                command: Some(command),
                ..
            }) => run_command(&command, self.timeout, &self.path).await,
            Some(Stored::Token { command: None, .. }) => read_value(&self.file),
        })
    }

    async fn stored(&self) -> Result<Option<Stored>, StoreError> {
        let text = self
            .store
            .call(|conn| {
                conn.query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
            })
            .await?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }

    async fn write(&self, stored: Stored) -> Result<(), StoreError> {
        let text = serde_json::to_string(&stored).expect("the credential serialises");
        self.store
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![KEY, text],
                )
            })
            .await?;
        Ok(())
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
