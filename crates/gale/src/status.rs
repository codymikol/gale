//! gale's `status` snapshot (R-API-1), served by `GET /api/status` and
//! carried on the state stream, and each Forge's `forge` snapshot, carried on
//! the stream only.

use serde::Serialize;

use crate::admission::walk::{Held, Placed};
use crate::app::AppState;
use crate::capacity::{Measurement, Runtime};
use crate::credential::{self, CredentialKind, View};
use crate::forge::Forge;
use crate::poll::{Health, PollState, Poller};
use crate::secrets::{Name, Scope, SecretsError};
use crate::settings;
use crate::spindrift::FORGE_SECRET;
use crate::store::StoreError;

/// The status document. Later tickets keep growing it (live Run Footprints,
/// the Prepare reservation, held Capacity), and call
/// [`AppState::refresh_status`] whenever something it holds changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    /// gale's own version.
    pub version: &'static str,
    /// The database's schema version.
    pub schema: u32,
    /// Capacity and conditions per Host. v1 has one, `local`.
    pub hosts: Vec<HostStatus>,
    /// gale as a whole is Paused: nothing new launches (G-2).
    pub paused: bool,
}

/// One Host's Capacity and conditions.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostStatus {
    pub name: &'static str,
    /// The runtime Capacity was measured from; `None` when none answered.
    pub runtime: Option<Runtime>,
    /// The measured Capacity: the runtime's total minus the 512 MiB reserve.
    pub measured_bytes: Option<u64>,
    /// The Capacity in force: the Operator's figure, else the measured one.
    /// `None` when there is neither.
    pub capacity_bytes: Option<u64>,
    pub capacity_source: CapacitySource,
    /// The sum of the live Runs' Footprints, the Prepare reservation and
    /// held Capacity.
    pub used_bytes: u64,
    /// The Prepare running on this Host, holding the Prepare reservation
    /// against Capacity (R-PRE-3).
    pub prepare: Option<PrepareUse>,
    /// Each live Run and its Footprint.
    pub runs: Vec<RunUse>,
    /// Capacity held for the front candidate, naming it (R-ADM-5).
    pub held: Option<Held>,
    /// The last admission pass's candidates in walk order, each with its
    /// position, Kind, tier, Footprint and verdict (R-ADM-4, R-WEB-4).
    pub candidates: Vec<Placed>,
    /// Host conditions, each with a sentence for the app (R-WEB-9).
    pub conditions: Vec<Condition>,
    /// Why launches are paused on this Host after a Run exited 5
    /// (host-tainted, R-RUN-5); `None` when they are not. gale-wide Resume
    /// lifts it.
    pub tainted: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapacitySource {
    Measured,
    Operator,
}

/// A live Run's share of Capacity.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunUse {
    pub run: String,
    pub consumer: String,
    pub issue: u64,
    pub footprint_bytes: u64,
}

/// The running Prepare's share of Capacity.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrepareUse {
    pub consumer: String,
    pub sha: String,
    pub reservation_bytes: u64,
}

/// Something wrong with a Host, in words.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Condition {
    pub code: &'static str,
    pub sentence: String,
}

/// One stored Forge as the stream has it (R-FRG-3).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForgeStatus {
    pub name: String,
    /// Where its web pages are.
    pub base_url: String,
    pub health: ForgeHealth,
    /// The wait between its polls.
    pub interval_seconds: u64,
    /// Whether that wait is longer than usual to stay within a rate limit.
    pub stretched: bool,
    /// How many Consumers it has.
    pub consumers: usize,
    /// Its gale credential: kind, source and health, never a token.
    pub credential: View,
    /// Whether the gale credential and Runs' `GH_TOKEN` are one token.
    pub shared_token: bool,
    /// How polling it is going, and why it stopped if it did (R-POL-5).
    pub poll: Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeHealth {
    Polling,
    CredentialFailing,
    NoConsumers,
}

