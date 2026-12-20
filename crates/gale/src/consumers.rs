//! **Consumers** (R-CON-1, R-CON-2, R-CON-5 to R-CON-7).
//!
//! The Operator adds a Consumer by its GitHub repo, `owner/name`. gale
//! records it at once, then clones it in the background on the Host (the
//! [`Host`] seam) with the Consumer's Forge credential, and checks the
//! default branch tip for a root Consumer flake. Until the Prepare ticket
//! lands, a cloned Consumer is "not prepared".
//!
//! Removing a Consumer deletes its Clone, its row and its Secrets. Its
//! Actions stay, attributed to its name, and re-adding the same repo makes a
//! new Consumer. On the state stream a removed Consumer is a tombstone,
//! `{"name": …, "removed": true}`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::events::{Events, Kind};
use crate::host::{CloneSpec, Host, HostFailure};
use crate::secrets::{Name, Scope, Secret, Secrets, SecretsError};
use crate::status::Condition;
use crate::store::{Store, StoreError};

/// Where Consumers' repos live, unless gale is told otherwise.
pub const GITHUB: &str = "https://github.com";

/// The gale-wide Secret that is every Consumer's Forge credential until
/// per-Consumer tokens and the App land.
pub const FORGE_SECRET: &str = "GH_TOKEN";

/// A GitHub repo, `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub owner: String,
    pub name: String,
}

