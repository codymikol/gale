//! **Secrets** (R-SEC-1 to R-SEC-4, ADR 0005).
//!
//! A Secret is a spindrift secret name (`GH_TOKEN`, `ANTHROPIC_API_KEY`…)
//! set for a [`Scope`]: gale-wide, for one Forge (its token name only), or
//! for one Consumer, whose entry wins. Each entry is
//! a **Command**, stored in SQLite with the rest of the config, or a
//! **Value**, kept only in a `0600` file under `<data-dir>/secrets/`.
//!
//! [`Secrets`] owns the entries and resolves them. A resolved value is cached
//! in memory with no expiry and dropped on restart, on edit, delete, Test or
//! Refresh, or when a caller [`Secrets::forget`]s it (a Run ending in what
//! looks like an auth failure).
//!
//! Nothing that leaves this module carries a value or a command's output
//! (R-SEC-4, NF-4): [`Entry`] and [`Snapshot`] hold names, Commands, times
//! and a gale-written [`Health`] reason; the only way to a value is
//! [`Secret::expose`] on what [`Secrets::resolve`] returns.

use std::collections::HashMap;
use std::fmt;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use tokio::sync::watch;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::events::{Events, Kind};
use crate::spindrift::FORGE_SECRET;
use crate::store::{Store, StoreError};

/// How long a Command may run before gale gives up on it.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// The one Forge so far.
pub const GITHUB_FORGE: &str = "github";

/// "the GitHub Forge's", or "the codeberg Forge's" for any other.
pub(crate) fn forge_possessive(name: &str) -> String {
    let name = if name == GITHUB_FORGE { "GitHub" } else { name };
    format!("the {name} Forge's")
}

const FORGEJO_SECRET: &str = "FORGEJO_TOKEN";

/// Whose Secrets these are.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The gale-wide entries.
    Gale,
    /// One Forge's entries: only its token name.
    Forge(String),
    /// One Consumer's own entries, which win over all others.
    Consumer(String),
}

impl Scope {
    /// The built-in GitHub Forge.
    pub fn github() -> Scope {
        Scope::Forge(GITHUB_FORGE.to_owned())
    }

    /// The scope's key: in SQLite, as the `secrets` snapshot's `scope`, and
    /// as its key on the state stream. `gale`, `forge:<name>` or
    /// `consumer:<name>`.
    pub fn key(&self) -> String {
        match self {
            Scope::Gale => "gale".to_owned(),
            Scope::Forge(name) => format!("forge:{name}"),
            Scope::Consumer(name) => format!("consumer:{name}"),
        }
    }

    /// The directory under `<data-dir>/secrets/` that holds its Values.
    fn dir(&self, root: &Path) -> PathBuf {
        match self {
            Scope::Gale => root.join("gale"),
            Scope::Forge(name) => root.join("forges").join(name),
            Scope::Consumer(name) => root.join("consumers").join(name),
        }
    }

    /// "the gale-wide Secret" / "api's Secret", for Action sentences.
    fn phrase(&self) -> String {
        match self {
            Scope::Gale => "the gale-wide Secret".to_owned(),
            Scope::Forge(name) => format!("{} Secret", forge_possessive(name)),
            Scope::Consumer(name) => format!("{name}'s Secret"),
        }
    }

    fn consumer(&self) -> Option<String> {
        match self {
            Scope::Gale | Scope::Forge(_) => None,
            Scope::Consumer(name) => Some(name.clone()),
        }
    }
}

/// A valid Secret name: an environment variable name, `[A-Z_][A-Z0-9_]*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Name(String);

