//! Retention (R-PKG-4, R-CON-7): Run directories age out, Run rows don't.
//!
//! Every [`PRUNE_EVERY`], gale deletes the directory of every ended Run that
//! ended longer ago than the retention age ([`Settings::retention_days`],
//! read afresh each prune, so a change applies on the next one), except each
//! Consumer's newest [`KEEP_NEWEST`] Runs. Live Runs are never pruned. A
//! pruned Run's row stays, marked `logs_pruned`. Runs are grouped by the
//! Consumer name on their row, so a removed Consumer's directories age out
//! the same way.
//!
//! [`Settings::retention_days`]: crate::settings::Settings::retention_days

use std::sync::Arc;
use std::time::Duration;

use crate::host::Host;
use crate::runs::Runs;
use crate::runs::repo::RunsRepo;
use crate::settings;
use crate::store::Store;

/// How often gale prunes.
pub const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// How many of each Consumer's newest Runs keep their directories whatever
/// their age.
pub const KEEP_NEWEST: u32 = 20;

/// Prunes Run directories. Cheap to clone.
#[derive(Clone)]
pub struct Retention {
    store: Store,
    repo: RunsRepo,
    runs: Runs,
    host: Arc<dyn Host>,
}

impl Retention {
    pub fn new(store: Store, runs: Runs, host: Arc<dyn Host>) -> Retention {
        Retention {
            repo: RunsRepo::new(store.clone()),
            store,
            runs,
            host,
        }
    }

    /// Prunes every [`PRUNE_EVERY`] (`every`), the first time right away.
    pub fn start(&self, every: Duration) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                if let Err(err) = this.prune().await {
                    tracing::error!(%err, "could not prune Run directories");
                }
                tokio::time::sleep(every).await;
            }
        });
    }

    /// Prunes once; returns the ids of the Runs whose directories went.
    pub async fn prune(&self) -> anyhow::Result<Vec<String>> {
        let days = settings::load(&self.store).await?.retention_days;
        let due = self.repo.prune_candidates(KEEP_NEWEST, days).await?;
        // A Run the scheduler still supervises is never pruned, whatever
        // its row says.
        let live: Vec<String> = self.runs.live().into_iter().map(|r| r.id).collect();
        let mut pruned = Vec::new();
        for id in due.into_iter().filter(|id| !live.contains(id)) {
            if let Err(err) = self.host.remove_run_dir(&id).await {
                tracing::warn!(run = %id, %err, "could not prune a Run directory");
                continue;
            }
            self.runs.mark_logs_pruned(&id).await?;
            tracing::info!(run = %id, "pruned a Run directory");
            pruned.push(id);
        }
        Ok(pruned)
    }
}
