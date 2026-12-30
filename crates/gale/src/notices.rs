//! Notices (R-NOT-1): what gale decided the Operator should know about, a
//! Run ending or something that now needs them. Kept forever in SQLite;
//! the ~50 most recent are the `notices` snapshot on the state stream, from
//! which the web app raises browser notifications (R-NOT-3).
//!
//! Two sources raise them:
//!
//! - **Run endings**, from [`Runs::changes`]: one `ending` per ending, except
//!   a Declined Run and one the Operator's Stop, Cancel or Force kill ended.
//!   An ending that puts its issue under Needs attention also raises a
//!   `problem`, from the issue's Queue row (below). A failed automatic
//!   recover leaves its issue a `recover` row: gale is still recovering it,
//!   and says so with a `problem` when it stops (the Queue's `failed` item).
//! - **Problems that hold**, read off the published snapshots (`consumer`,
//!   `queue`, `status`, `forge`): each snapshot says which problems hold now
//!   in its scope ([`triggers`]). A problem raises a Notice when it begins, is
//!   remembered in `notice_holds` while it holds, and can raise another only
//!   after it clears. The Operator's own Actions are not triggers.
//!
//! Some of what shows a problem is only known in memory (Unreachable,
//! Secrets unavailable, Stranded, the Linux builder) and is unknown for a
//! while after a restart. So a problem held before this start is not
//! cleared during the first [`GRACE`]; at its end every snapshot is read
//! again, and what still does not show then is cleared.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;
use tokio::time::Instant;

use crate::events::{Events, Item, Kind};
use crate::runs::{Run, RunState, Runs};
use crate::store::{Store, StoreError};

/// How many Notices the `notices` snapshot holds.
pub const RECENT: u32 = 50;

/// The most one `GET /api/notices` returns.
pub const MAX_PAGE: u32 = 500;

/// How long after a start a problem held before it is not cleared.
pub const GRACE: Duration = Duration::from_secs(10 * 60);

/// The statuses of the Needs attention group (R-WEB-3).
pub const ATTENTION: &[&str] = &[
    "stranded",
    "startup_failed",
    "startup-failed",
    "failed",
    "ambiguous",
    "recoverable",
    "lost",
];

/// How urgent a Notice is: a `problem` waits for the Operator, an `ending`
/// is news.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Problem,
    Ending,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Problem => "problem",
            Level::Ending => "ending",
        }
    }

    fn parse(text: &str) -> Level {
        match text {
            "ending" => Level::Ending,
            _ => Level::Problem,
        }
    }
}

/// One Notice.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notice {
    pub id: i64,
    pub level: Level,
    /// The panel it is about, as a URL hash without `#`: `issue=api/4`,
    /// `issue=api/4&run=<id>`, `consumer=api`, `capacity`,
    /// `settings=forges&forge=github`.
    pub subject: String,
    /// What happened, as a sentence.
    pub text: String,
    /// When, RFC 3339 with milliseconds, UTC.
    pub at: String,
}

/// The `notices` snapshot.
#[derive(Debug, Serialize)]
pub struct Snapshot {
    /// Newest first.
    pub notices: Vec<Notice>,
}

/// A problem that holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    /// Names the problem; the same problem has the same key while it holds.
    pub key: String,
    pub subject: String,
    pub text: String,
}

/// The Notices. Cheap to clone.
#[derive(Clone)]
pub struct Notices {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    events: Events,
    /// Problems held before this start, not cleared until the grace ends.
    boot_held: Mutex<HashSet<String>>,
    grace_until: Instant,
    /// When this gale started, RFC 3339: catching up looks at Runs that
    /// ended since.
    started_at: String,
}

impl Notices {
    /// Loads what was held before this start.
    pub async fn new(store: Store, events: Events, grace: Duration) -> Result<Notices, StoreError> {
        let held: HashSet<String> = store
            .call(|conn| {
                conn.prepare("SELECT key FROM notice_holds")?
                    .query_map([], |r| r.get(0))?
                    .collect()
            })
            .await?;
        Ok(Notices {
            inner: Arc::new(Inner {
                store,
                events,
                boot_held: Mutex::new(held),
                grace_until: Instant::now() + grace,
                started_at: crate::github::rfc3339(unix_now() - 1),
            }),
        })
    }