impl Name {
    pub fn parse(name: &str) -> Option<Name> {
        let mut chars = name.chars();
        let first = chars.next()?;
        let ok = name.len() <= 128
            && (first.is_ascii_uppercase() || first == '_')
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        ok.then(|| Name(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A resolved Secret value. It never prints, serialises or logs itself;
/// [`Secret::expose`] is the one way to the text, for a child's environment.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// What to set an entry to.
#[derive(Debug, Clone)]
pub enum NewSecret {
    Command(String),
    Value(Secret),
}

/// How an entry last resolved, as far as this gale has seen since it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// Not resolved since gale started or since it last changed.
    Untested,
    Ok,
    Failed,
}

/// Why a Secret failed to resolve, in words gale wrote itself (`exit 1`,
/// `timed out`, `empty output`…). Never a command's output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Failure(String);

impl Failure {
    pub(crate) fn new(reason: impl Into<String>) -> Failure {
        Failure(reason.into())
    }

    pub fn reason(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What kind of entry it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Command,
    Value,
}

/// One entry as the API and the state stream show it: never its value.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub name: Name,
    pub kind: EntryKind,
    /// The Command, for a Command entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// When the Value was set (RFC 3339 UTC), for a Value entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_set_at: Option<String>,
    pub status: Health,
    /// Why it failed, when `status` is `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Failure>,
    /// Set on a gale-wide forge token, which only Remove works on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_used: Option<&'static str>,
}

/// The `secrets` snapshot of one scope (R-API-1), and `GET /api/secrets`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub scope: String,
    /// Sorted by name.
    pub entries: Vec<Entry>,
}

/// What [`Secrets::resolve_for`] found: the scope whose entry applied, and
/// how it resolved.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub scope: Scope,
    pub value: Result<Secret, Failure>,
}

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error("no such Secret")]
    NotFound,
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("could not write a Value file: {0}")]
    Io(#[from] std::io::Error),
}

type Key = (String, Name);

/// What gale knows in memory about one entry.
#[derive(Default)]
struct Memory {
    /// Bumped whenever the entry changes or is forgotten, so a resolve that
    /// raced a change does not cache a stale value.
    generation: u64,
    cached: Option<Secret>,
    health: Option<Result<(), Failure>>,
}

/// The Secrets of every scope. Cheap to clone.
#[derive(Clone)]
pub struct Secrets {
    store: Store,
    events: Events,
    root: PathBuf,
    timeout: Duration,
    /// The `PATH` Commands run with.
    path: std::ffi::OsString,
    memory: Arc<Mutex<HashMap<Key, Memory>>>,
    /// Serialises changes, so a Value file and its row never disagree.
    writing: Arc<tokio::sync::Mutex<()>>,
    /// Ticks on every publish.
    changed: watch::Sender<u64>,
}

/// An entry as stored.
enum Stored {
    Command(String),
    Value,
}

impl Secrets {
    /// The Secrets kept in `store`, with Values under `root`
    /// (`<data-dir>/secrets`). Call [`Secrets::publish_all`] once the
    /// state stream should carry them.
    pub fn new(store: Store, events: Events, root: PathBuf) -> Secrets {
        Secrets {
            store,
            events,
            root,
            timeout: COMMAND_TIMEOUT,
            path: crate::capacity::service_path(),
            memory: Arc::default(),
            writing: Arc::default(),
            changed: watch::Sender::default(),
        }
    }

    /// Publishes the snapshot of every scope that has one: the gale-wide and
    /// GitHub Forge ones always, even when empty, and each Consumer's with
    /// entries.
    pub async fn publish_all(&self) -> Result<(), SecretsError> {
        self.publish(&Scope::Gale).await?;
        self.publish(&Scope::github()).await?;
        let keys: Vec<String> = self
            .store
            .call(|conn| {
                conn.prepare("SELECT DISTINCT scope FROM secrets ORDER BY scope")?
                    .query_map([], |r| r.get(0))?
                    .collect()
            })
            .await?;
        for key in keys {
            if let Some(name) = key.strip_prefix("consumer:") {
                self.publish(&Scope::Consumer(name.to_owned())).await?;
            }
        }
        Ok(())
    }

    /// The Consumer's value of `name` (R-SEC-1): its own entry when it has
    /// one, which wins even when it fails, else the GitHub Forge's, else the
    /// gale-wide entry, which never serves a forge token.
    /// `Err(SecretsError::NotFound)` when there is none.
    pub async fn resolve_for(&self, consumer: &str, name: &Name) -> Result<Resolved, SecretsError> {
        for scope in precedence(consumer, name) {
            match self.resolve(&scope, name).await {
                Ok(value) => return Ok(Resolved { scope, value }),
                Err(SecretsError::NotFound) => continue,
                Err(err) => return Err(err),
            }
        }
        Err(SecretsError::NotFound)
    }

