//! Admission (R-ADM-1, R-ADM-2, R-ADM-6, ADR 0003), minimal for now.
//!
//! A pass walks every eligible dispatch item of every ready Consumer in a
//! stable order (Consumer name, then issue number) and launches each one
//! whose Footprint fits the Capacity left free by the live Runs and the
//! Prepare reservation. gale never overcommits. A pass runs after every
//! poll and whenever a Run ends; there is no other timer.
//!
//! Nothing launches while the Host is No Linux builder (R-PRE-7) or has no
//! Capacity figure. A Consumer is skipped while it is Unreachable or has no
//! Prepared revision, and while it is Secrets unavailable (R-SEC-3): every
//! pass resolves each cloned, reachable Consumer's Secrets first, which
//! sets or clears that condition. An issue is launched at most once per poll that lists it
//! eligible, so a Run that ends at once (Declined) is not retried before
//! the next poll.
//!
//! Still to come (#43): the full order (Run next, Kind, Dispatch priority
//! tier, least recently launched Consumer, oldest issue), positions and
//! verdicts, the hold, the Consumer cap, Pause, and the free-memory brake.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::actor::Actor;
use crate::capacity::Meter;
use crate::consumers::{CloneState, Consumers};
use crate::linux_builder::LinuxBuilder;
use crate::poll::{ItemStatus, Poller, QueueKind};
use crate::prepare::{PreparedRevision, Prepares};
use crate::runs::{self, Launch, Runs, RunsError};
use crate::settings;
use crate::store::Store;

struct Inner {
    store: Store,
    meter: Meter,
    consumers: Consumers,
    poller: Poller,
    prepares: Prepares,
    runs: Runs,
    linux_builder: LinuxBuilder,
    /// The poll each (Consumer, issue) was last launched from.
    launched: Mutex<HashMap<(String, u64), u64>>,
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
                kick: Notify::new(),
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
        if inner.linux_builder.missing() {
            return;
        }
        let settings = match settings::load(&inner.store).await {
            Ok(s) => s,
            Err(err) => {
                tracing::error!(%err, "could not read the settings for admission");
                return;
            }
        };
        let Some(capacity) = settings
            .capacity_bytes
            .or(inner.meter.latest().capacity_bytes())
        else {
            return;
        };
        let reservation = if inner.prepares.running().is_some() {
            settings.prepare_reservation_bytes
        } else {
            0
        };
        let mut free = capacity.saturating_sub(inner.runs.used_bytes() + reservation);
        let consumers = match inner.consumers.list().await {
            Ok(all) => all,
            Err(err) => {
                tracing::error!(%err, "could not list Consumers for admission");
                return;
            }
        };
        let mut candidates = Vec::new();
        for c in consumers {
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
            if !self.secrets_resolve(&c.name, prepared.as_ref()).await {
                continue;
            }
            let Some(prepared) = prepared else {
                continue;
            };
            let queue = inner.poller.queue(&c.name);
            let launched = inner.launched.lock().unwrap();
            for item in queue.items {
                if item.kind != QueueKind::Dispatch || item.status != ItemStatus::Eligible {
                    continue;
                }
                if launched.get(&(c.name.clone(), item.number)) == Some(&queue.poll) {
                    continue;
                }
                candidates.push((c.name.clone(), item, prepared.clone(), queue.poll));
            }
        }
        candidates.sort_by(|a, b| (&a.0, a.1.number).cmp(&(&b.0, b.1.number)));

        let mut unavailable: Vec<String> = Vec::new();
        for (consumer, item, prepared, poll) in candidates {
            if unavailable.contains(&consumer) {
                continue;
            }
            let footprint = runs::footprint(&prepared, settings.overhead_bytes);
            if footprint > free {
                continue;
            }
            let launch = Launch {
                consumer: consumer.clone(),
                kind: item.kind,
                issue: item.number,
                title: item.title.clone(),
                prepared,
                footprint_bytes: footprint,
                actor: Actor::Gale,
            };
            match inner.runs.launch(launch).await {
                Ok(_) => {
                    free -= footprint;
                    inner
                        .launched
                        .lock()
                        .unwrap()
                        .insert((consumer, item.number), poll);
                }
                Err(RunsError::SecretsUnavailable(why)) => {
                    if let Err(err) = inner
                        .consumers
                        .set_secrets_unavailable(&consumer, Some(why))
                        .await
                    {
                        tracing::error!(%err, %consumer, "could not record Secrets unavailable");
                    }
                    unavailable.push(consumer);
                }
                Err(err) => {
                    tracing::error!(%err, %consumer, issue = item.number, "could not launch a Run")
                }
            }
        }
    }
}
