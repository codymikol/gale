//! Admission (R-ADM-1 to R-ADM-6, ADR 0003).
//!
//! Each Forge has its own passes, over its own Consumers (R-FRG-4); they
//! share only the lock launches are made under.
//!
//! A pass gathers every candidate of every ready Consumer of its Forge: eligible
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
//! exited 5) stop every launch; a Forge's failing gale credential stops those of
//! its Consumers, and an Unhealthy Consumer launches nothing (R-RUN-5). Run
//! next overrides none of these.
//!
//! The front candidate waiting for Capacity longer than the hold wait (or
//! at once, for Run next) holds what is free, and nothing of its Forge's walk
//! launches past it
//! until it fits (R-ADM-5).
//!
//! A pass runs after every poll, when a Run ends and after every Operator
//! control; there is no other timer. Each one keeps its [`Walk`] for
//! `status` and the Queues, and ticks [`Admission::changes`].
//!
//! A Consumer is left out while it is Unreachable or has no Prepared
//! revision. Every pass resolves each cloned, reachable Consumer's Secrets
//! first, which sets or clears its Secrets unavailable condition (R-SEC-3);
//! while it is, its candidates' verdict says so and none launches. An issue is
//! launched at most once per poll that lists it, so a
//! Run that ends at once (Declined) is not retried before the next poll.

pub mod walk;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;

use crate::actor::Actor;
use crate::capacity::Meter;
use crate::consumers::{CloneState, Consumers, Snapshot};
use crate::linux_builder::LinuxBuilder;
use crate::poll::{ItemStatus, PollState, Poller, Pollers, QueueKind};
use crate::prepare::{PreparedRevision, Prepares};
use crate::runs::repo::RunsRepo;
use crate::runs::{self, Launch, Resolution, Runs, RunsError};
use crate::settings;
use crate::store::Store;
use walk::{Candidate, Code, ConsumerState, HostState, Key, Waits, Walk};

struct Inner {
    store: Store,
    repo: RunsRepo,
    meter: Meter,
    consumers: Consumers,
    prepares: Prepares,
    runs: Runs,
    linux_builder: LinuxBuilder,
    forges: Vec<Arc<PerForge>>,
    /// Candidates the Operator asked to go next.
    run_next: Mutex<HashSet<Key>>,
    changed: watch::Sender<u64>,
}

/// What a pass resolved for a Prepared Consumer before the launch lock.
struct Warmed {
    /// The revision's, which the resolution depends on.
    driver: String,
    knobs: Vec<String>,
    /// `None` when a Secret did not resolve.
    resolution: Option<Resolution>,
    /// An error kept gale from finding out whether they resolve.
    unchecked: bool,
}

