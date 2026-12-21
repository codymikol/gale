//! **Consumers** (R-CON-1, R-CON-2, R-CON-5 to R-CON-7).
//!
//! The Operator adds a Consumer by its GitHub repo, `owner/name`. gale
//! records it at once, then clones it in the background on the Host (the
//! [`Host`] seam) with the Consumer's Forge credential, and checks the
//! default branch tip for a root Consumer flake. Then it Prepares the tip
//! ([`crate::prepare`]); the Consumer is ready once it has a Prepared
//! revision (R-CON-3), and adding it fails if that first Prepare fails.
//!
//! Removing a Consumer deletes its Clone, its row, its revisions and its
//! Secrets. Its
//! Actions stay, attributed to its name, and re-adding the same repo makes a
//! new Consumer. On the state stream a removed Consumer is a tombstone,
//! `{"name": …, "removed": true}`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::capacity::GIB;
use crate::credential::Credential;
use crate::events::{Events, Kind};
use crate::host::{CloneSpec, FetchSpec, Host, HostFailure};
use crate::prepare::{self, Phase, PreparedRevision, Prepares, Revisions};
use crate::revision::short;
use crate::secrets::{Name, Resolved, Scope, Secret, Secrets, SecretsError};
use crate::settings;
use crate::spindrift::{Labels, TESTED};
use crate::status::Condition;
use crate::store::{Store, StoreError};

/// The Box memory limit gale assumes when a flake leaves it unset (G-1).
pub const ASSUMED_MEMORY_LIMIT: u64 = 5 * GIB;

/// Where Consumers' repos live, unless gale is told otherwise.
pub const GITHUB: &str = "https://github.com";

pub use crate::spindrift::FORGE_SECRET;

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

    /// The owner and name of a repo gale stored as `owner/name` (it was
    /// parsed on the way in); the name is empty if there is no `/`.
    pub fn split(repo: &str) -> (&str, &str) {
        repo.split_once('/').unwrap_or((repo, ""))
    }

    /// The owner of a repo gale stored as `owner/name`: whose App
    /// installation, if any, serves it.
    pub fn owner_of(repo: &str) -> &str {
        Repo::split(repo).0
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
    /// Paused by the Operator: gale launches nothing for it (R-CON-6).
    pub paused: bool,
    /// gale stopped launching for it after two Startup failures in a row,
    /// until the Operator resumes it (R-RUN-5).
    pub unhealthy: bool,
    /// Why it is Unhealthy, as a sentence.
    #[serde(skip)]
    pub unhealthy_reason: Option<String>,
    pub clone: CloneView,
    /// The newest Prepared revision, which Runs use (R-WEB-4's facts).
    pub prepared: Option<PreparedView>,
    /// The tip's Prepare, while the tip is not Prepared.
    pub prepare: Option<PrepareView>,
    /// What stops or explains the Consumer's work, most important first,
    /// each with a sentence for the app.
    pub conditions: Vec<Condition>,
    /// The Secret names its Runs use (R-SEC-2, R-WEB-4): `GH_TOKEN`, then
    /// the Prepared Driver's credentials.
    pub secret_names: Vec<&'static str>,
}

/// A Prepared revision's facts, as the Consumer panel shows them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreparedView {
    pub sha: String,
    /// The locked spindrift's release, `v0.39.1`.
    pub release: String,
    /// The release is newer than gale was tested with.
    pub untested: bool,
    pub spindrift_rev: String,
    /// The Box memory limit: the flake's, or the assumed 5g.
    pub memory_limit_bytes: u64,
    /// The flake leaves the limit unset, so gale assumes 5g (G-1).
    pub memory_limit_assumed: bool,
    /// Every Run's Footprint: the memory limit plus the per-Run overhead.
    pub footprint_bytes: u64,
    pub driver: String,
    pub runtime: String,
    pub nix_in_box: bool,
    pub labels: Labels,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    pub prepared_at: String,
}

/// The tip's Prepare.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrepareView {
    pub sha: String,
    pub state: Phase,
    /// Failed attempts so far.
    pub attempts: u32,
    /// The last failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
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
    #[error("the tip has not failed Prepare")]
    NotFailed,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error("could not remove the Clone: {0}")]
    Io(#[from] std::io::Error),
    #[error("fetching failed: {0}")]
    Fetch(String),
}

