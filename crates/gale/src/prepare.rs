//! **Prepare** (R-PRE-1 to R-PRE-6, ADR 0004, ADR 0011).
//!
//! When a Consumer's tip moves (the first clone included), gale Prepares
//! that revision on the Host: it reads the spindrift release and checks it
//! against the supported range, evaluates the run input document (Footprint,
//! Driver, label names), then runs `spindrift build`. Eval always comes
//! before build, and a successful build makes the revision Prepared at once.
//!
//! One Prepare runs at a time per Host, holding the Prepare reservation
//! against Capacity. A newer tip replaces a queued or evaluating Prepare of
//! the same Consumer; a build that has started runs to the end and the newer
//! tip waits behind it. A failed attempt is retried up to 3 times with
//! backoff (unless the failure comes from the revision's own content), then
//! the revision is failed until a newer tip or **Retry prepare**.
//!
//! Before each Prepare gale checks the Host's Linux builder (R-PRE-7); while
//! the Host is No Linux builder the queue waits, spending no attempts.
//!
//! [`Prepares`] holds the queue in memory and the revisions in SQLite. It
//! announces every change on [`Prepares::changes`] as the Consumer's name.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use tokio::sync::{Notify, broadcast, oneshot};

use crate::host::{Built, Host, Inspected, PrepareFailure, PrepareSpec};
use crate::linux_builder::{Builder, LinuxBuilder};
use crate::revision::KEY as REVISION;
use crate::spindrift::{FLOOR, Labels, Release, RunInput, Support};
use crate::store::{Store, StoreError};

/// Attempts per revision: the first and 3 retries (R-PRE-4).
pub const ATTEMPTS: u32 = 4;

/// The backoff before the first retry; each later one waits 4 times longer.
pub const BACKOFF: Duration = Duration::from_secs(30);

/// Where the tip's Prepare is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Waiting for the Host's one Prepare slot.
    Queued,
    /// Reading the release and evaluating the flake; a newer tip replaces it.
    Evaluating,
    /// Running `spindrift build`; it runs to the end.
    Building,
    /// Waiting out the backoff before the next attempt.
    Retrying,
    /// Out of attempts. A newer tip or Retry prepare starts it again.
    Failed,
}

/// A Prepared revision's facts (R-STO-1).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreparedRevision {
    pub sha: String,
    /// The locked spindrift's release, `v0.39.1`.
    pub release: String,
    /// Newer than the release gale was tested with.
    pub untested: bool,
    pub spindrift_rev: String,
    /// The Box memory limit; `None` when the flake leaves it unset.
    pub memory_limit_bytes: Option<u64>,
    pub driver: String,
    pub runtime: String,
    pub nix_in_box: bool,
    pub labels: Labels,
    /// The Box image tag (OCI).
    pub image_tag: Option<String>,
    /// The bwrap generation.
    pub generation: Option<String>,
    /// On bwrap without in-Box Nix, the store paths to check before a launch.
    pub closure_paths: Vec<String>,
    /// Every knob name, stripped from a Run's environment (R-SUP-1).
    pub knobs: Vec<String>,
    pub prepared_at: String,
}

/// A revision that is not Prepared: being Prepared, or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub sha: String,
    pub failed: bool,
    /// Failed attempts so far.
    pub attempts: u32,
    /// The last failure.
    pub reason: Option<String>,
}

/// A Consumer's revisions as its snapshot needs them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Revisions {
    /// The newest Prepared revision.
    pub prepared: Option<PreparedRevision>,
    /// The tip's row, when the tip is not Prepared.
    pub tip: Option<Pending>,
}

