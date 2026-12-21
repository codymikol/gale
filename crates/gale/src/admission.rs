//! Admission (R-ADM-1 to R-ADM-6, ADR 0003).
//!
//! A pass gathers every candidate of every ready Consumer: eligible
//! dispatch and research items and recover items. [`walk::walk`] sorts
//! them (Run next, Kind, Dispatch priority tier, the Consumer launched
//! least recently, the oldest issue), walks them once and gives each a
//! position and a verdict; the pass then launches every candidate whose
//! verdict is to launch. gale never overcommits: a candidate launches only
//! if its Footprint fits the Capacity left free by the live Runs, the
//! Prepare reservation and any hold, its Consumer is under its cap, and
//! neither it nor gale is Paused (Run next overrides Pause and the cap).
//! Observed free memory below the reserve, a shrunk Capacity below what is
//! in use, No Linux builder, no Capacity figure and a tainted Host (a Run
//! exited 5) stop every launch; an Unhealthy Consumer launches nothing
//! (R-RUN-5). Run next overrides neither.
//!
//! The front candidate waiting for Capacity longer than the hold wait (or
//! at once, for Run next) holds what is free, and nothing launches past it
//! until it fits (R-ADM-5).
//!
//! A pass runs after every poll, when a Run ends and after every Operator
//! control; there is no other timer. Each one keeps its [`Walk`] for
//! `status` and the Queues, and ticks [`Admission::changes`].
//!
//! A Consumer is left out while it is Unreachable or has no Prepared
//! revision. Every pass resolves each cloned, reachable Consumer's Secrets
//! first, which sets or clears its Secrets unavailable condition (R-SEC-3);
//! while it is, its candidates' verdict says so and none launches. An issue is launched at most once per poll that lists it, so a
//! Run that ends at once (Declined) is not retried before the next poll.

pub mod walk;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::params;
use tokio::sync::{Notify, watch};

use crate::actor::Actor;
use crate::capacity::Meter;
use crate::consumers::{CloneState, Consumers};
use crate::linux_builder::LinuxBuilder;
use crate::poll::{ItemStatus, Poller, QueueKind};
use crate::prepare::{PreparedRevision, Prepares};
use crate::runs::{self, Launch, Runs, RunsError};
use crate::settings;
use crate::store::Store;
use walk::{Candidate, Code, ConsumerState, HostState, Key, Waits, Walk, secrets_unavailable};

struct Inner {
    store: Store,
    meter: Meter,
    consumers: Consumers,
    poller: Poller,
    prepares: Prepares,
    runs: Runs,
    linux_builder: LinuxBuilder,
    /// The poll each (Consumer, issue) was last launched from.
    launched: Mutex<HashMap<Key, u64>>,
    /// Since when each candidate has waited for Capacity.
    waiting: Mutex<HashMap<Key, Instant>>,
    /// Candidates the Operator asked to go next.
    run_next: Mutex<HashSet<Key>>,
    /// The last pass's walk.
    last: Mutex<Walk>,
    kick: Notify,
    changed: watch::Sender<u64>,
}

/// Admission on the `local` Host. Cheap to clone.
#[derive(Clone)]
pub struct Admission {
    inner: Arc<Inner>,
}

impl Admission {
    pub fn new(
        store: Store,
        meter: Meter,
        consumers: Consumers,
        poller: Poller,
        prepares: Prepares,
        runs: Runs,
        linux_builder: LinuxBuilder,
    ) -> Admission {
        Admission {
            inner: Arc::new(Inner {
                store,
                meter,
                consumers,
                poller,
                prepares,
                runs,
                linux_builder,
                launched: Mutex::default(),
                waiting: Mutex::default(),
                run_next: Mutex::default(),
                last: Mutex::default(),
                kick: Notify::new(),
                changed: watch::channel(0).0,
            }),
        }
    }