/// Every Consumer. Cheap to clone.
#[derive(Clone)]
pub struct Consumers {
    store: Store,
    events: Events,
    secrets: Secrets,
    host: Arc<dyn Host>,
    prepares: Prepares,
    /// The forge repos are cloned from: `https://github.com`.
    git_url: String,
    /// Each Consumer's clone in progress.
    cloning: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// Serialises adds, removals and the end of a clone.
    writing: Arc<tokio::sync::Mutex<()>>,
    /// Consumers the gale credential cannot see (R-POL-5). In memory only:
    /// the next poll finds out again.
    unreachable: Arc<Mutex<HashMap<String, Unreachable>>>,
    /// The gale credential, for the App's installation tokens (R-SEC-6).
    credential: Option<Credential>,
    /// Consumers that are Secrets unavailable (R-SEC-3), with the reason.
    /// In memory only: every admission pass finds out again.
    secrets_unavailable: Arc<Mutex<HashMap<String, String>>>,
    /// Consumers with a fetch in flight: at most one each (R-CON-4).
    fetching: Arc<Mutex<HashSet<String>>>,
}

/// Why a Consumer is Unreachable (R-POL-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unreachable {
    /// The gale credential cannot see its repo.
    Unseen,
    /// The gale credential is an App with no installation for its owner.
    NoInstallation,
}

/// Why there is no Forge credential to use.
enum ForgeFailure {
    /// The Secret did not resolve: the Consumer is Secrets unavailable.
    Unavailable(String),
    Other(String),
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The tombstone of a removed Consumer's Queue on the state stream.
#[derive(Debug, Serialize)]
struct RemovedQueue<'a> {
    consumer: &'a str,
    removed: bool,
}

/// Takes a Consumer's fetch slot until dropped.
struct FetchSlot {
    fetching: Arc<Mutex<HashSet<String>>>,
    name: String,
}

impl Drop for FetchSlot {
    fn drop(&mut self) {
        self.fetching.lock().unwrap().remove(&self.name);
    }
}

impl Consumers {
    pub fn new(
        store: Store,
        events: Events,
        secrets: Secrets,
        host: Arc<dyn Host>,
        prepares: Prepares,
        git_url: String,
    ) -> Consumers {
        Consumers {
            store,
            events,
            secrets,
            host,
            prepares,
            git_url: git_url.trim_end_matches('/').to_owned(),
            cloning: Arc::default(),
            writing: Arc::default(),
            unreachable: Arc::default(),
            credential: None,
            secrets_unavailable: Arc::default(),
            fetching: Arc::default(),
        }
    }

    /// Uses `credential`'s App installation tokens as Forge credentials.
    pub fn with_credential(mut self, credential: Credential) -> Consumers {
        self.credential = Some(credential);
        self
    }

    /// Notes whether the gale credential can see the Consumer's repo
    /// (R-POL-5), and republishes it when that changed.
    /// Returns whether it turned Unreachable just now.
    pub async fn set_reachable(&self, name: &str, reachable: bool) -> Result<bool, ConsumersError> {
        self.mark_unreachable(name, (!reachable).then_some(Unreachable::Unseen))
            .await
    }

    /// Notes that the gale credential is an App with no installation for
    /// the Consumer's owner (R-POL-1): it is Unreachable. Returns whether it
    /// turned Unreachable just now.
    pub async fn set_no_installation(&self, name: &str) -> Result<bool, ConsumersError> {
        self.mark_unreachable(name, Some(Unreachable::NoInstallation))
            .await
    }