/// Reads `consumer`'s revisions on `host`, inside a store call.
pub fn load(
    conn: &Connection,
    consumer: &str,
    host: &str,
    tip: Option<&str>,
) -> rusqlite::Result<Revisions> {
    let prepared = conn
        .prepare_cached(&format!(
            "SELECT {PREPARED_COLUMNS} \
             FROM revisions WHERE consumer = ?1 AND host = ?2 AND state = 'prepared' \
             ORDER BY prepared_at DESC LIMIT 1"
        ))?
        .query_row(params![consumer, host], prepared_from_row)
        .optional()?;
    let tip = match tip {
        Some(tip) => conn
            .prepare_cached(&format!(
                "SELECT state, attempts, reason FROM revisions \
                 WHERE {REVISION}"
            ))?
            .query_row(params![consumer, host, tip], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .optional()?
            .and_then(|(state, attempts, reason)| {
                (state != "prepared").then(|| Pending {
                    sha: tip.to_owned(),
                    failed: state == "failed",
                    attempts,
                    reason,
                })
            }),
        None => None,
    };
    Ok(Revisions { prepared, tip })
}

const PREPARED_COLUMNS: &str = "sha, release, spindrift_rev, memory_limit_bytes, driver, \
     runtime, nix_in_box, labels, image_tag, generation, closure_paths, prepared_at, knobs";

fn prepared_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PreparedRevision> {
    let release: String = row.get(1)?;
    let release = Release::parse(&release);
    let labels: String = row.get(7)?;
    let paths: Option<String> = row.get(10)?;
    let knobs: Option<String> = row.get(12)?;
    Ok(PreparedRevision {
        sha: row.get(0)?,
        release: release.map(|r| r.to_string()).unwrap_or_default(),
        untested: release.is_some_and(|r| r.support() == Support::Untested),
        spindrift_rev: row.get(2)?,
        memory_limit_bytes: row.get::<_, Option<i64>>(3)?.map(|b| b as u64),
        driver: row.get(4)?,
        runtime: row.get(5)?,
        nix_in_box: row.get(6)?,
        labels: serde_json::from_str(&labels).map_err(json_err)?,
        image_tag: row.get(8)?,
        generation: row.get(9)?,
        closure_paths: match paths {
            Some(p) => serde_json::from_str(&p).map_err(json_err)?,
            None => Vec::new(),
        },
        prepared_at: row.get(11)?,
        knobs: match knobs {
            Some(k) => serde_json::from_str(&k).map_err(json_err)?,
            None => Vec::new(),
        },
    })
}

/// `consumer`'s revision `sha` on `host`, if it is Prepared, inside a
/// store call.
pub fn load_prepared(
    conn: &Connection,
    consumer: &str,
    host: &str,
    sha: &str,
) -> rusqlite::Result<Option<PreparedRevision>> {
    conn.prepare_cached(&format!(
        "SELECT {PREPARED_COLUMNS} FROM revisions \
         WHERE {REVISION} AND state = 'prepared'"
    ))?
    .query_row(params![consumer, host, sha], prepared_from_row)
    .optional()
}

fn json_err(e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
}

/// Deletes every revision of `consumer`, inside a store call.
pub fn delete(conn: &Connection, consumer: &str) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM revisions WHERE consumer = ?1", [consumer])
}

struct Current {
    consumer: String,
    sha: String,
    phase: Phase,
    /// Cancels an evaluating Prepare; gone once the build starts.
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Queue {
    /// The revision each Consumer should be Prepared at: its newest tip.
    wanted: HashMap<String, String>,
    /// Consumers waiting for the slot, in order.
    order: VecDeque<String>,
    /// The one Prepare running.
    current: Option<Current>,
    /// Consumers waiting out a backoff, and the revision they retry.
    retrying: HashMap<String, String>,
    /// Prepared revisions to build again (a Box image went missing), ahead
    /// of every tip.
    again: VecDeque<Again>,
}

/// A Prepared revision to build again, and who waits for the result.
struct Again {
    consumer: String,
    sha: String,
    waiting: Vec<oneshot::Sender<Result<(), String>>>,
}

enum Outcome {
    /// Already Prepared or failed: nothing to do.
    Settled,
    /// A newer tip replaced it while evaluating.
    Superseded,
    Prepared(Box<(Inspected, Release, RunInput, Built)>),
    Failed(PrepareFailure),
}

/// The Prepares on one Host. Cheap to clone.
#[derive(Clone)]
pub struct Prepares {
    store: Store,
    host: Arc<dyn Host>,
    builder: LinuxBuilder,
    backoff: Duration,
    queue: Arc<Mutex<Queue>>,
    wake: Arc<Notify>,
    changes: broadcast::Sender<String>,
}

impl Prepares {
    pub fn new(
        store: Store,
        host: Arc<dyn Host>,
        builder: LinuxBuilder,
        backoff: Duration,
    ) -> Prepares {
        Prepares {
            store,
            host,
            builder,
            backoff,
            queue: Arc::default(),
            wake: Arc::default(),
            changes: broadcast::channel(256).0,
        }
    }