    /// The scope [`Secrets::resolve_for`] would take `name` from, if any has
    /// an entry. Reads the store only: never runs a Command.
    pub async fn nearest(
        &self,
        consumer: &str,
        name: &Name,
    ) -> Result<Option<Scope>, SecretsError> {
        for scope in precedence(consumer, name) {
            if self.stored(&scope, name).await?.is_some() {
                return Ok(Some(scope));
            }
        }
        Ok(None)
    }

    /// The same Secrets with another Command timeout (for tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Secrets {
        self.timeout = timeout;
        self
    }

    /// The same Secrets running Commands with `path` as their `PATH`.
    pub fn with_command_path(mut self, path: std::ffi::OsString) -> Secrets {
        self.path = path;
        self
    }

    /// The entries of `scope`, as the API shows them.
    pub async fn snapshot(&self, scope: &Scope) -> Result<Snapshot, SecretsError> {
        let key = scope.key();
        let rows = self
            .store
            .call({
                let key = key.clone();
                move |conn| {
                    conn.prepare_cached(
                        "SELECT name, command, value_set_at FROM secrets \
                         WHERE scope = ?1 ORDER BY name",
                    )?
                    .query_map([key], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                }
            })
            .await?;
        let memory = self.memory.lock().unwrap();
        let entries = rows
            .into_iter()
            .filter_map(|(name, command, set_at)| {
                let name = Name::parse(&name)?;
                let health = memory
                    .get(&(key.clone(), name.clone()))
                    .and_then(|m| m.health.clone());
                let (status, reason) = match health {
                    None => (Health::Untested, None),
                    Some(Ok(())) => (Health::Ok, None),
                    Some(Err(f)) => (Health::Failed, Some(f)),
                };
                Some(Entry {
                    kind: if command.is_some() {
                        EntryKind::Command
                    } else {
                        EntryKind::Value
                    },
                    not_used: (*scope == Scope::Gale && is_forge_token(&name))
                        .then_some("Not used: a forge token lives on its Forge"),
                    name,
                    command,
                    value_set_at: set_at,
                    status,
                    reason,
                })
            })
            .collect();
        Ok(Snapshot {
            scope: key,
            entries,
        })
    }

    /// One entry of `scope`.
    pub async fn entry(&self, scope: &Scope, name: &Name) -> Result<Entry, SecretsError> {
        self.snapshot(scope)
            .await?
            .entries
            .into_iter()
            .find(|e| &e.name == name)
            .ok_or(SecretsError::NotFound)
    }

    /// Adds or replaces an entry, and records it as an Action by `actor`.
    pub async fn set(
        &self,
        scope: &Scope,
        name: &Name,
        new: NewSecret,
        actor: Actor,
    ) -> Result<Entry, SecretsError> {
        if let Some(why) = refusal(scope, name) {
            return Err(SecretsError::Refused(why));
        }
        let _writing = self.writing.lock().await;
        let existed = self.stored(scope, name).await?.is_some();
        let file = self.value_path(scope, name);
        let detail = match new {
            NewSecret::Command(command) => {
                let detail = format!(
                    "{} {} {name} as the Command `{command}`.",
                    if existed { "Changed" } else { "Added" },
                    scope.phrase()
                );
                self.write_row(scope, name, Some(command), None).await?;
                remove_if_present(&file)?;
                detail
            }
            NewSecret::Value(value) => {
                write_value(&file, &value)?;
                let set_at = now(&self.store).await?;
                self.write_row(scope, name, None, Some(set_at)).await?;
                format!(
                    "{} {} {name} as a new Value.",
                    if existed { "Replaced" } else { "Added" },
                    scope.phrase()
                )
            }
        };
        self.forget(scope, name);
        if let Some(m) = self
            .memory
            .lock()
            .unwrap()
            .get_mut(&(scope.key(), name.clone()))
        {
            m.health = None;
        }
        self.record(scope, "secret_set", detail, actor).await?;
        self.publish(scope).await?;
        self.entry(scope, name).await
    }

    /// Deletes an entry and its Value file, and records it as an Action.
    pub async fn delete(
        &self,
        scope: &Scope,
        name: &Name,
        actor: Actor,
    ) -> Result<(), SecretsError> {
        let _writing = self.writing.lock().await;
        if self.stored(scope, name).await?.is_none() {
            return Err(SecretsError::NotFound);
        }
        let key = scope.key();
        let n = name.as_str().to_owned();
        self.store
            .call(move |conn| {
                conn.execute(
                    "DELETE FROM secrets WHERE scope = ?1 AND name = ?2",
                    params![key, n],
                )
            })
            .await?;
        remove_if_present(&self.value_path(scope, name))?;
        self.forget(scope, name);
        if let Some(m) = self
            .memory
            .lock()
            .unwrap()
            .get_mut(&(scope.key(), name.clone()))
        {
            m.health = None;
        }
        self.record(
            scope,
            "secret_delete",
            format!("Deleted {} {name}.", scope.phrase()),
            actor,
        )
        .await?;
        self.publish(scope).await?;
        Ok(())
    }

    /// Deletes every entry of `scope` and its Values, as when its Consumer
    /// is removed (R-CON-7). Records no Action of its own: the removal is
    /// the Action. The stream gets a `{"scope", "removed": true}` tombstone.
    pub async fn remove_scope(&self, scope: &Scope) -> Result<(), SecretsError> {
        let _writing = self.writing.lock().await;
        let key = scope.key();
        self.store
            .call({
                let key = key.clone();
                move |conn| conn.execute("DELETE FROM secrets WHERE scope = ?1", [key])
            })
            .await?;
        match std::fs::remove_dir_all(scope.dir(&self.root)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        self.memory.lock().unwrap().retain(|(k, _), _| k != &key);
        self.events.remove(
            Kind::Secrets,
            &key,
            &serde_json::json!({ "scope": key, "removed": true }),
        );
        Ok(())
    }

    /// Test: drops the cached value, resolves the entry afresh and records
    /// the outcome as an Action. The entry's `status` says how it went.
    pub async fn test(
        &self,
        scope: &Scope,
        name: &Name,
        actor: Actor,
    ) -> Result<Entry, SecretsError> {
        self.re_resolve(scope, name, actor, "secret_test", "Tested")
            .await
    }

    /// Refresh: like Test, for a value the Operator knows has rotated.
    pub async fn refresh(
        &self,
        scope: &Scope,
        name: &Name,
        actor: Actor,
    ) -> Result<Entry, SecretsError> {
        self.re_resolve(scope, name, actor, "secret_refresh", "Refreshed")
            .await
    }

    async fn re_resolve(
        &self,
        scope: &Scope,
        name: &Name,
        actor: Actor,
        what: &str,
        verb: &str,
    ) -> Result<Entry, SecretsError> {
        if let Some(why) = refusal(scope, name) {
            // A gale-wide forge token can only be a leftover: with none, there is nothing to refuse.
            if *scope == Scope::Gale && self.stored(scope, name).await?.is_none() {
                return Err(SecretsError::NotFound);
            }
            return Err(SecretsError::Refused(why));
        }
        self.forget(scope, name);
        let outcome = match self.resolve(scope, name).await? {
            Ok(_) => "ok".to_owned(),
            Err(f) => format!("failed ({f})"),
        };
        self.record(
            scope,
            what,
            format!("{verb} {} {name}: {outcome}.", scope.phrase()),
            actor,
        )
        .await?;
        self.entry(scope, name).await
    }

    /// The value of `scope`'s entry `name`: the cached one, or else resolved
    /// now (running its Command, or reading its Value file) and cached.
    /// `Err(SecretsError::NotFound)` when there is no such entry; `Ok(Err)`
    /// when it failed to resolve.
    pub async fn resolve(
        &self,
        scope: &Scope,
        name: &Name,
    ) -> Result<Result<Secret, Failure>, SecretsError> {
        let key = (scope.key(), name.clone());
        let generation = {
            let memory = self.memory.lock().unwrap();
            match memory.get(&key) {
                Some(Memory {
                    cached: Some(value),
                    ..
                }) => return Ok(Ok(value.clone())),
                Some(m) => m.generation,
                None => 0,
            }
        };
        let stored = self
            .stored(scope, name)
            .await?
            .ok_or(SecretsError::NotFound)?;
        let outcome = match stored {
            Stored::Command(command) => run_command(&command, self.timeout, &self.path).await,
            Stored::Value => read_value(&self.value_path(scope, name)),
        };
        if let Err(failure) = &outcome {
            tracing::warn!(scope = %key.0, name = %name, reason = %failure, "a Secret failed to resolve");
        }
        let changed = {
            let mut memory = self.memory.lock().unwrap();
            let m = memory.entry(key).or_default();
            if m.generation != generation {
                // Changed while resolving: what we have may be stale.
                return Ok(outcome);
            }
            let health = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
            m.cached = outcome.as_ref().ok().cloned();
            let changed = m.health.as_ref() != Some(&health);
            m.health = Some(health);
            changed
        };
        if changed {
            self.publish(scope).await?;
        }
        Ok(outcome)
    }

    /// The value of `scope`'s `name` if one is cached: memory only, never
    /// the store or its Command.
    pub fn cached(&self, scope: &Scope, name: &Name) -> Option<Secret> {
        let memory = self.memory.lock().unwrap();
        memory.get(&(scope.key(), name.clone()))?.cached.clone()
    }

    /// Drops the cached value of `scope`'s `name`, so the next
    /// [`Secrets::resolve`] resolves it afresh. Its status is kept.
    pub fn forget(&self, scope: &Scope, name: &Name) {
        let mut memory = self.memory.lock().unwrap();
        let m = memory.entry((scope.key(), name.clone())).or_default();
        m.generation += 1;
        m.cached = None;
    }

    /// Ticks when any scope's snapshot may have changed.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    async fn publish(&self, scope: &Scope) -> Result<(), SecretsError> {
        let snapshot = self.snapshot(scope).await?;
        self.events
            .publish(Kind::Secrets, &snapshot.scope, &snapshot);
        self.changed.send_modify(|n| *n += 1);
        Ok(())
    }

    async fn record(
        &self,
        scope: &Scope,
        what: &str,
        detail: String,
        actor: Actor,
    ) -> Result<(), SecretsError> {
        actions::record(
            &self.store,
            NewAction {
                actor,
                consumer: scope.consumer(),
                issue: None,
                run: None,
                what: what.to_owned(),
                detail,
            },
        )
        .await?;
        Ok(())
    }

    async fn stored(&self, scope: &Scope, name: &Name) -> Result<Option<Stored>, SecretsError> {
        let key = scope.key();
        let n = name.as_str().to_owned();
        let row = self
            .store
            .call(move |conn| {
                conn.query_row(
                    "SELECT command FROM secrets WHERE scope = ?1 AND name = ?2",
                    params![key, n],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })
            .await?;
        Ok(row.map(|command| match command {
            Some(c) => Stored::Command(c),
            None => Stored::Value,
        }))
    }

    async fn write_row(
        &self,
        scope: &Scope,
        name: &Name,
        command: Option<String>,
        set_at: Option<String>,
    ) -> Result<(), SecretsError> {
        let key = scope.key();
        let n = name.as_str().to_owned();
        self.store
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO secrets (scope, name, command, value_set_at) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT (scope, name) DO UPDATE SET \
                     command = excluded.command, value_set_at = excluded.value_set_at",
                    params![key, n, command, set_at],
                )
            })
            .await?;
        Ok(())
    }

    fn value_path(&self, scope: &Scope, name: &Name) -> PathBuf {
        scope.dir(&self.root).join(name.as_str())
    }
}