    /// The `limit` most recent Notices, newest first.
    pub async fn recent(&self, limit: u32) -> Result<Vec<Notice>, StoreError> {
        self.inner
            .store
            .call(move |conn| {
                conn.prepare(
                    "SELECT id, level, subject, text, at FROM notices ORDER BY id DESC LIMIT ?1",
                )?
                .query_map([limit], |r| {
                    Ok(Notice {
                        id: r.get(0)?,
                        level: Level::parse(&r.get::<_, String>(1)?),
                        subject: r.get(2)?,
                        text: r.get(3)?,
                        at: r.get(4)?,
                    })
                })?
                .collect()
            })
            .await
    }

    /// Publishes the `notices` snapshot.
    pub async fn publish(&self) -> Result<(), StoreError> {
        let notices = self.recent(RECENT).await?;
        self.inner
            .events
            .publish(Kind::Notices, "", &Snapshot { notices });
        Ok(())
    }

    /// Sets the problems that hold now in `scope`: raises a `problem` for
    /// each that was not held, and forgets the held ones that cleared.
    /// Returns the new Notices.
    pub async fn hold(&self, scope: &str, now: Vec<Trigger>) -> Result<Vec<Notice>, StoreError> {
        let keep: HashSet<String> = if Instant::now() < self.inner.grace_until {
            self.inner.boot_held.lock().unwrap().clone()
        } else {
            HashSet::new()
        };
        let scope = scope.to_owned();
        let raised = self
            .inner
            .store
            .call(move |conn| {
                let tx = conn.transaction()?;
                let held: HashSet<String> = tx
                    .prepare("SELECT key FROM notice_holds WHERE scope = ?1")?
                    .query_map([&scope], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let showing: HashSet<&str> = now.iter().map(|t| t.key.as_str()).collect();
                for key in held.iter().filter(|k| !showing.contains(k.as_str())) {
                    if !keep.contains(key) {
                        tx.execute("DELETE FROM notice_holds WHERE key = ?1", [key])?;
                    }
                }
                let mut raised = Vec::new();
                for t in now.into_iter().filter(|t| !held.contains(&t.key)) {
                    let added = tx.execute(
                        "INSERT OR IGNORE INTO notice_holds (key, scope) VALUES (?1, ?2)",
                        params![t.key, scope],
                    )?;
                    if added == 1 {
                        raised.push(insert(&tx, Level::Problem, &t.key, &t.subject, &t.text)?);
                    } else {
                        // Held by a scope that used to show it: it is ours now.
                        tx.execute(
                            "UPDATE notice_holds SET scope = ?2 WHERE key = ?1",
                            params![t.key, scope],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(raised)
            })
            .await?;
        if !raised.is_empty() {
            self.publish().await?;
        }
        Ok(raised)
    }

    /// Raises the Notice for a Run that ended, if it gets one.
    pub async fn ended(&self, run: &Run, by_operator: bool) -> Result<Option<Notice>, StoreError> {
        let Some((level, text)) = ending(run, by_operator) else {
            return Ok(None);
        };
        let key = format!("run:{}", run.id);
        let subject = format!("issue={}/{}&run={}", run.consumer, run.issue, run.id);
        let notice = self
            .inner
            .store
            .call(move |conn| {
                let tx = conn.transaction()?;
                let seen = tx
                    .query_row("SELECT 1 FROM notices WHERE key = ?1", [&key], |_| Ok(()))
                    .optional()?
                    .is_some();
                let notice = match seen {
                    true => None,
                    false => Some(insert(&tx, level, &key, &subject, &text)?),
                };
                tx.commit()?;
                Ok(notice)
            })
            .await?;
        if notice.is_some() {
            self.publish().await?;
        }
        Ok(notice)
    }

    /// Raises the ending Notice of every Run that ended since this gale
    /// started and has none yet (R-NOT-1: one per ending), as after the
    /// watcher fell behind the Run changes. An ending the Operator caused
    /// is told by their Stop, Cancel or Force kill Action.
    pub async fn catch_up(&self, runs: &Runs) -> Result<(), StoreError> {
        for run in runs.ended_since(&self.inner.started_at).await? {
            let id = run.id.clone();
            let by_operator = self
                .inner
                .store
                .call(move |conn| {
                    conn.query_row(
                        "SELECT 1 FROM actions WHERE run = ?1 \
                         AND what IN ('stop', 'cancel', 'force_kill')",
                        [id],
                        |_| Ok(()),
                    )
                    .optional()
                })
                .await?
                .is_some();
            self.ended(&run, by_operator).await?;
        }
        Ok(())
    }

    /// Publishes the snapshot and follows Run endings and every snapshot
    /// on the state stream. Call before anything publishes or ends a Run.
    pub async fn start(&self, runs: &Runs) -> Result<(), StoreError> {
        self.publish().await?;
        tokio::spawn(self.clone().follow_runs(runs.changes(), runs.clone()));
        let (backlog, rx) = self.inner.events.subscribe(None);
        tokio::spawn(self.clone().follow_snapshots(backlog, rx));
        Ok(())
    }

    async fn follow_runs(self, mut changes: broadcast::Receiver<crate::runs::Change>, runs: Runs) {
        loop {
            let change = match changes.recv().await {
                Ok(change) => change,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(missed = n, "missed Run changes: catching up on endings");
                    if let Err(err) = self.catch_up(&runs).await {
                        tracing::error!(%err, "could not catch up on Run endings");
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            };
            if !change.ended || change.run.is_empty() {
                continue;
            }
            let run = match runs.get(&change.run).await {
                Ok(run) => run,
                Err(err) => {
                    tracing::error!(%err, run = %change.run, "could not read an ended Run");
                    continue;
                }
            };
            if let Err(err) = self.ended(&run, change.by_operator).await {
                tracing::error!(%err, run = %run.id, "could not record a Notice");
            }
        }
    }

    async fn follow_snapshots(
        self,
        mut backlog: Vec<Item>,
        mut rx: broadcast::Receiver<Arc<crate::events::Event>>,
    ) {
        let mut graced = false;
        loop {
            for item in std::mem::take(&mut backlog) {
                if let Item::Event(e) = item {
                    self.read(&e).await;
                }
            }
            let grace = tokio::time::sleep_until(self.inner.grace_until);
            tokio::select! {
                got = rx.recv() => match got {
                    Ok(e) => self.read(&e).await,
                    // Behind: read the latest of everything again.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        (backlog, rx) = self.inner.events.subscribe(None);
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                _ = grace, if !graced => {
                    graced = true;
                    self.inner.boot_held.lock().unwrap().clear();
                    (backlog, rx) = self.inner.events.subscribe(None);
                }
            }
        }
    }

    async fn read(&self, event: &crate::events::Event) {
        let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
            return;
        };
        let Some((scope, now)) = triggers(event.kind, &event.key, &data, unix_now()) else {
            return;
        };
        if let Err(err) = self.hold(&scope, now).await {
            tracing::error!(%err, %scope, "could not record a Notice");
        }
    }
}

fn insert(
    tx: &rusqlite::Transaction<'_>,
    level: Level,
    key: &str,
    subject: &str,
    text: &str,
) -> rusqlite::Result<Notice> {
    tx.query_row(
        "INSERT INTO notices (level, subject, text, at, key) \
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?4) \
         RETURNING id, at",
        params![level.as_str(), subject, text, key],
        |r| {
            Ok(Notice {
                id: r.get(0)?,
                level,
                subject: subject.to_owned(),
                text: text.to_owned(),
                at: r.get(1)?,
            })
        },
    )
}

/// The `ending` Notice an ended Run gets, if any: its level and text. An
/// ending that puts its issue under Needs attention also raises a
/// `problem`, from the Queue row it leaves ([`triggers`]).
pub fn ending(run: &Run, by_operator: bool) -> Option<(Level, String)> {
    if by_operator || run.state == RunState::Declined || run.state.is_live() {
        return None;
    }
    let reason = run
        .reason
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(|r| format!(" {r}"))
        .unwrap_or_default();
    let who = format!("{} #{}", run.consumer, run.issue);
    let pr = match (&run.pr_url, reason.is_empty()) {
        (Some(pr), true) => format!(" {pr}"),
        _ => String::new(),
    };
    Some((
        Level::Ending,
        format!(
            "{who} ended {}.{reason}{pr}",
            word(run.status.as_str()).to_lowercase()
        ),
    ))
}

/// A status as words.
fn word(status: &str) -> String {
    let spaced = status.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The problems a snapshot shows: its scope and the ones that hold now.
/// `None` when the snapshot says nothing about problems (or nothing yet).
pub fn triggers(kind: Kind, key: &str, data: &Value, now: i64) -> Option<(String, Vec<Trigger>)> {
    let removed = data["removed"] == true;
    match kind {
        Kind::Consumer => {
            let scope = format!("consumer:{key}");
            if removed {
                return Some((scope, Vec::new()));
            }
            Some((scope, consumer_triggers(key, data)))
        }
        Kind::Queue => {
            let scope = format!("queue:{key}");
            if removed {
                return Some((scope, Vec::new()));
            }
            // Not polled yet (as after a restart): nothing known.
            data["polled_at"].as_str()?;
            Some((scope, queue_triggers(key, data)))
        }
        Kind::Status => Some(("status".to_owned(), status_triggers(data))),
        Kind::Forge => Some((format!("forge:{key}"), forge_triggers(key, data, now))),
        _ => None,
    }
}

/// The Consumer conditions that stop its work and are not the Operator's
/// doing (R-NOT-1).
const CONSUMER_PROBLEMS: &[&str] = &["unhealthy", "secrets_unavailable", "unreachable"];

fn consumer_triggers(name: &str, data: &Value) -> Vec<Trigger> {
    let subject = format!("consumer={name}");
    let mut out: Vec<Trigger> = conditions(data)
        .filter(|(code, _)| CONSUMER_PROBLEMS.contains(code))
        .map(|(code, sentence)| Trigger {
            key: format!("consumer:{name}:{code}"),
            subject: subject.clone(),
            text: format!("{name}: {sentence}"),
        })
        .collect();
    let prepare = &data["prepare"];
    if prepare["state"] == "failed" {
        let sha = prepare["sha"].as_str().unwrap_or_default();
        let short = crate::revision::short(sha);
        let reason = prepare["reason"]
            .as_str()
            .map(|r| format!(": {r}"))
            .unwrap_or_else(|| ".".to_owned());
        out.push(Trigger {
            key: format!("consumer:{name}:prepare:{sha}"),
            subject,
            text: format!("{name}: gale could not Prepare {short}{reason}"),
        });
    }
    out
}

fn queue_triggers(consumer: &str, data: &Value) -> Vec<Trigger> {
    data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let status = item["status"].as_str()?;
            if !ATTENTION.contains(&status) {
                return None;
            }
            let n = item["number"].as_u64()?;
            let reason = item["reason"].as_str().unwrap_or_default();
            Some(Trigger {
                key: format!("issue:{consumer}/{n}:{status}"),
                subject: format!("issue={consumer}/{n}"),
                text: format!(
                    "{consumer} #{n} needs attention: {}. {reason}",
                    word(status)
                )
                .trim_end()
                .to_owned(),
            })
        })
        .collect()
}

fn forge_triggers(forge: &str, data: &Value, now: i64) -> Vec<Trigger> {
    // A credential nothing uses is no problem (R-NOT-1).
    if data["consumers"].as_u64().unwrap_or(0) == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let subject = format!("settings=forges&forge={forge}");
    let credential = &data["credential"];
    if let Some(warning) = credential["warning"].as_str() {
        let expired = credential["expires_at"]
            .as_str()
            .and_then(crate::github::parse_rfc3339)
            .is_some_and(|at| at <= now);
        let state = if expired { "expired" } else { "expiring" };
        out.push(Trigger {
            // GitHub's keys predate other Forges, and installs hold them.
            key: match forge {
                "github" => format!("credential:{state}"),
                _ => format!("forge:{forge}:credential:{state}"),
            },
            subject: subject.clone(),
            text: warning.to_owned(),
        });
    }
    // A Token the Forge turned away: gale stopped (expired or revoked).
    if credential["status"] == "failed"
        && credential["reason"]
            .as_str()
            .is_some_and(|r| r.contains("rejected"))
    {
        out.push(Trigger {
            key: format!("forge:{forge}:credential:rejected"),
            subject,
            text: format!(
                "The gale credential stopped working: {}",
                credential["reason"].as_str().unwrap_or_default()
            ),
        });
    }
    out
}

fn status_triggers(data: &Value) -> Vec<Trigger> {
    let mut out = Vec::new();
    for host in data["hosts"].as_array().into_iter().flatten() {
        let name = host["name"].as_str().unwrap_or("local");
        for (code, sentence) in conditions(host) {
            if code == "no_linux_builder" {
                out.push(Trigger {
                    key: format!("host:{name}:{code}"),
                    subject: "capacity".into(),
                    text: sentence.to_owned(),
                });
            }
        }
    }
    out
}

fn conditions(data: &Value) -> impl Iterator<Item = (&str, &str)> {
    data["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["code"].as_str()?, c["sentence"].as_str().unwrap_or(""))))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn keys(kind: Kind, key: &str, data: Value, now: i64) -> Vec<String> {
        triggers(kind, key, &data, now)
            .unwrap()
            .1
            .into_iter()
            .map(|t| t.key)
            .collect()
    }

    #[test]
    fn a_consumer_shows_its_problems_but_not_the_operators_pause() {
        let data = json!({
            "name": "api",
            "conditions": [
                {"code": "unreachable", "sentence": "GitHub cannot find acme/api."},
                {"code": "secrets_unavailable", "sentence": "GH_TOKEN did not resolve."},
                {"code": "paused", "sentence": "Paused."},
                {"code": "tip_failed", "sentence": "The tip failed."}
            ],
            "prepare": {"sha": "abcdef0123", "state": "failed", "reason": "below the floor"}
        });
        let t = triggers(Kind::Consumer, "api", &data, 0).unwrap();
        assert_eq!(t.0, "consumer:api");
        let k: Vec<_> = t.1.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(
            k,
            [
                "consumer:api:unreachable",
                "consumer:api:secrets_unavailable",
                "consumer:api:prepare:abcdef0123"
            ]
        );
        assert_eq!(
            t.1[2].text,
            "api: gale could not Prepare abcdef0123: below the floor"
        );
        assert!(t.1.iter().all(|t| t.subject == "consumer=api"));
        let removed = json!({"name": "api", "removed": true});
        assert_eq!(
            keys(Kind::Consumer, "api", removed, 0),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_queue_says_nothing_before_its_first_poll() {
        let item = json!({"number": 7, "status": "stranded", "reason": "Nobody holds it."});
        let unpolled = json!({"consumer": "api", "polled_at": null, "items": [item]});
        assert!(triggers(Kind::Queue, "api", &unpolled, 0).is_none());
        let polled = json!({"consumer": "api", "polled_at": "x", "items": [
            item, {"number": 8, "status": "eligible", "reason": ""}
        ]});
        assert_eq!(
            keys(Kind::Queue, "api", polled, 0),
            ["issue:api/7:stranded"]
        );
    }

    #[test]
    fn the_credential_expiring_and_expired_are_different_problems() {
        let at = "2026-12-28T00:00:00Z";
        let at_unix = crate::github::parse_rfc3339(at).unwrap();
        let forge = json!({
            "name": "github",
            "consumers": 1,
            "credential": {"status": "ok", "expires_at": at, "warning": "Soon."}
        });
        let status = json!({
            "hosts": [{"name": "local", "conditions": [
                {"code": "no_linux_builder", "sentence": "No Linux builder."},
                {"code": "paused", "sentence": "Paused."}
            ]}]
        });
        assert_eq!(
            keys(Kind::Forge, "github", forge.clone(), at_unix - 1),
            ["credential:expiring"]
        );
        assert_eq!(
            keys(Kind::Forge, "github", forge.clone(), at_unix),
            ["credential:expired"]
        );
        assert_eq!(
            keys(Kind::Forge, "other", forge, at_unix),
            ["forge:other:credential:expired"]
        );
        assert_eq!(
            keys(Kind::Status, "", status, at_unix),
            ["host:local:no_linux_builder"]
        );
        let rejected = json!({"consumers": 1, "credential": {
            "status": "failed", "reason": "GitHub rejected the token (401)"
        }});
        let mut unused = rejected.clone();
        unused["consumers"] = json!(0);
        unused["credential"]["warning"] = json!("Soon.");
        assert_eq!(keys(Kind::Forge, "github", unused, 0), Vec::<String>::new());
        assert_eq!(
            keys(Kind::Forge, "github", rejected.clone(), 0),
            ["forge:github:credential:rejected"]
        );
        assert_eq!(
            keys(Kind::Forge, "other", rejected, 0),
            ["forge:other:credential:rejected"]
        );
        let missing =
            json!({"consumers": 1, "credential": {"status": "failed", "reason": "exit 1"}});
        assert_eq!(
            keys(Kind::Forge, "github", missing, 0),
            Vec::<String>::new()
        );
    }

    /// An install upgrades while holding a credential problem under the
    /// `status` scope.
    #[tokio::test]
    async fn a_held_problem_moving_scope_is_not_raised_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("gale.db")).await.unwrap();
        let notices = Notices::new(store, Events::new(), Duration::ZERO)
            .await
            .unwrap();
        let t = Trigger {
            key: "credential:expiring".into(),
            subject: "settings=github".into(),
            text: "Soon.".into(),
        };
        let held = vec![t.clone()];
        assert_eq!(notices.hold("status", held.clone()).await.unwrap().len(), 1);
        assert_eq!(
            notices.hold("forge:github", held.clone()).await.unwrap(),
            []
        );
        // The `status` snapshot no longer shows it.
        assert_eq!(notices.hold("status", Vec::new()).await.unwrap(), []);
        assert_eq!(notices.hold("forge:github", held).await.unwrap(), []);
    }
}