    /// Stops counting Prepared revisions below the floor (a gale upgrade
    /// may have raised it), forgets attempts a restart cut short, and starts
    /// the worker.
    pub async fn start(&self) -> Result<(), StoreError> {
        let host = self.host.name();
        let below: Vec<(String, String)> = self
            .store
            .call(move |conn| {
                let rows = conn
                    .prepare("SELECT consumer, sha, release FROM revisions WHERE host = ?1 AND state = 'prepared'")?
                    .query_map([host], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut below = Vec::new();
                for (consumer, sha, release) in rows {
                    if Release::parse(&release).is_some_and(|r| r.support() != Support::BelowFloor) {
                        continue;
                    }
                    conn.execute(
                        "UPDATE revisions SET state = 'failed', reason = ?1, \
                         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                         WHERE consumer = ?2 AND host = ?3 AND sha = ?4",
                        params![below_floor(&release), consumer, host, sha],
                    )?;
                    below.push((consumer, sha));
                }
                Ok(below)
            })
            .await?;
        for (consumer, sha) in below {
            tracing::warn!(%consumer, %sha, "a Prepared revision is below the spindrift floor");
        }
        tokio::spawn(self.clone().work());
        Ok(())
    }

    /// Every change, as the name of the Consumer it concerns.
    pub fn changes(&self) -> broadcast::Receiver<String> {
        self.changes.subscribe()
    }

    /// Prepares `consumer` at `sha`, its new tip: queues it, replacing a
    /// queued, evaluating or retrying Prepare of an older tip. Does nothing
    /// for a revision already Prepared or failed.
    pub fn request(&self, consumer: &str, sha: &str) {
        {
            let mut q = self.queue.lock().unwrap();
            let same = q.wanted.get(consumer).map(String::as_str) == Some(sha);
            let busy = q.order.iter().any(|c| c == consumer)
                || q.retrying.contains_key(consumer)
                || q.current
                    .as_ref()
                    .is_some_and(|c| c.consumer == consumer && c.sha == sha);
            if same && busy {
                return;
            }
            q.wanted.insert(consumer.to_owned(), sha.to_owned());
            q.retrying.remove(consumer);
            if let Some(cur) = q.current.as_mut()
                && cur.consumer == consumer
                && cur.sha != sha
                && let Some(cancel) = cur.cancel.take()
            {
                let _ = cancel.send(());
            }
            if !q.order.iter().any(|c| c == consumer) {
                q.order.push_back(consumer.to_owned());
            }
        }
        self.wake.notify_one();
        self.emit(consumer);
    }

    /// Starts `sha` again after it failed (Retry prepare). `false` when it
    /// has not failed.
    pub async fn retry(&self, consumer: &str, sha: &str) -> Result<bool, StoreError> {
        let host = self.host.name();
        let (c, s) = (consumer.to_owned(), sha.to_owned());
        let deleted = self
            .store
            .call(move |conn| {
                conn.execute(
                    &format!(
                        "DELETE FROM revisions WHERE {REVISION} \
                     AND state = 'failed'"
                    ),
                    params![c, host, s],
                )
            })
            .await?;
        if deleted == 0 {
            return Ok(false);
        }
        self.request(consumer, sha);
        Ok(true)
    }

    /// Prepares `consumer`'s Prepared revision `sha` again, because its Box
    /// image went missing (R-SUP-5, R-SUP-6): runs only `spindrift build`,
    /// in the Host's one Prepare slot and ahead of any tip, holding the
    /// Prepare reservation. Requests for the same revision share one build.
    /// The revision stays Prepared whatever happens; the error is why the
    /// build failed, as a sentence part.
    pub async fn prepare_again(&self, consumer: &str, sha: &str) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        {
            let mut q = self.queue.lock().unwrap();
            match q
                .again
                .iter_mut()
                .find(|a| a.consumer == consumer && a.sha == sha)
            {
                Some(again) => again.waiting.push(tx),
                None => q.again.push_back(Again {
                    consumer: consumer.to_owned(),
                    sha: sha.to_owned(),
                    waiting: vec![tx],
                }),
            }
        }
        self.wake.notify_one();
        rx.await
            .unwrap_or_else(|_| Err("its Consumer was removed".to_owned()))
    }