    async fn mark_unreachable(
        &self,
        name: &str,
        why: Option<Unreachable>,
    ) -> Result<bool, ConsumersError> {
        let (changed, turned) = {
            let mut map = self.unreachable.lock().unwrap();
            match why {
                None => (map.remove(name).is_some(), false),
                Some(why) => match map.insert(name.to_owned(), why) {
                    None => (true, true),
                    Some(old) => (old != why, false),
                },
            }
        };
        if changed {
            match why {
                None => tracing::info!(consumer = %name, "the Consumer is reachable again"),
                Some(Unreachable::Unseen) => {
                    tracing::warn!(consumer = %name, "the gale credential cannot see the Consumer")
                }
                Some(Unreachable::NoInstallation) => {
                    tracing::warn!(consumer = %name, "the GitHub App has no installation for the Consumer's owner")
                }
            }
            match self.publish(name).await {
                Ok(_) | Err(ConsumersError::NotFound) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(turned)
    }

    /// Whether the Consumer is Unreachable.
    pub fn is_unreachable(&self, name: &str) -> bool {
        self.unreachable.lock().unwrap().contains_key(name)
    }

    /// Notes that a Secret the Consumer needs did not resolve (`Some(why)`,
    /// a gale-written sentence) or that all of them did (`None`), and
    /// republishes it when that changed (R-SEC-3). No issue is touched.
    pub async fn set_secrets_unavailable(
        &self,
        name: &str,
        why: Option<String>,
    ) -> Result<(), ConsumersError> {
        let changed = {
            let mut map = self.secrets_unavailable.lock().unwrap();
            match why {
                Some(why) => map.insert(name.to_owned(), why.clone()).as_ref() != Some(&why),
                None => map.remove(name).is_some(),
            }
        };
        if changed {
            match self.secrets_unavailable(name) {
                Some(why) => {
                    tracing::warn!(consumer = %name, reason = %why, "the Consumer is Secrets unavailable")
                }
                None => tracing::info!(consumer = %name, "the Consumer's Secrets resolve again"),
            }
            match self.publish(name).await {
                Ok(_) | Err(ConsumersError::NotFound) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Why the Consumer is Secrets unavailable, if it is.
    pub fn secrets_unavailable(&self, name: &str) -> Option<String> {
        self.secrets_unavailable.lock().unwrap().get(name).cloned()
    }

    /// Fetches the Consumer's Clone with its Forge credential (R-CON-4,
    /// R-CON-5) and, when its default branch moved, records the new tip and
    /// Prepares it. Returns the new tip, or `None` when it did not move or a
    /// fetch was already in flight.
    pub async fn fetch(&self, name: &str) -> Result<Option<String>, ConsumersError> {
        if !self.fetching.lock().unwrap().insert(name.to_owned()) {
            return Ok(None);
        }
        let _slot = FetchSlot {
            fetching: self.fetching.clone(),
            name: name.to_owned(),
        };
        let snapshot = self.get(name).await?;
        let (CloneState::Cloned, Some(branch)) =
            (snapshot.clone.state, snapshot.clone.default_branch.clone())
        else {
            return Ok(None);
        };
        // Fetches skip a Consumer that is Secrets unavailable (R-SEC-3).
        if self.secrets_unavailable(name).is_some() {
            return Ok(None);
        }
        let token = match self.forge_credential(name).await {
            Ok(token) => token,
            Err(ForgeFailure::Unavailable(why)) => {
                self.set_secrets_unavailable(name, Some(why.clone()))
                    .await?;
                return Err(ConsumersError::Fetch(why));
            }
            Err(ForgeFailure::Other(why)) => return Err(ConsumersError::Fetch(why)),
        };
        let tip = self
            .host
            .fetch(FetchSpec {
                consumer: name.to_owned(),
                branch,
                token,
            })
            .await
            .map_err(|f| ConsumersError::Fetch(f.0))?;
        if snapshot.clone.tip.as_deref() == Some(tip.as_str()) {
            return Ok(None);
        }
        self.record(
            name,
            Actor::Gale,
            "fetch",
            format!(
                "Fetched {name}: its default branch moved to {}, which gale Prepares.",
                short(&tip)
            ),
        )
        .await?;
        self.tip_moved(name, &tip).await?;
        Ok(Some(tip))
    }

    /// Publishes every Consumer, restarts any clone a restart cut short and
    /// queues a Prepare for every tip that is neither Prepared nor failed.
    pub async fn start(&self) -> Result<(), ConsumersError> {
        for snapshot in self.list().await? {
            self.events
                .publish(Kind::Consumer, &snapshot.name, &snapshot);
            if snapshot.clone.state == CloneState::Cloning
                && let Some(repo) = Repo::parse(&snapshot.repo)
            {
                self.spawn_clone(snapshot.name, repo);
            } else if snapshot.clone.state == CloneState::Cloned
                && let Some(tip) = &snapshot.clone.tip
                && snapshot
                    .prepare
                    .as_ref()
                    .is_some_and(|p| p.state != Phase::Failed)
            {
                self.prepares.request(&snapshot.name, tip);
            }
        }
        Ok(())
    }

    /// Every Consumer, by name.
    pub async fn list(&self) -> Result<Vec<Snapshot>, ConsumersError> {
        self.query(None).await
    }

    /// One Consumer.
    pub async fn get(&self, name: &str) -> Result<Snapshot, ConsumersError> {
        self.query(Some(name.to_owned()))
            .await?
            .pop()
            .ok_or(ConsumersError::NotFound)
    }

    async fn query(&self, name: Option<String>) -> Result<Vec<Snapshot>, ConsumersError> {
        let host = self.host.name();
        let overhead = settings::load(&self.store).await?.overhead_bytes;
        let rows = self
            .store
            .call(move |conn| {
                let mut out = Vec::new();
                let mut stmt = match name {
                    Some(_) => conn.prepare_cached(&select("WHERE c.name = ?2"))?,
                    None => conn.prepare_cached(&select("ORDER BY c.name"))?,
                };
                let rows = match &name {
                    Some(n) => stmt.query_map(params![host, n], from_row)?,
                    None => stmt.query_map(params![host], from_row)?,
                };
                for row in rows {
                    let (snapshot, tip) = row?;
                    let revisions = prepare::load(conn, &snapshot.name, host, tip.as_deref())?;
                    out.push((snapshot, revisions));
                }
                Ok(out)
            })
            .await?;
        Ok(rows
            .into_iter()
            .map(|(snapshot, revisions)| self.complete(snapshot, revisions, overhead))
            .collect())
    }

    /// Adds the revisions, the Prepare in progress and the conditions.
    fn complete(&self, mut snapshot: Snapshot, revisions: Revisions, overhead: u64) -> Snapshot {
        snapshot.prepared = revisions.prepared.map(|p| prepared_view(p, overhead));
        let tip = snapshot.clone.tip.as_deref();
        let tip_prepared = snapshot.prepared.as_ref().map(|p| p.sha.as_str()) == tip;
        let phase = self.prepares.phase(&snapshot.name);
        snapshot.prepare = match (tip, tip_prepared, revisions.tip) {
            (Some(_), false, Some(row)) => Some(PrepareView {
                state: if row.failed {
                    Phase::Failed
                } else {
                    phase
                        .filter(|(sha, _)| *sha == row.sha)
                        .map_or(Phase::Queued, |(_, p)| p)
                },
                sha: row.sha,
                attempts: row.attempts,
                reason: row.reason,
            }),
            (Some(tip), false, None) if snapshot.clone.state == CloneState::Cloned => {
                Some(PrepareView {
                    sha: tip.to_owned(),
                    state: phase
                        .filter(|(sha, _)| sha == tip)
                        .map_or(Phase::Queued, |(_, p)| p),
                    attempts: 0,
                    reason: None,
                })
            }
            _ => None,
        };
        snapshot.secret_names = crate::spindrift::needed_secrets(
            snapshot.prepared.as_ref().map_or("", |p| p.driver.as_str()),
        )
        .collect();
        snapshot.conditions = conditions(&snapshot);
        if let Some(why) = self.secrets_unavailable(&snapshot.name) {
            snapshot.conditions.insert(
                0,
                Condition {
                    code: "secrets_unavailable",
                    sentence: format!(
                        "Secrets unavailable: {why}, so gale launches nothing for {} and does \
                         not fetch it. No issue is touched; gale tries again every pass and \
                         this clears on its own.",
                        snapshot.name
                    ),
                },
            );
        }
        let unreachable = self
            .unreachable
            .lock()
            .unwrap()
            .get(&snapshot.name)
            .copied();
        if let Some(why) = unreachable {
            let sentence = match why {
                Unreachable::Unseen => format!(
                    "Unreachable: the gale credential cannot see {}, so gale does not poll \
                     its Queue. This clears on its own once it can.",
                    snapshot.repo
                ),
                Unreachable::NoInstallation => format!(
                    "Unreachable: the GitHub App has no installation for {}, so gale does not \
                     poll {}. Install the App there, then Refresh installations in Settings → \
                     GitHub.",
                    Repo::owner_of(&snapshot.repo),
                    snapshot.repo
                ),
            };
            snapshot.conditions.insert(
                0,
                Condition {
                    code: "unreachable",
                    sentence,
                },
            );
        }
        snapshot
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
        self.prepares.forget(name);
        self.host.remove_clone(name).await?;
        let owned = name.to_owned();
        self.store
            .call(move |conn| {
                let tx = conn.transaction()?;
                prepare::delete(&tx, &owned)?;
                tx.execute("DELETE FROM clones WHERE consumer = ?1", [&owned])?;
                tx.execute("DELETE FROM declines WHERE consumer = ?1", [&owned])?;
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
        self.unreachable.lock().unwrap().remove(name);
        self.secrets_unavailable.lock().unwrap().remove(name);
        self.events.remove(
            Kind::Queue,
            name,
            &RemovedQueue {
                consumer: name,
                removed: true,
            },
        );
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

    /// Pauses or Resumes the Consumer (R-CON-6), recorded as an Action.
    /// Resume also clears Unhealthy and its Startup-failure count
    /// (R-RUN-5). Returns its snapshot and whether anything changed.
    pub async fn set_paused(
        &self,
        name: &str,
        paused: bool,
        actor: Actor,
    ) -> Result<(Snapshot, bool), ConsumersError> {
        let _writing = self.writing.lock().await;
        let before = self.get(name).await?;
        let clears = !paused && before.unhealthy;
        if before.paused == paused && !clears {
            return Ok((before, false));
        }
        let owned = name.to_owned();
        self.store
            .call(move |conn| {
                if paused {
                    conn.execute(
                        "UPDATE consumers SET paused = 1 WHERE name = ?1",
                        params![owned],
                    )
                } else {
                    conn.execute(
                        "UPDATE consumers SET paused = 0, unhealthy = NULL, \
                         startup_failures = 0 WHERE name = ?1",
                        params![owned],
                    )
                }
            })
            .await?;
        let (what, detail) = if paused {
            ("pause", format!("Paused {name}."))
        } else if clears {
            (
                "resume",
                format!("Resumed {name}, clearing Unhealthy: gale launches for it again."),
            )
        } else {
            ("resume", format!("Resumed {name}."))
        };
        self.record(name, actor, what, detail).await?;
        Ok((self.publish(name).await?, true))
    }

    /// The Consumer's Clone now holds `tip` as its default branch's tip
    /// (after a fetch): records it and Prepares it (R-PRE-1).
    pub async fn tip_moved(&self, name: &str, tip: &str) -> Result<Snapshot, ConsumersError> {
        let host = self.host.name();
        let (owned, sha) = (name.to_owned(), tip.to_owned());
        let updated = self
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE clones SET tip = ?1 WHERE consumer = ?2 AND host = ?3 \
                     AND state = 'cloned'",
                    params![sha, owned, host],
                )
            })
            .await?;
        if updated == 0 {
            return Err(ConsumersError::NotFound);
        }
        self.prepares.request(name, tip);
        self.publish(name).await
    }

    /// Starts the failed tip's Prepare again (R-PRE-4, G-4).
    pub async fn retry_prepare(
        &self,
        name: &str,
        actor: Actor,
    ) -> Result<Snapshot, ConsumersError> {
        let snapshot = self.get(name).await?;
        let Some(failed) = snapshot
            .prepare
            .as_ref()
            .filter(|p| p.state == Phase::Failed)
        else {
            return Err(ConsumersError::NotFailed);
        };
        let sha = failed.sha.clone();
        if !self.prepares.retry(name, &sha).await? {
            return Err(ConsumersError::NotFailed);
        }
        self.record(
            name,
            actor,
            "retry_prepare",
            format!("Retried the Prepare of {}.", short(&sha)),
        )
        .await?;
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
        let token = self.forge_credential(name).await.map_err(|f| match f {
            ForgeFailure::Unavailable(why) => HostFailure(capitalise(&why) + "."),
            ForgeFailure::Other(why) => HostFailure(why),
        })?;
        let spec = CloneSpec {
            consumer: name.to_owned(),
            url: format!("{}/{}.git", self.git_url, repo.full()),
            token,
        };
        self.host.clone_consumer(spec).await
    }

    /// The Consumer's Forge credential (R-SEC-6): its own `GH_TOKEN`
    /// Secret, else the App's installation token for its owner, else the
    /// gale-wide `GH_TOKEN`, or none at all (an anonymous clone) when there
    /// is none of those.
    async fn forge_credential(&self, consumer: &str) -> Result<Option<Secret>, ForgeFailure> {
        let name = Name::parse(FORGE_SECRET).expect("a valid name");
        let own = Scope::Consumer(consumer.to_owned());
        let has_own = match self.secrets.entry(&own, &name).await {
            Ok(_) => true,
            Err(SecretsError::NotFound) => false,
            Err(err) => {
                tracing::error!(%err, "could not read the Forge credential");
                return Err(ForgeFailure::Other(
                    "gale could not read the Forge credential.".into(),
                ));
            }
        };
        if !has_own && let Some(credential) = &self.credential {
            let owner = self.owner_of(consumer).await.map_err(|err| {
                tracing::error!(%err, "could not read a Consumer");
                ForgeFailure::Other("gale could not read the Forge credential.".into())
            })?;
            match credential.app_forge(&owner).await {
                Ok(Ok(Some(app))) => return Ok(Some(app.token)),
                Ok(Ok(None)) => {}
                Ok(Err(failure)) => {
                    return Err(ForgeFailure::Unavailable(format!(
                        "the Forge credential, {failure}"
                    )));
                }
                Err(err) => {
                    tracing::error!(%err, "could not read the gale credential");
                    return Err(ForgeFailure::Other(
                        "gale could not read the Forge credential.".into(),
                    ));
                }
            }
        }
        match self.secrets.resolve_for(consumer, &name).await {
            Ok(Resolved {
                value: Ok(token), ..
            }) => Ok(Some(token)),
            Ok(Resolved {
                scope,
                value: Err(failure),
            }) => {
                let whose = match scope {
                    Scope::Gale => "the gale-wide".to_owned(),
                    Scope::Consumer(c) => format!("{c}'s own"),
                };
                Err(ForgeFailure::Unavailable(format!(
                    "the Forge credential, {whose} {FORGE_SECRET}, did not resolve ({failure})"
                )))
            }
            Err(SecretsError::NotFound) => Ok(None),
            Err(err) => {
                tracing::error!(%err, "could not resolve the Forge credential");
                Err(ForgeFailure::Other(
                    "gale could not read the Forge credential.".into(),
                ))
            }
        }
    }

    /// The owner of the Consumer's repo.
    async fn owner_of(&self, consumer: &str) -> Result<String, StoreError> {
        let name = consumer.to_owned();
        let repo = self
            .store
            .call(move |conn| {
                conn.query_row("SELECT repo FROM consumers WHERE name = ?1", [name], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
            })
            .await?
            .unwrap_or_default();
        Ok(Repo::owner_of(&repo).to_owned())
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
        let tip_now = tip.clone();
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
            if let Some(tip) = &tip_now {
                self.prepares.request(name, tip);
            }
            self.publish(name).await?;
        }
        Ok(())
    }

    /// Publishes the Consumer's current snapshot.
    pub async fn publish(&self, name: &str) -> Result<Snapshot, ConsumersError> {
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
         k.default_branch, k.tip, c.paused, c.unhealthy \
         FROM consumers c LEFT JOIN clones k ON k.consumer = c.name AND k.host = ?1 {tail}"
    )
}

/// The Consumer's row, without its revisions or conditions, and its tip.
fn from_row(row: &Row<'_>) -> rusqlite::Result<(Snapshot, Option<String>)> {
    let host: Option<String> = row.get(4)?;
    let state = CloneState::parse(&row.get::<_, Option<String>>(5)?.unwrap_or_default());
    let clone = CloneView {
        host: host.unwrap_or_else(|| crate::host::LOCAL.to_owned()),
        state,
        reason: row.get(6)?,
        default_branch: row.get(7)?,
        tip: row.get(8)?,
    };
    let tip = clone.tip.clone();
    Ok((
        Snapshot {
            name: row.get(0)?,
            repo: row.get(1)?,
            added_at: row.get(2)?,
            cap: row.get(3)?,
            paused: row.get(9)?,
            unhealthy: row.get::<_, Option<String>>(10)?.is_some(),
            unhealthy_reason: row.get(10)?,
            clone,
            prepared: None,
            prepare: None,
            conditions: Vec::new(),
            secret_names: Vec::new(),
        },
        tip,
    ))
}

fn prepared_view(p: PreparedRevision, overhead: u64) -> PreparedView {
    let limit = p.memory_limit_bytes.unwrap_or(ASSUMED_MEMORY_LIMIT);
    PreparedView {
        sha: p.sha,
        release: p.release,
        untested: p.untested,
        spindrift_rev: p.spindrift_rev,
        memory_limit_bytes: limit,
        memory_limit_assumed: p.memory_limit_bytes.is_none(),
        footprint_bytes: limit.saturating_add(overhead),
        driver: p.driver,
        runtime: p.runtime,
        nix_in_box: p.nix_in_box,
        labels: p.labels,
        image_tag: p.image_tag,
        generation: p.generation,
        prepared_at: p.prepared_at,
    }
}

/// The first 12 hex of a commit.
/// The Consumer's conditions, most important first.
fn conditions(s: &Snapshot) -> Vec<Condition> {
    let clone = &s.clone;
    let mut out = Vec::new();
    match clone.state {
        CloneState::Cloning => out.push(Condition {
            code: "cloning",
            sentence: format!("gale is cloning {}.", s.repo),
        }),
        CloneState::Failed => out.push(Condition {
            code: "add_failed",
            sentence: format!(
                "Adding it failed: {}",
                clone.reason.as_deref().unwrap_or("gale does not know why.")
            ),
        }),
        CloneState::Cloned => {}
    }
    let reason = |p: &PrepareView| p.reason.clone().unwrap_or_default();
    match (&s.prepared, &s.prepare) {
        (None, Some(p)) if p.state == Phase::Failed => out.push(Condition {
            code: "add_failed",
            sentence: format!(
                "Adding it failed: the Prepare of {} failed. {}",
                short(&p.sha),
                reason(p)
            ),
        }),
        (None, Some(p)) => out.push(Condition {
            code: "preparing",
            sentence: format!(
                "Waiting for its first Prepared revision: gale is Preparing {} ({}).{}",
                short(&p.sha),
                phase_words(p),
                retry_note(p)
            ),
        }),
        (Some(r), Some(p)) if p.state == Phase::Failed => out.push(Condition {
            code: "tip_failed",
            sentence: format!(
                "The tip {} failed Prepare: {} Runs use {}, the newest Prepared revision.",
                short(&p.sha),
                reason(p),
                short(&r.sha)
            ),
        }),
        (Some(r), Some(p)) => out.push(Condition {
            code: "preparing_tip",
            sentence: format!(
                "gale is Preparing the tip {} ({}); Runs use {} until it is Prepared.{}",
                short(&p.sha),
                phase_words(p),
                short(&r.sha),
                retry_note(p)
            ),
        }),
        _ => {}
    }
    if let Some(why) = &s.unhealthy_reason {
        out.push(Condition {
            code: "unhealthy",
            sentence: format!(
                "Unhealthy: {why} gale launches nothing for it until you fix it and Resume it."
            ),
        });
    }
    if s.paused {
        out.push(Condition {
            code: "paused",
            sentence: "Paused: gale launches nothing for it until you Resume it.".into(),
        });
    }
    if let Some(r) = s.prepared.as_ref().filter(|r| r.untested) {
        out.push(Condition {
            code: "untested_spindrift",
            sentence: format!(
                "Untested spindrift: {} is newer than {}, the newest release gale was tested with.",
                r.release, TESTED
            ),
        });
    }
    out
}

fn phase_words(p: &PrepareView) -> &'static str {
    match p.state {
        Phase::Queued => "queued",
        Phase::Evaluating => "evaluating",
        Phase::Building => "building",
        Phase::Retrying => "waiting to retry",
        Phase::Failed => "failed",
    }
}

fn retry_note(p: &PrepareView) -> String {
    match (&p.reason, p.attempts) {
        (Some(reason), n) if n > 0 => {
            format!(" Attempt {n} of {} failed: {reason}", prepare::ATTEMPTS)
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod repo_tests {
    use super::Repo;

    #[test]
    fn a_stored_repo_splits_into_owner_and_name() {
        assert_eq!(Repo::split("acme/api"), ("acme", "api"));
        assert_eq!(Repo::owner_of("acme/api"), "acme");
        assert_eq!(Repo::split("odd"), ("odd", ""));
    }
}