fn is_forge_token(name: &Name) -> bool {
    [FORGE_SECRET, FORGEJO_SECRET].contains(&name.as_str())
}

/// The scopes a Consumer's `name` may come from, nearest first.
fn precedence(consumer: &str, name: &Name) -> impl Iterator<Item = Scope> + use<> {
    let own = Scope::Consumer(consumer.to_owned());
    let gale = (!is_forge_token(name)).then_some(Scope::Gale);
    [Some(own), Some(Scope::github()), gale]
        .into_iter()
        .flatten()
}

/// Why `scope` may not hold an entry called `name` (R-SEC-1).
fn refusal(scope: &Scope, name: &Name) -> Option<String> {
    match scope {
        Scope::Forge(_) if name.as_str() != FORGE_SECRET => Some(format!(
            "The GitHub Forge holds only {FORGE_SECRET}, not {name}."
        )),
        Scope::Gale if is_forge_token(name) => Some(format!(
            "{name} is a forge token: it lives on its Forge, not gale-wide."
        )),
        _ => None,
    }
}

/// The store's clock, so timestamps match the Actions' format.
pub(crate) async fn now(store: &Store) -> Result<String, StoreError> {
    store
        .call(|conn| {
            conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
                r.get(0)
            })
        })
        .await
}

/// Writes a Value to `path` as a `0600` file, replacing any old one by
/// atomic rename. Its directories are created `0700`.
pub(crate) fn write_value(path: &Path, value: &Secret) -> std::io::Result<()> {
    let dir = path.parent().expect("a Value file has a directory");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    remove_if_present(&tmp)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(value.expose().as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

pub(crate) fn read_value(path: &Path) -> Result<Secret, Failure> {
    match std::fs::read_to_string(path) {
        Ok(v) if v.is_empty() => Err(Failure::new("empty value")),
        Ok(v) => Ok(Secret(v)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(Failure::new("value file missing"))
        }
        Err(_) => Err(Failure::new("value file unreadable")),
    }
}

pub(crate) fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The shell Commands run in, by absolute path: a service's PATH is minimal.
const SH: &str = "/bin/sh";

/// Runs a Command with `sh -c`, no stdin and stderr discarded, and takes its
/// standard output, less trailing newlines, as the value. The reason for a
/// failure is written here, never taken from the command.
pub(crate) async fn run_command(
    command: &str,
    timeout: Duration,
    path: &std::ffi::OsStr,
) -> Result<Secret, Failure> {
    let mut child = tokio::process::Command::new(SH)
        .arg("-c")
        .arg(command)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Failure::new("could not start sh"))?;
    let pid = child.id();
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let work = async {
        let mut out = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut out).await?;
        let status = child.wait().await?;
        std::io::Result::Ok((status, out))
    };
    let (status, out) = match tokio::time::timeout(timeout, work).await {
        Ok(Ok(done)) => done,
        Ok(Err(_)) => return Err(Failure::new("could not read its output")),
        Err(_) => {
            if let Some(pid) = pid {
                kill_group(pid).await;
            }
            return Err(Failure::new("timed out"));
        }
    };
    if !status.success() {
        use std::os::unix::process::ExitStatusExt;
        return Err(Failure::new(match (status.code(), status.signal()) {
            (Some(code), _) => format!("exit {code}"),
            (None, Some(signal)) => format!("killed by signal {signal}"),
            _ => "failed".to_owned(),
        }));
    }
    let text = String::from_utf8(out).map_err(|_| Failure::new("output is not text"))?;
    let value = text.trim_end_matches(['\n', '\r']);
    if value.trim().is_empty() {
        return Err(Failure::new("empty output"));
    }
    Ok(Secret(value.to_owned()))
}

/// Kills a timed-out Command's whole process group, so nothing it started
/// lingers holding the pipe.
async fn kill_group(pgid: u32) {
    // The shell's own `kill`: a service's PATH may have no kill binary.
    // No `--`: dash rejects it, and the failure goes unseen.
    let _ = tokio::process::Command::new(SH)
        .args(["-c", &format!("kill -KILL -{pgid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forge_scope_is_phrased_with_its_name() {
        let phrase = |name: &str| Scope::Forge(name.to_owned()).phrase();

        assert_eq!(phrase("codeberg"), "the codeberg Forge's Secret");
        assert_eq!(phrase(GITHUB_FORGE), "the GitHub Forge's Secret");
    }
}