    /// Drops everything queued for a removed Consumer and cancels its
    /// Prepare if it is still evaluating.
    pub fn forget(&self, consumer: &str) {
        let mut q = self.queue.lock().unwrap();
        q.again.retain(|a| a.consumer != consumer);
        q.wanted.remove(consumer);
        q.order.retain(|c| c != consumer);
        q.retrying.remove(consumer);
        if let Some(cur) = q.current.as_mut()
            && cur.consumer == consumer
            && let Some(cancel) = cur.cancel.take()
        {
            let _ = cancel.send(());
        }
    }

    /// Where `consumer`'s Prepare is, if one is queued, running or waiting
    /// to retry: the revision and its phase.
    pub fn phase(&self, consumer: &str) -> Option<(String, Phase)> {
        let q = self.queue.lock().unwrap();
        if let Some(cur) = q.current.as_ref().filter(|c| c.consumer == consumer) {
            return Some((cur.sha.clone(), cur.phase));
        }
        if let Some(sha) = q.retrying.get(consumer) {
            return Some((sha.clone(), Phase::Retrying));
        }
        if q.order.iter().any(|c| c == consumer) {
            return q
                .wanted
                .get(consumer)
                .map(|sha| (sha.clone(), Phase::Queued));
        }
        None
    }

    /// The Prepare holding the reservation: its Consumer and revision.
    pub fn running(&self) -> Option<(String, String)> {
        let q = self.queue.lock().unwrap();
        q.current
            .as_ref()
            .map(|c| (c.consumer.clone(), c.sha.clone()))
    }

    /// The newest Prepared revision of `consumer`, for launching.
    pub async fn prepared(&self, consumer: &str) -> Result<Option<PreparedRevision>, StoreError> {
        let host = self.host.name();
        let c = consumer.to_owned();
        Ok(self
            .store
            .call(move |conn| load(conn, &c, host, None))
            .await?
            .prepared)
    }

    fn emit(&self, consumer: &str) {
        let _ = self.changes.send(consumer.to_owned());
    }

    async fn work(self) {
        loop {
            let notified = self.wake.notified();
            if !self.queued() {
                notified.await;
                continue;
            }
            // Before each Prepare (R-PRE-7). On a miss the queue stays as it
            // is, spending no attempt, until a later check passes or a new
            // request asks again.
            if !self.builder.check().await {
                let mut builder = self.builder.changes();
                tokio::select! {
                    () = notified => {}
                    _ = builder.wait_for(|b| *b == Builder::Available) => {}
                }
                continue;
            }
            if let Some(again) = self.next_again() {
                self.emit(&again.consumer);
                let result = self.build_again(&again.consumer, &again.sha).await;
                self.queue.lock().unwrap().current = None;
                for tx in again.waiting {
                    let _ = tx.send(result.clone());
                }
                self.emit(&again.consumer);
                continue;
            }
            let Some((consumer, sha, cancel)) = self.next() else {
                notified.await;
                continue;
            };
            self.emit(&consumer);
            let outcome = match self.attempt(&consumer, &sha, cancel).await {
                Ok(outcome) => outcome,
                Err(err) => {
                    tracing::error!(%err, %consumer, "could not record a Prepare");
                    Outcome::Settled
                }
            };
            if let Err(err) = self.finish(&consumer, &sha, outcome).await {
                tracing::error!(%err, %consumer, "could not record a Prepare");
            }
            self.queue.lock().unwrap().current = None;
            self.emit(&consumer);
        }
    }