impl ForgeStatus {
    /// The snapshot of `poller`'s Forge as it stands now.
    pub async fn current(state: &AppState, poller: &Poller) -> anyhow::Result<ForgeStatus> {
        let forge = poller.forge();
        let consumers = state.consumers.list().await?;
        let consumers = consumers.iter().filter(|c| c.forge == forge.name()).count();
        let credential = forge.view().await?;
        let poll = poller.health();
        let health = if consumers == 0 {
            ForgeHealth::NoConsumers
        } else if poll.state == PollState::Stopped
            || matches!(
                credential.status,
                credential::Health::Missing | credential::Health::Failed
            )
        {
            // Both: a failed test says so before any poll does, and a stopped
            // poll holds launches until the next one, whatever a test says.
            ForgeHealth::CredentialFailing
        } else {
            ForgeHealth::Polling
        };
        let shared_token = shared_token(state, forge, &credential).await?;
        Ok(ForgeStatus {
            name: forge.name().to_owned(),
            base_url: forge.base_url().to_owned(),
            health,
            interval_seconds: forge.next_interval().as_secs(),
            stretched: forge.stretched(),
            consumers,
            credential,
            shared_token,
            poll,
        })
    }
}

/// Never runs a Command or reads a Value: this is on the snapshot's path.
async fn shared_token(
    state: &AppState,
    forge: &dyn Forge,
    credential: &View,
) -> anyhow::Result<bool> {
    if credential.kind != Some(CredentialKind::Token) {
        return Ok(false);
    }
    let name = Name::parse(FORGE_SECRET).expect("GH_TOKEN is a valid name");
    let scope = Scope::Forge(forge.name().to_owned());
    let entry = match state.secrets.entry(&scope, &name).await {
        Err(SecretsError::NotFound) => return Ok(false),
        entry => entry?,
    };
    let same_command = entry.command.is_some() && entry.command == credential.command;
    let held = forge.held_token();
    let same_value = held.is_some() && held == state.secrets.cached(&scope, &name);
    Ok(same_command || same_value)
}

impl Status {
    /// The status as it stands now.
    pub async fn current(state: &AppState) -> Result<Status, StoreError> {
        let settings = settings::load(&state.store).await?;
        let paused = settings::paused(&state.store).await?;
        let tainted = settings::tainted(&state.store).await?;
        let measured = state.meter.latest();
        let mut conditions = Vec::new();
        if let Some(why) = &tainted {
            conditions.push(Condition {
                code: "host_tainted",
                sentence: format!(
                    "Host tainted: {why} gale launches nothing on this Host until you fix it \
                     and Resume all. Runs already going carry on."
                ),
            });
        }
        if paused {
            conditions.push(Condition {
                code: "paused",
                sentence: "gale is Paused: nothing new launches until you Resume it. Runs \
                           already going carry on."
                    .into(),
            });
        }
        if measured == Measurement::NoRuntime {
            conditions.push(Condition {
                code: "no_container_runtime",
                sentence: "gale found no container runtime on this Host: it looked for podman, \
                           docker, nerdctl and bwrap."
                    .into(),
            });
        }
        if state.linux_builder.missing() {
            conditions.push(Condition {
                code: "no_linux_builder",
                sentence: "No Linux builder: this Host cannot build Linux software, so gale \
                           Prepares and launches nothing here until it can. Runs already going \
                           are left alone, and gale checks again every 5 minutes."
                    .into(),
            });
        }
        let prepare = state.prepares.running().map(|(consumer, sha)| PrepareUse {
            consumer,
            sha,
            reservation_bytes: settings.prepare_reservation_bytes,
        });
        let runs: Vec<RunUse> = state
            .runs
            .live()
            .into_iter()
            .map(|r| RunUse {
                run: r.id,
                consumer: r.consumer,
                issue: r.issue,
                footprint_bytes: r.footprint_bytes,
            })
            .collect();
        let runs_bytes: u64 = runs.iter().map(|r| r.footprint_bytes).sum();
        let walk = state.admission.last();
        let held_bytes = walk.held.as_ref().map_or(0, |h| h.bytes);
        let local = HostStatus {
            name: "local",
            runtime: measured.runtime(),
            measured_bytes: measured.capacity_bytes(),
            capacity_bytes: settings.capacity_bytes.or(measured.capacity_bytes()),
            capacity_source: if settings.capacity_bytes.is_some() {
                CapacitySource::Operator
            } else {
                CapacitySource::Measured
            },
            used_bytes: runs_bytes
                + prepare.as_ref().map_or(0, |p| p.reservation_bytes)
                + held_bytes,
            prepare,
            runs,
            held: walk.held,
            candidates: walk.candidates,
            conditions,
            tainted,
        };
        Ok(Status {
            version: env!("CARGO_PKG_VERSION"),
            schema: state.store.schema_version().await?,
            hosts: vec![local],
            paused,
        })
    }
}