/// One Forge's passes, and what they remember between them.
struct PerForge {
    poller: Poller,
    /// The poll each (Consumer, issue) was last launched from. Per Forge,
    /// as each Poller numbers its own polls.
    launched: Mutex<HashMap<Key, u64>>,
    /// Since when each candidate has waited for Capacity.
    waiting: Mutex<HashMap<Key, Instant>>,
    /// The last pass's walk.
    last: Mutex<Walk>,
    kick: Notify,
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
        pollers: Pollers,
        prepares: Prepares,
        runs: Runs,
        linux_builder: LinuxBuilder,
    ) -> Admission {
        let forges = pollers
            .each()
            .iter()
            .map(|poller| {
                Arc::new(PerForge {
                    poller: poller.clone(),
                    launched: Mutex::default(),
                    waiting: Mutex::default(),
                    last: Mutex::default(),
                    kick: Notify::new(),
                })
            })
            .collect();
        Admission {
            inner: Arc::new(Inner {
                repo: RunsRepo::new(store.clone()),
                store,
                meter,
                consumers,
                prepares,
                runs,
                linux_builder,
                forges,
                run_next: Mutex::default(),
                changed: watch::channel(0).0,
            }),
        }
    }

    /// Runs a Forge's pass whenever it is [`Admission::kick`]ed, for as long
    /// as gale runs.
    pub fn start(&self) {
        for forge in self.inner.forges.iter() {
            let forge = forge.clone();
            let this = self.clone();
            tokio::spawn(async move {
                loop {
                    forge.kick.notified().await;
                    this.pass_for(&forge).await;
                }
            });
        }
    }

    /// Kicks a Forge's pass after each of its polls (R-ADM-6).
    pub fn follow_polls(&self) {
        for forge in self.inner.forges.iter() {
            let forge = forge.clone();
            let mut polls = forge.poller.polls();
            tokio::spawn(async move {
                while polls.changed().await.is_ok() {
                    forge.kick.notify_one();
                }
            });
        }
    }

    /// Asks for every Forge's pass soon. Kicks while one runs coalesce into
    /// one more.
    pub fn kick(&self) {
        for forge in &self.inner.forges {
            forge.kick.notify_one();
        }
    }

    /// The last walk of each Forge's pass, as one: every candidate at its
    /// position in its own Forge's walk, and the hold.
    pub fn last(&self) -> Walk {
        let mut all = Walk::default();
        for forge in &self.inner.forges {
            let walk = forge.last.lock().unwrap().clone();
            all.candidates.extend(walk.candidates);
            // Holds overlap (each is of what was then free): the largest
            // stands for them.
            if walk.held.as_ref().map(|h| h.bytes) > all.held.as_ref().map(|h| h.bytes) {
                all.held = walk.held;
            }
        }
        // Stable, so equal positions stay in Forge order.
        all.candidates.sort_by_key(|p| p.position);
        all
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
    /// its Secrets resolve. Returns what a launch of `prepared` needs, or
    /// `None` without one or when a Secret did not resolve; `Err` when it
    /// could not tell.
    async fn secrets_resolve(
        &self,
        consumer: &str,
        prepared: Option<&PreparedRevision>,
    ) -> Result<Option<Resolution>, RunsError> {
        let inner = &self.inner;
        let resolved = match prepared {
            Some(prepared) => inner.runs.resolve(consumer, prepared).await.map(Some),
            None => inner.runs.check_secrets(consumer, "").await.map(|()| None),
        };
        let (why, resolution) = match resolved {
            Ok(resolution) => (None, resolution),
            Err(RunsError::SecretsUnavailable(why)) => (Some(why), None),
            Err(err) => {
                tracing::error!(%err, %consumer, "could not resolve a Consumer's Secrets");
                return Err(err);
            }
        };
        if let Err(err) = inner.consumers.set_secrets_unavailable(consumer, why).await {
            tracing::error!(%err, %consumer, "could not record Secrets unavailable");
        }
        Ok(resolution)
    }

    /// Whether the Forge's passes look at the Consumer at all.
    fn considers(&self, forge: &PerForge, c: &Snapshot) -> bool {
        c.forge == forge.poller.forge_name()
            && c.clone.state == CloneState::Cloned
            && !self.inner.consumers.is_unreachable(&c.name)
    }

    /// [`Admission::secrets_resolve`] for each of the Forge's Consumers, with
    /// what it resolved for each Prepared one.
    async fn forge_secrets(&self, forge: &PerForge) -> HashMap<String, Warmed> {
        let mut out = HashMap::new();
        let all = self.inner.consumers.list().await.unwrap_or_default();
        for c in all.iter().filter(|c| self.considers(forge, c)) {
            let prepared = self.inner.prepares.prepared(&c.name).await.ok().flatten();
            let resolved = self.secrets_resolve(&c.name, prepared.as_ref()).await;
            if let Some(prepared) = prepared {
                let warmed = Warmed {
                    driver: prepared.driver,
                    knobs: prepared.knobs,
                    unchecked: resolved.is_err(),
                    resolution: resolved.ok().flatten(),
                };
                out.insert(c.name.clone(), warmed);
            }
        }
        out
    }

    /// One admission pass for every Forge, now.
    pub async fn pass(&self) {
        let mut passes = JoinSet::new();
        for forge in self.inner.forges.iter() {
            let forge = forge.clone();
            let this = self.clone();
            passes.spawn(async move { this.pass_for(&forge).await });
        }
        passes.join_all().await;
    }

    /// One Forge's pass, over its Consumers only. The launch lock is all it
    /// shares with the others', so together they never over-admit.
    async fn pass_for(&self, forge: &PerForge) {
        let inner = &self.inner;
        // Before the lock: a Secret's Command or a token mint may be slow, and
        // must not hold up the other Forges' passes.
        let secrets = self.forge_secrets(forge).await;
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
        let credential_failing = forge.poller.health().state == PollState::Stopped;
        let all = match inner.consumers.list().await {
            Ok(all) => all,
            Err(err) => {
                tracing::error!(%err, "could not list Consumers for admission");
                return;
            }
        };
        let last_launched = match self.inner.repo.last_launched().await {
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
            if !self.considers(forge, &c) {
                continue;
            }
            let prepared = match inner.prepares.prepared(&c.name).await {
                Ok(p) => p,
                Err(err) => {
                    tracing::error!(%err, consumer = %c.name, "could not read a Prepared revision");
                    continue;
                }
            };
            let Some(prepared) = prepared else {
                continue;
            };
            // Added or Prepared anew since `forge_secrets`, or an entry it
            // resolved was since dropped or replaced: resolving here would hold
            // up the other Forges' passes, so the next pass takes it.
            let warmed = secrets
                .get(&c.name)
                .filter(|w| w.driver == prepared.driver && w.knobs == prepared.knobs);
            let current = match warmed.and_then(|w| w.resolution.as_ref()) {
                Some(r) => inner.runs.is_current(r).await.unwrap_or_else(|err| {
                    tracing::error!(%err, consumer = %c.name, "could not check a Consumer's Secrets");
                    false
                }),
                None => true,
            };
            let Some(warmed) = warmed.filter(|_| current) else {
                forge.kick.notify_one();
                continue;
            };
            let footprint = runs::footprint(&prepared, settings.overhead_bytes);
            let queue = forge.poller.queue(&c.name);
            // Live Runs and Stranded issues hold their touch-sets (R-RUN-2,
            // R-REC-4).
            let mut touching: Vec<(u64, Vec<String>)> = inner
                .runs
                .live_for(&c.name)
                .iter()
                .filter(|r| walk::gated(r.kind))
                .map(|r| (r.issue, forge.poller.touches(&c.name, r.issue)))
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
                    secrets_unavailable: warmed.resolution.is_none(),
                    secrets_unchecked: warmed.unchecked,
                    touching,
                    unhealthy: c.unhealthy,
                    credential_failing,
                },
            );
            let launched = forge.launched.lock().unwrap();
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
            waited: forge
                .waiting
                .lock()
                .unwrap()
                .iter()
                .map(|(k, since)| (k.clone(), now.duration_since(*since)))
                .collect(),
            hold_wait: Duration::from_secs(settings.hold_wait_seconds),
        };
        let walk = walk::walk(candidates, &consumers, &host, &waits);
        {
            let mut waiting = forge.waiting.lock().unwrap();
            let still: HashSet<Key> = walk.waiting_for_capacity().collect();
            waiting.retain(|k, _| still.contains(k));
            for k in still {
                waiting.entry(k).or_insert(now);
            }
        }

        for placed in &walk.candidates {
            if placed.verdict.code != Code::Launch {
                continue;
            }
            let c = &placed.candidate;
            let Some((prepared, poll)) = revisions.get(&c.consumer) else {
                continue;
            };
            let Some(resolution) = secrets.get(&c.consumer).and_then(|w| w.resolution.clone())
            else {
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
            match inner.runs.launch(launch, resolution).await {
                Ok(_) => {
                    forge.launched.lock().unwrap().insert(c.key(), *poll);
                    inner.run_next.lock().unwrap().remove(&c.key());
                }
                Err(err) => {
                    tracing::error!(%err, consumer = %c.consumer, issue = c.issue, "could not launch a Run")
                }
            }
        }

        forge.poller.set_walk(&walk);
        *forge.last.lock().unwrap() = walk;
        inner.changed.send_modify(|n| *n += 1);
    }
}