    /// Whether a Consumer is waiting for the slot.
    fn queued(&self) -> bool {
        let q = self.queue.lock().unwrap();
        !q.again.is_empty() || q.order.iter().any(|c| q.wanted.contains_key(c))
    }

    /// Takes the next revision to build again into the slot.
    fn next_again(&self) -> Option<Again> {
        let mut q = self.queue.lock().unwrap();
        let again = q.again.pop_front()?;
        q.current = Some(Current {
            consumer: again.consumer.clone(),
            sha: again.sha.clone(),
            phase: Phase::Building,
            cancel: None,
        });
        Some(again)
    }

    /// `spindrift build` for a Prepared revision whose image went missing.
    /// A new OCI image tag replaces the recorded one.
    async fn build_again(&self, consumer: &str, sha: &str) -> Result<(), String> {
        let host = self.host.name();
        let (c, s) = (consumer.to_owned(), sha.to_owned());
        let prepared = self
            .store
            .call(move |conn| load_prepared(conn, &c, host, &s))
            .await
            .map_err(|err| {
                tracing::error!(%err, "could not read a Prepared revision");
                "gale could not read the revision".to_owned()
            })?
            .ok_or_else(|| "the revision is no longer Prepared".to_owned())?;
        tracing::info!(%consumer, %sha, "Preparing a revision again: its Box image is missing");
        let spec = PrepareSpec {
            consumer: consumer.to_owned(),
            sha: sha.to_owned(),
        };
        let built = self
            .host
            .build(spec, prepared.knobs.clone())
            .await
            .map_err(|f| f.reason)?;
        if prepared.runtime != "bwrap"
            && let Some(tag) = built.image_tag
            && Some(&tag) != prepared.image_tag.as_ref()
        {
            let (c, s) = (consumer.to_owned(), sha.to_owned());
            let saved = self
                .store
                .call(move |conn| {
                    conn.execute(
                        "UPDATE revisions SET image_tag = ?1, \
                         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                         WHERE consumer = ?2 AND host = ?3 AND sha = ?4",
                        params![tag, c, host, s],
                    )
                })
                .await;
            if let Err(err) = saved {
                tracing::error!(%err, "could not record a rebuilt image tag");
            }
        }
        Ok(())
    }

    /// Takes the next queued Consumer into the slot.
    fn next(&self) -> Option<(String, String, oneshot::Receiver<()>)> {
        let mut q = self.queue.lock().unwrap();
        while let Some(consumer) = q.order.pop_front() {
            let Some(sha) = q.wanted.get(&consumer).cloned() else {
                continue;
            };
            let (tx, rx) = oneshot::channel();
            q.current = Some(Current {
                consumer: consumer.clone(),
                sha: sha.clone(),
                phase: Phase::Evaluating,
                cancel: Some(tx),
            });
            return Some((consumer, sha, rx));
        }
        None
    }