    /// Runs a pass whenever [`Admission::kick`]ed, for as long as gale runs.
    pub fn start(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                this.inner.kick.notified().await;
                this.pass().await;
            }
        });
    }

    /// Asks for a pass soon. Kicks while one runs coalesce into one more.
    pub fn kick(&self) {
        self.inner.kick.notify_one();
    }

    /// The last pass's walk: every candidate's position and verdict, and
    /// the hold.
    pub fn last(&self) -> Walk {
        self.inner.last.lock().unwrap().clone()
    }

    /// Ticks after every pass.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }

    /// Puts the Consumer's issue at the front of the order until it
    /// launches (Run next, R-RUN-6). The caller kicks a pass.
    pub fn run_next(&self, consumer: &str, issue: u64) {
        self.inner
            .run_next
            .lock()
            .unwrap()
            .insert((consumer.to_owned(), issue));
    }

    /// Resolves the Secrets the Consumer's Runs need and records whether
    /// it is Secrets unavailable (R-SEC-3). Every pass does this for every
    /// cloned, reachable Consumer, so the condition clears on its own once
    /// its Secrets resolve. Returns whether they all did.
    async fn secrets_resolve(&self, consumer: &str, prepared: Option<&PreparedRevision>) -> bool {
        let inner = &self.inner;
        let driver = prepared.map_or("", |p| p.driver.as_str());
        let why = match inner.runs.check_secrets(consumer, driver).await {
            Ok(()) => None,
            Err(RunsError::SecretsUnavailable(why)) => Some(why),
            Err(err) => {
                tracing::error!(%err, %consumer, "could not resolve a Consumer's Secrets");
                return false;
            }
        };
        let ok = why.is_none();
        if let Err(err) = inner.consumers.set_secrets_unavailable(consumer, why).await {
            tracing::error!(%err, %consumer, "could not record Secrets unavailable");
        }
        ok
    }

    /// One admission pass, now.
    pub async fn pass(&self) {
        let inner = &self.inner;
        let _launching = inner.runs.hold_launches().await;
        let settings = match settings::load(&inner.store).await {
            Ok(s) => s,
            Err(err) => {
                tracing::error!(%err, "could not read the settings for admission");
                return;
            }
        };
        let paused = match settings::paused(&inner.store).await {
            Ok(p) => p,
            Err(err) => {
                tracing::error!(%err, "could not read whether gale is Paused");
                return;
            }
        };
        let tainted = match settings::tainted(&inner.store).await {
            Ok(t) => t,
            Err(err) => {
                tracing::error!(%err, "could not read whether the Host is tainted");
                return;
            }
        };
        let reservation = if inner.prepares.running().is_some() {
            settings.prepare_reservation_bytes
        } else {
            0
        };
        let host = HostState {
            capacity_bytes: settings
                .capacity_bytes
                .or(inner.meter.latest().capacity_bytes()),
            used_bytes: inner.runs.used_bytes() + reservation,
            paused,
            no_linux_builder: inner.linux_builder.missing(),
            available_bytes: inner.meter.available(),
            tainted,
        };
        let all = match inner.consumers.list().await {
            Ok(all) => all,
            Err(err) => {
                tracing::error!(%err, "could not list Consumers for admission");
                return;
            }
        };
        let last_launched = match self.last_launched().await {
            Ok(l) => l,
            Err(err) => {
                tracing::error!(%err, "could not read when Consumers last launched");
                return;
            }
        };

        let run_next = inner.run_next.lock().unwrap().clone();
        let mut consumers = HashMap::new();
        let mut candidates = Vec::new();
        let mut revisions: HashMap<String, (PreparedRevision, u64)> = HashMap::new();
        for c in all {
            if c.clone.state != CloneState::Cloned || inner.consumers.is_unreachable(&c.name) {
                continue;
            }
            let prepared = match inner.prepares.prepared(&c.name).await {
                Ok(p) => p,
                Err(err) => {
                    tracing::error!(%err, consumer = %c.name, "could not read a Prepared revision");
                    continue;
                }
            };
            let secrets = self.secrets_resolve(&c.name, prepared.as_ref()).await;
            let Some(prepared) = prepared else {
                continue;
            };
            let footprint = runs::footprint(&prepared, settings.overhead_bytes);
            let queue = inner.poller.queue(&c.name);
            // Live Runs and Stranded issues hold their touch-sets (R-RUN-2,
            // R-REC-4).
            let mut touching: Vec<(u64, Vec<String>)> = inner
                .runs
                .live_for(&c.name)
                .iter()
                .filter(|r| walk::gated(r.kind))
                .map(|r| (r.issue, inner.poller.touches(&c.name, r.issue)))
                .collect();
            touching.extend(
                queue
                    .items
                    .iter()
                    .filter(|i| i.status == ItemStatus::Stranded)
                    .map(|i| (i.number, i.touches.clone())),
            );
            consumers.insert(
                c.name.clone(),
                ConsumerState {
                    last_launched: last_launched.get(&c.name).cloned(),
                    paused: c.paused,
                    cap: c.cap,
                    live: inner.runs.live_for(&c.name).len() as u32,
                    secrets_unavailable: !secrets,
                    touching,
                    unhealthy: c.unhealthy,
                },
            );
            let launched = inner.launched.lock().unwrap();
            for item in queue.items {
                // Touch-gated is the last walk's verdict, not the poll's.
                let candidate = matches!(
                    (item.kind, item.status),
                    (
                        QueueKind::Dispatch | QueueKind::Research,
                        ItemStatus::Eligible
                    ) | (QueueKind::Recover, ItemStatus::Recover)
                        | (_, ItemStatus::TouchGated)
                );
                if !candidate || item.run.is_some() {
                    continue;
                }
                let key = (c.name.clone(), item.number);
                if launched.get(&key) == Some(&queue.poll) {
                    continue;
                }
                candidates.push(Candidate {
                    consumer: c.name.clone(),
                    issue: item.number,
                    title: item.title,
                    kind: item.kind,
                    tier: item.tier,
                    footprint_bytes: footprint,
                    run_next: run_next.contains(&key),
                    touches: item.touches,
                    failed_recover: item.failed_recover,
                });
            }
            revisions.insert(c.name.clone(), (prepared, queue.poll));
        }

        let now = Instant::now();
        let waits = Waits {
            waited: inner
                .waiting
                .lock()
                .unwrap()
                .iter()
                .map(|(k, since)| (k.clone(), now.duration_since(*since)))
                .collect(),
            hold_wait: Duration::from_secs(settings.hold_wait_seconds),
        };
        let mut walk = walk::walk(candidates, &consumers, &host, &waits);
        {
            let mut waiting = inner.waiting.lock().unwrap();
            let still: HashSet<Key> = walk.waiting_for_capacity().collect();
            waiting.retain(|k, _| still.contains(k));
            for k in still {
                waiting.entry(k).or_insert(now);
            }
        }

        let mut unavailable: Vec<String> = Vec::new();
        for placed in &mut walk.candidates {
            if placed.verdict.code != Code::Launch {
                continue;
            }
            let c = &placed.candidate;
            if unavailable.contains(&c.consumer) {
                placed.verdict = secrets_unavailable();
                continue;
            }
            let Some((prepared, poll)) = revisions.get(&c.consumer) else {
                continue;
            };
            let launch = Launch {
                consumer: c.consumer.clone(),
                kind: c.kind,
                issue: c.issue,
                title: c.title.clone(),
                prepared: prepared.clone(),
                footprint_bytes: c.footprint_bytes,
                // Run next is the Operator's launch.
                actor: if c.run_next {
                    Actor::Operator
                } else {
                    Actor::Gale
                },
                failed_recover: c.failed_recover && !c.run_next,
            };
            match inner.runs.launch(launch).await {
                Ok(_) => {
                    inner.launched.lock().unwrap().insert(c.key(), *poll);
                    inner.run_next.lock().unwrap().remove(&c.key());
                }
                Err(RunsError::SecretsUnavailable(why)) => {
                    tracing::warn!(consumer = %c.consumer, reason = %why, "a Secret did not resolve: skipping the Consumer this pass");
                    if let Err(err) = inner
                        .consumers
                        .set_secrets_unavailable(&c.consumer, Some(why))
                        .await
                    {
                        tracing::error!(%err, consumer = %c.consumer, "could not record Secrets unavailable");
                    }
                    unavailable.push(c.consumer.clone());
                    placed.verdict = secrets_unavailable();
                }
                Err(err) => {
                    tracing::error!(%err, consumer = %c.consumer, issue = c.issue, "could not launch a Run")
                }
            }
        }

        inner.poller.set_walk(&walk);
        *inner.last.lock().unwrap() = walk;
        inner.changed.send_modify(|n| *n += 1);
    }

    /// When each Consumer last launched a Run.
    async fn last_launched(&self) -> Result<HashMap<String, String>, crate::store::StoreError> {
        self.inner
            .store
            .call(|conn| {
                conn.prepare_cached("SELECT consumer, MAX(created_at) FROM runs GROUP BY consumer")?
                    .query_map(params![], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await
    }
}