impl Repo {
    /// Parses `owner/name` (a trailing `.git` is dropped). `None` when it is
    /// not something GitHub would accept.
    pub fn parse(text: &str) -> Option<Repo> {
        let (owner, name) = text.trim().split_once('/')?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        let owner_ok = (1..=39).contains(&owner.len())
            && !owner.starts_with('-')
            && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let name_ok = (1..=100).contains(&name.len())
            && name != "."
            && name != ".."
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        (owner_ok && name_ok).then(|| Repo {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    fn full(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// Where a Consumer's Clone stands on one Host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneState {
    Cloning,
    Cloned,
    Failed,
}

impl CloneState {
    fn as_str(self) -> &'static str {
        match self {
            CloneState::Cloning => "cloning",
            CloneState::Cloned => "cloned",
            CloneState::Failed => "failed",
        }
    }

    fn parse(text: &str) -> CloneState {
        match text {
            "cloned" => CloneState::Cloned,
            "failed" => CloneState::Failed,
            _ => CloneState::Cloning,
        }
    }
}

/// A Consumer's Clone on one Host.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloneView {
    pub host: String,
    pub state: CloneState,
    /// Why the add failed, when `state` is `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<String>,
}

/// The `consumer` snapshot (R-API-1) and `GET /api/consumers/{name}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub name: String,
    pub repo: String,
    pub added_at: String,
    /// The most Runs at once; `None` for no limit (R-CON-6).
    pub cap: Option<u32>,
    pub clone: CloneView,
    /// What stops or explains the Consumer's work, most important first,
    /// each with a sentence for the app.
    pub conditions: Vec<Condition>,
}

/// What the state stream carries for a removed Consumer.
#[derive(Debug, Serialize)]
struct Removed<'a> {
    name: &'a str,
    removed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ConsumersError {
    #[error("no such Consumer")]
    NotFound,
    #[error("{0} is already a Consumer")]
    Exists(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error("could not remove the Clone: {0}")]
    Io(#[from] std::io::Error),
}

/// Every Consumer. Cheap to clone.
#[derive(Clone)]
pub struct Consumers {
    store: Store,
    events: Events,
    secrets: Secrets,
    host: Arc<dyn Host>,
    /// The forge repos are cloned from: `https://github.com`.
    git_url: String,
    /// Each Consumer's clone in progress.
    cloning: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// Serialises adds, removals and the end of a clone.
    writing: Arc<tokio::sync::Mutex<()>>,
}

impl Consumers {
    pub fn new(
        store: Store,
        events: Events,
        secrets: Secrets,
        host: Arc<dyn Host>,
        git_url: String,
    ) -> Consumers {
        Consumers {
            store,
            events,
            secrets,
            host,
            git_url: git_url.trim_end_matches('/').to_owned(),
            cloning: Arc::default(),
            writing: Arc::default(),
        }
    }

    /// Publishes every Consumer and restarts any clone a restart cut short.
    pub async fn start(&self) -> Result<(), ConsumersError> {
        for snapshot in self.list().await? {
            self.events
                .publish(Kind::Consumer, &snapshot.name, &snapshot);
            if snapshot.clone.state == CloneState::Cloning
                && let Some(repo) = Repo::parse(&snapshot.repo)
            {
                self.spawn_clone(snapshot.name, repo);
            }
        }
        Ok(())
    }

    /// Every Consumer, by name.
    pub async fn list(&self) -> Result<Vec<Snapshot>, ConsumersError> {
        let host = self.host.name();
        let rows = self
            .store
            .call(move |conn| {
                conn.prepare_cached(&select("ORDER BY c.name"))?
                    .query_map([host], from_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .await?;
        Ok(rows)
    }

    /// One Consumer.
    pub async fn get(&self, name: &str) -> Result<Snapshot, ConsumersError> {
        let host = self.host.name();
        let name = name.to_owned();
        self.store
            .call(move |conn| {
                conn.query_row(&select("WHERE c.name = ?2"), params![host, name], from_row)
                    .optional()
            })
            .await?
            .ok_or(ConsumersError::NotFound)
    }

    /// Records `repo` as a new Consumer and starts cloning it.
    pub async fn add(&self, repo: Repo, actor: Actor) -> Result<Snapshot, ConsumersError> {
        let _writing = self.writing.lock().await;
        let full = repo.full();
        let host = self.host.name();
        let name = self
            .store
            .call({
                let repo = repo.clone();
                move |conn| {
                    let tx = conn.transaction()?;
                    let taken = |n: &str| -> rusqlite::Result<bool> {
                        tx.query_row("SELECT 1 FROM consumers WHERE name = ?1", [n], |_| Ok(()))
                            .optional()
                            .map(|r| r.is_some())
                    };
                    let exists = tx
                        .query_row(
                            "SELECT 1 FROM consumers WHERE repo = ?1",
                            [repo.full()],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some();
                    if exists {
                        return Ok(None);
                    }
                    let both = format!("{}-{}", repo.owner, repo.name);
                    let mut name = repo.name.clone();
                    let mut n = 1;
                    while taken(&name)? {
                        n += 1;
                        name = if n == 2 {
                            both.clone()
                        } else {
                            format!("{both}-{}", n - 1)
                        };
                    }
                    tx.execute(
                        "INSERT INTO consumers (name, repo) VALUES (?1, ?2)",
                        params![name, repo.full()],
                    )?;
                    tx.execute(
                        "INSERT INTO clones (consumer, host, state) VALUES (?1, ?2, 'cloning') \
                         ON CONFLICT (consumer, host) DO UPDATE SET state = 'cloning', \
                         reason = NULL, default_branch = NULL, tip = NULL",
                        params![name, host],
                    )?;
                    tx.commit()?;
                    Ok(Some(name))
                }
            })
            .await?
            .ok_or_else(|| ConsumersError::Exists(full.clone()))?;
        self.record(
            &name,
            actor,
            "consumer_add",
            format!("Added {full} as the Consumer {name}."),
        )
        .await?;
        let snapshot = self.publish(&name).await?;
        self.spawn_clone(name, repo);
        Ok(snapshot)
    }

    /// Removes the Consumer: its Clone, its row and its Secrets. Its
    /// Actions stay.
    pub async fn remove(&self, name: &str, actor: Actor) -> Result<(), ConsumersError> {
        let _writing = self.writing.lock().await;
        let snapshot = self.get(name).await?;
        let task = self.cloning.lock().unwrap().remove(name);
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
        self.host.remove_clone(name).await?;
        let owned = name.to_owned();
        self.store
            .call(move |conn| {
                let tx = conn.transaction()?;
                tx.execute("DELETE FROM clones WHERE consumer = ?1", [&owned])?;
                tx.execute("DELETE FROM consumers WHERE name = ?1", [&owned])?;
                tx.commit()
            })
            .await?;
        self.secrets
            .remove_scope(&Scope::Consumer(name.to_owned()))
            .await?;
        self.record(
            name,
            actor,
            "consumer_remove",
            format!(
                "Removed the Consumer {name} ({}) and deleted its Clone.",
                snapshot.repo
            ),
        )
        .await?;
        self.events.remove(
            Kind::Consumer,
            name,
            &Removed {
                name,
                removed: true,
            },
        );
        Ok(())
    }

    /// Sets the most Runs at once (`None` for no limit).
    pub async fn set_cap(
        &self,
        name: &str,
        cap: Option<u32>,
        actor: Actor,
    ) -> Result<Snapshot, ConsumersError> {
        let _writing = self.writing.lock().await;
        let before = self.get(name).await?;
        if before.cap == cap {
            return Ok(before);
        }
        let owned = name.to_owned();
        self.store
            .call(move |conn| {
                conn.execute(
                    "UPDATE consumers SET cap = ?1 WHERE name = ?2",
                    params![cap, owned],
                )
            })
            .await?;
        let detail = match cap {
            Some(n) => format!("Set {name}'s most Runs at once to {n}."),
            None => format!("Removed {name}'s limit on Runs at once."),
        };
        self.record(name, actor, "consumer_cap", detail).await?;
        self.publish(name).await
    }

    fn spawn_clone(&self, name: String, repo: Repo) {
        let this = self.clone();
        let mut cloning = self.cloning.lock().unwrap();
        let key = name.clone();
        let task = tokio::spawn(async move {
            let outcome = this.clone_now(&name, &repo).await;
            let _writing = this.writing.lock().await;
            if let Err(err) = this.finish_clone(&name, outcome).await {
                tracing::error!(%err, consumer = %name, "could not record a clone");
            }
            this.cloning.lock().unwrap().remove(&name);
        });
        if let Some(old) = cloning.insert(key, task) {
            old.abort();
        }
    }

    async fn clone_now(&self, name: &str, repo: &Repo) -> Result<crate::host::Cloned, HostFailure> {
        let token = self.forge_credential().await?;
        let spec = CloneSpec {
            consumer: name.to_owned(),
            url: format!("{}/{}.git", self.git_url, repo.full()),
            token,
        };
        self.host.clone_consumer(spec).await
    }

    /// The Consumer's Forge credential: the gale-wide `GH_TOKEN` for now,
    /// or none at all (an anonymous clone) when there is no such entry.
    async fn forge_credential(&self) -> Result<Option<Secret>, HostFailure> {
        let name = Name::parse(FORGE_SECRET).expect("a valid name");
        match self.secrets.resolve(&Scope::Gale, &name).await {
            Ok(Ok(token)) => Ok(Some(token)),
            Ok(Err(failure)) => Err(HostFailure(format!(
                "The Forge credential, the gale-wide {FORGE_SECRET}, did not resolve: {failure}."
            ))),
            Err(SecretsError::NotFound) => Ok(None),
            Err(err) => {
                tracing::error!(%err, "could not resolve the Forge credential");
                Err(HostFailure(
                    "gale could not read the Forge credential.".into(),
                ))
            }
        }
    }

    async fn finish_clone(
        &self,
        name: &str,
        outcome: Result<crate::host::Cloned, HostFailure>,
    ) -> Result<(), ConsumersError> {
        let host = self.host.name();
        let owned = name.to_owned();
        let (state, reason, branch, tip) = match outcome {
            Ok(c) => (
                CloneState::Cloned,
                None,
                Some(c.default_branch),
                Some(c.tip),
            ),
            Err(f) => {
                tracing::warn!(consumer = %name, reason = %f, "adding a Consumer failed");
                (CloneState::Failed, Some(f.0), None, None)
            }
        };
        let updated = self
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE clones SET state = ?1, reason = ?2, default_branch = ?3, tip = ?4 \
                     WHERE consumer = ?5 AND host = ?6",
                    params![state.as_str(), reason, branch, tip, owned, host],
                )
            })
            .await?;
        if updated > 0 {
            self.publish(name).await?;
        }
        Ok(())
    }

    async fn publish(&self, name: &str) -> Result<Snapshot, ConsumersError> {
        let snapshot = self.get(name).await?;
        self.events.publish(Kind::Consumer, name, &snapshot);
        Ok(snapshot)
    }

    async fn record(
        &self,
        name: &str,
        actor: Actor,
        what: &str,
        detail: String,
    ) -> Result<(), ConsumersError> {
        actions::record(
            &self.store,
            NewAction {
                actor,
                consumer: Some(name.to_owned()),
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

fn select(tail: &str) -> String {
    format!(
        "SELECT c.name, c.repo, c.added_at, c.cap, k.host, k.state, k.reason, \
         k.default_branch, k.tip \
         FROM consumers c LEFT JOIN clones k ON k.consumer = c.name AND k.host = ?1 {tail}"
    )
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<Snapshot> {
    let name: String = row.get(0)?;
    let repo: String = row.get(1)?;
    let host: Option<String> = row.get(4)?;
    let state = CloneState::parse(&row.get::<_, Option<String>>(5)?.unwrap_or_default());
    let clone = CloneView {
        host: host.unwrap_or_else(|| crate::host::LOCAL.to_owned()),
        state,
        reason: row.get(6)?,
        default_branch: row.get(7)?,
        tip: row.get(8)?,
    };
    let conditions = conditions(&repo, &clone);
    Ok(Snapshot {
        name,
        repo,
        added_at: row.get(2)?,
        cap: row.get(3)?,
        clone,
        conditions,
    })
}

/// The Consumer's conditions, most important first.
fn conditions(repo: &str, clone: &CloneView) -> Vec<Condition> {
    let condition = match clone.state {
        CloneState::Cloning => Condition {
            code: "cloning",
            sentence: format!("gale is cloning {repo}."),
        },
        CloneState::Failed => Condition {
            code: "add_failed",
            sentence: format!(
                "Adding it failed: {}",
                clone.reason.as_deref().unwrap_or("gale does not know why.")
            ),
        },
        CloneState::Cloned => Condition {
            code: "not_prepared",
            sentence: "Not ready: it has no Prepared revision yet.".into(),
        },
    };
    vec![condition]
}