    async fn attempt(
        &self,
        consumer: &str,
        sha: &str,
        mut cancel: oneshot::Receiver<()>,
    ) -> Result<Outcome, StoreError> {
        let host = self.host.name();
        let (c, s) = (consumer.to_owned(), sha.to_owned());
        let settled = self
            .store
            .call(move |conn| {
                let tx = conn.transaction()?;
                let state: Option<String> = tx
                    .query_row(
                        &format!("SELECT state FROM revisions WHERE {REVISION}"),
                        params![c, host, s],
                        |r| r.get(0),
                    )
                    .optional()?;
                if state.as_deref().is_some_and(|s| s != "preparing") {
                    return Ok(true);
                }
                // An older tip's unfinished attempts no longer count.
                tx.execute(
                    "DELETE FROM revisions WHERE consumer = ?1 AND host = ?2 AND sha != ?3 \
                     AND state = 'preparing'",
                    params![c, host, s],
                )?;
                tx.execute(
                    "INSERT INTO revisions (consumer, host, sha, state) \
                     SELECT ?1, ?2, ?3, 'preparing' WHERE EXISTS \
                     (SELECT 1 FROM consumers WHERE name = ?1) \
                     ON CONFLICT DO NOTHING",
                    params![c, host, s],
                )?;
                tx.commit()?;
                Ok(false)
            })
            .await?;
        if settled {
            return Ok(Outcome::Settled);
        }
        let spec = PrepareSpec {
            consumer: consumer.to_owned(),
            sha: sha.to_owned(),
        };
        let evaluate = async {
            let inspected = self.host.inspect(spec.clone()).await?;
            let release = Release::parse(&inspected.release).ok_or_else(|| {
                PrepareFailure::of_revision(format!(
                    "spindrift's release {:?} is not a version gale understands.",
                    inspected.release
                ))
            })?;
            if release.support() == Support::BelowFloor {
                return Err(PrepareFailure::of_revision(below_floor(&inspected.release)));
            }
            let doc = self.host.evaluate(spec.clone()).await?;
            let input = RunInput::parse(&doc).map_err(PrepareFailure::of_revision)?;
            Ok((inspected, release, input))
        };
        let evaluated = tokio::select! {
            r = evaluate => r,
            Ok(()) = &mut cancel => return Ok(Outcome::Superseded),
        };
        let (inspected, release, input) = match evaluated {
            Ok(e) => e,
            Err(f) => return Ok(Outcome::Failed(f)),
        };
        {
            let mut q = self.queue.lock().unwrap();
            if let Some(cur) = q.current.as_mut() {
                cur.phase = Phase::Building;
                cur.cancel = None;
            }
        }
        self.emit(consumer);
        Ok(match self.host.build(spec, input.knobs.clone()).await {
            Ok(built) => Outcome::Prepared(Box::new((inspected, release, input, built))),
            Err(f) => Outcome::Failed(f),
        })
    }

