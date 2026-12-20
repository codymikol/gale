//! The **No Linux builder** Host precondition (R-PRE-7, ADR 0004).
//!
//! gale checks that the Host can build Linux derivations by realizing a
//! trivial one at startup, every [`RECHECK_EVERY`] and before each Prepare.
//! On a miss the Host is No Linux builder: nothing Prepares or launches,
//! queued Prepares wait without spending a retry, and live Runs are left
//! alone. It clears on its own once a check passes.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::host::Host;

/// How often gale checks again, whatever the last check found.
pub const RECHECK_EVERY: Duration = Duration::from_secs(5 * 60);

/// What the last check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builder {
    /// Not checked yet.
    Unknown,
    Available,
    /// No Linux builder.
    Missing,
}

/// The Linux builder check of one Host. Cheap to clone.
#[derive(Clone)]
pub struct LinuxBuilder {
    host: Arc<dyn Host>,
    state: Arc<watch::Sender<Builder>>,
}

impl LinuxBuilder {
    pub fn new(host: Arc<dyn Host>) -> LinuxBuilder {
        LinuxBuilder {
            host,
            state: Arc::new(watch::channel(Builder::Unknown).0),
        }
    }

    /// Checks now, records what it found and says whether a builder is
    /// available.
    pub async fn check(&self) -> bool {
        let found = match self.host.check_linux_builder().await {
            Ok(()) => Builder::Available,
            Err(err) => {
                tracing::warn!(host = self.host.name(), %err, "the Host has no Linux builder");
                Builder::Missing
            }
        };
        self.state.send_if_modified(|state| {
            let changed = *state != found;
            *state = found;
            changed
        });
        found == Builder::Available
    }

    /// What the last check found.
    pub fn state(&self) -> Builder {
        *self.state.borrow()
    }

    /// Whether the last check missed. Launches must not happen while it did.
    pub fn missing(&self) -> bool {
        self.state() == Builder::Missing
    }

    /// Changes of [`LinuxBuilder::state`].
    pub fn changes(&self) -> watch::Receiver<Builder> {
        self.state.subscribe()
    }

    /// Checks now and then every `every`, for as long as gale runs.
    pub fn start(&self, every: Duration) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                this.check().await;
                tokio::time::sleep(every).await;
            }
        });
    }
}