    async fn finish(&self, consumer: &str, sha: &str, outcome: Outcome) -> Result<(), StoreError> {
        let host = self.host.name();
        let (c, s) = (consumer.to_owned(), sha.to_owned());
        match outcome {
            Outcome::Settled => {
                self.done(consumer, sha);
            }
            Outcome::Superseded => {
                self.store
                    .call(move |conn| {
                        conn.execute(
                            &format!(
                                "DELETE FROM revisions WHERE {REVISION} \
                             AND state = 'preparing'"
                            ),
                            params![c, host, s],
                        )
                    })
                    .await?;
            }
            Outcome::Prepared(prepared) => {
                let (inspected, release, input, built) = *prepared;
                let generation = input.generation();
                // The build's own line wins; on bwrap it prints none, and the
                // run input's IMAGE_TAG is the agent closure.
                let image_tag = if input.runtime == "bwrap" {
                    None
                } else {
                    if built.image_tag.is_none() {
                        tracing::warn!(%consumer, %sha, "spindrift build printed no image tag");
                    }
                    built.image_tag
                };
                let labels = serde_json::to_string(&input.labels).expect("labels serialise");
                let paths = (!input.closure_paths.is_empty())
                    .then(|| serde_json::to_string(&input.closure_paths).expect("paths serialise"));
                let release = format!("{}.{}.{}", release.0, release.1, release.2);
                let knobs = serde_json::to_string(&input.knobs).expect("knobs serialise");
                self.store
                    .call(move |conn| {
                        conn.execute(
                            "UPDATE revisions SET state = 'prepared', reason = NULL, \
                             release = ?1, spindrift_rev = ?2, memory_limit_bytes = ?3, \
                             driver = ?4, runtime = ?5, nix_in_box = ?6, labels = ?7, \
                             image_tag = ?8, generation = ?9, closure_paths = ?10, knobs = ?14, \
                             prepared_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
                             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                             WHERE consumer = ?11 AND host = ?12 AND sha = ?13",
                            params![
                                release,
                                inspected.spindrift_rev,
                                input.memory_limit.map(|b| b as i64),
                                input.driver,
                                input.runtime,
                                input.nix_in_box,
                                labels,
                                image_tag,
                                generation,
                                paths,
                                c,
                                host,
                                s,
                                knobs
                            ],
                        )
                    })
                    .await?;
                self.done(consumer, sha);
            }
            Outcome::Failed(failure) => {
                tracing::warn!(%consumer, %sha, reason = %failure.reason, "a Prepare failed");
                let reason = failure.reason.clone();
                let attempts: u32 = self
                    .store
                    .call(move |conn| {
                        conn.execute(
                            "UPDATE revisions SET attempts = attempts + 1, reason = ?1, \
                             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                             WHERE consumer = ?2 AND host = ?3 AND sha = ?4",
                            params![reason, c, host, s],
                        )?;
                        let attempts = conn
                            .query_row(
                                &format!("SELECT attempts FROM revisions WHERE {REVISION}"),
                                params![c, host, s],
                                |r| r.get(0),
                            )
                            .optional()?
                            .unwrap_or(ATTEMPTS);
                        if !failure.retry || attempts >= ATTEMPTS {
                            conn.execute(
                                &format!(
                                    "UPDATE revisions SET state = 'failed' \
                                 WHERE {REVISION}"
                                ),
                                params![c, host, s],
                            )?;
                        }
                        Ok(attempts)
                    })
                    .await?;
                if failure.retry && attempts < ATTEMPTS {
                    self.retry_later(consumer, sha, attempts);
                } else {
                    self.done(consumer, sha);
                }
            }
        }
        Ok(())
    }

    /// The revision is settled: stop wanting it, unless a newer tip came.
    fn done(&self, consumer: &str, sha: &str) {
        let mut q = self.queue.lock().unwrap();
        if q.wanted.get(consumer).map(String::as_str) == Some(sha)
            && !q.order.iter().any(|c| c == consumer)
        {
            q.wanted.remove(consumer);
        }
    }

    fn retry_later(&self, consumer: &str, sha: &str, failed: u32) {
        {
            let mut q = self.queue.lock().unwrap();
            if q.wanted.get(consumer).map(String::as_str) != Some(sha)
                || q.order.iter().any(|c| c == consumer)
            {
                // A newer tip is already queued.
                return;
            }
            q.retrying.insert(consumer.to_owned(), sha.to_owned());
        }
        let wait = self.backoff * 4u32.saturating_pow(failed.saturating_sub(1));
        let this = self.clone();
        let (consumer, sha) = (consumer.to_owned(), sha.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            {
                let mut q = this.queue.lock().unwrap();
                if q.retrying.get(&consumer) != Some(&sha) {
                    return;
                }
                q.retrying.remove(&consumer);
                if !q.order.iter().any(|c| c == &consumer) {
                    q.order.push_back(consumer.clone());
                }
            }
            this.wake.notify_one();
            this.emit(&consumer);
        });
    }
}

/// The reason a release below the floor fails.
fn below_floor(release: &str) -> String {
    let shown = Release::parse(release)
        .map(|r| r.to_string())
        .unwrap_or_else(|| release.to_owned());
    format!(
        "spindrift {shown} is older than the minimum {FLOOR} gale supports. Update the Consumer's spindrift input."
    )
}
