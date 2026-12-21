//! **Runs**: gale's unit of work (R-RUN-3, R-SUP-1 to R-SUP-4, ADR 0006).
//!
//! # The Run model
//!
//! A Run is one issue of one Consumer, worked under one Kind by one
//! spindrift child pinned to the Consumer's newest Prepared revision. Its
//! row in `runs` is kept forever; its id is a ULID, which also names its
//! directory on the Host. Its [`RunState`]:
//!
//! ```text
//! starting ──► running ──► gating ──► settled(complete | failed | recoverable | ambiguous)
//!    │            └ phase: initial, fix-pass-N, conflict-resolve (from `box` records)
//!    ├──► declined        (any other exit before a Box: spindrift did not take it)
//!    └──► startup_failed  (the flake broken or providing no spindrift, or the
//!                          third decline of the issue in a row; gale labels it
//!                          agent-startup-failed)
//! any live ──► cancelled (exit 7) | lost (wrapper gone with no exit_code)
//! ```
//!
//! A spindrift that exits after its Box without a `settled` record ended,
//! so it is not Lost: it settles `ambiguous`, as gale cannot tell how.
//!
//! gale owns `starting` and every ending that is not `settled`; it observes
//! `running` (a `box` record), `gating` (a `ci_wait` record, or a `recover`
//! box) and the outcome (the `settled` record) from the fd-3 report. The
//! outcome never comes from the exit code. The state stays live until the
//! Run's `exit_code` exists, so a Run counts against Capacity until its
//! process is gone. A failed, recoverable or ambiguous outcome takes its
//! reason from the Dispatch Record named by `record_id`, else the
//! `settled` note.
//!
//! # Supervision
//!
//! [`Runs::launch`] resolves the Secrets the Run needs, records the Run as
//! `starting`, and hands the Host a fully resolved [`LaunchSpec`]. A
//! supervisor task per live Run then calls [`Host::observe`] every
//! `observe_every`: it reads `exit_code` first, then `report.jsonl` from
//! the saved offset through a [`Tail`], applies the records, and saves the
//! offset. On startup, [`Runs::start`] supervises every live Run again from
//! its saved offset, so exit detection is the same before and after a
//! restart; [`Runs::stop`] (on the App's drop) makes a stopping gale let
//! go without ending anything. A Lost Run's leftover Box container is
//! removed through [`Host::remove_box`] and its labels are left alone
//! (R-REC-3). A Run whose wrapper pid now belongs to another process (its
//! start time differs, or the host rebooted) is gone, hence Lost.
//!
//! A missing Box image is not the Consumer's fault (R-SUP-5, R-SUP-6): a
//! Run that exits 1 with an empty report and spindrift's missing-image
//! text, or whose image a probe before launch (bwrap, recover) does not
//! find, stays `starting` with no process while gale probes the runtime,
//! Prepares its pinned revision again ([`Prepares::prepare_again`]) and
//! launches it again in the same Run directory. A second miss right after
//! that is a Startup failure.
//!
//! # Startup failures (R-RUN-4, R-RUN-5, ADR 0002)
//!
//! Every `startup_failed` ending is a Startup failure. The Consumer's first
//! in a row gets its issue labelled `agent-startup-failed` (a
//! [`LabelSwap`] on [`Runs::label_swaps`], which app.rs carries out); the
//! second makes the Consumer Unhealthy instead, until Resume. The third
//! decline in a row of one issue ends `startup_failed`. A Run that gets its
//! Box resets both counts; both live in SQLite. Exit 5 (host-tainted)
//! pauses launches host-wide until gale-wide Resume, and is neither a
//! decline nor a Startup failure.
//!
//! Every change is published as a `run` snapshot and announced on
//! [`Runs::changes`] with the Consumer's name, which app.rs turns into a
//! Queue republish, a `status` refresh and (when a Run ended) an admission
//! pass.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use tokio::sync::broadcast;

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::consumers::ASSUMED_MEMORY_LIMIT;
use crate::credential::{AppForge, Credential};
use crate::events::{Events, Kind};
use crate::host::{
    BoxSpec, Host, HostFailure, ImageSpec, LaunchSpec, OBSERVE_LIMIT, Observed, RunProcess, Signal,
    SignalFailure,
};
use crate::poll::QueueKind;
use crate::prepare::{self, PreparedRevision, Prepares};
use crate::report::{Record, SettledState, Tail};
use crate::revision::KEY as REVISION;
use crate::revision::short;
use crate::run_log;
use crate::secrets::{Name, Resolved, Scope, Secret, Secrets, SecretsError};
use crate::settings;
use crate::spindrift;
use crate::store::{Store, StoreError};

/// How often a live Run's directory is looked at.
pub const OBSERVE_EVERY: Duration = Duration::from_secs(1);

/// How long a Cancel may take before Force kill is offered (R-RUN-6).
pub const CANCEL_TIMEOUT: Duration = Duration::from_secs(120);

/// The pause between Cancel's two SIGTERMs, so spindrift sees two.
pub const SIGNAL_GAP: Duration = Duration::from_millis(500);

/// The most Runs one `GET /api/runs` page holds.
pub const MAX_PAGE: u32 = 200;

/// gale's overlay on a live Run (R-RUN-3): the signals the Operator sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlay {
    /// One SIGTERM: spindrift drains and settles.
    Stopping,
    /// Two SIGTERMs: spindrift aborts and releases the issue.
    Cancelling,
}

impl Overlay {
    pub fn as_str(self) -> &'static str {
        match self {
            Overlay::Stopping => "stopping",
            Overlay::Cancelling => "cancelling",
        }
    }

    fn parse(text: &str) -> Option<Overlay> {
        match text {
            "stopping" => Some(Overlay::Stopping),
            "cancelling" => Some(Overlay::Cancelling),
            _ => None,
        }
    }
}

/// A control the Operator can use on a Run now (R-RUN-6, R-WEB-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Stop,
    Cancel,
    ForceKill,
    Retry,
    /// Launch `spindrift recover <N>` now: the Run failed with its work
    /// still there to land.
    Recover,
}

/// A Run's state (R-RUN-3). The overlays (stopping, cancelling) are
/// [`Overlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Starting,
    Running,
    Gating,
    Settled,
    Declined,
    StartupFailed,
    Cancelled,
    Lost,
}

impl RunState {
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Starting => "starting",
            RunState::Running => "running",
            RunState::Gating => "gating",
            RunState::Settled => "settled",
            RunState::Declined => "declined",
            RunState::StartupFailed => "startup_failed",
            RunState::Cancelled => "cancelled",
            RunState::Lost => "lost",
        }
    }

    pub fn parse(text: &str) -> Option<RunState> {
        Some(match text {
            "starting" => RunState::Starting,
            "running" => RunState::Running,
            "gating" => RunState::Gating,
            "settled" => RunState::Settled,
            "declined" => RunState::Declined,
            "startup_failed" => RunState::StartupFailed,
            "cancelled" => RunState::Cancelled,
            "lost" => RunState::Lost,
            _ => return None,
        })
    }

    /// Whether the Run's process is still going and counts against
    /// Capacity.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            RunState::Starting | RunState::Running | RunState::Gating
        )
    }
}

/// The word a Run's row shows (R-WEB-3): its outcome once settled, its
/// overlay while live, else its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Starting,
    Running,
    Gating,
    Stopping,
    Cancelling,
    Complete,
    Failed,
    Recoverable,
    Ambiguous,
    Declined,
    StartupFailed,
    Cancelled,
    Lost,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Starting => "starting",
            Status::Running => "running",
            Status::Gating => "gating",
            Status::Stopping => "stopping",
            Status::Cancelling => "cancelling",
            Status::Complete => "complete",
            Status::Failed => "failed",
            Status::Recoverable => "recoverable",
            Status::Ambiguous => "ambiguous",
            Status::Declined => "declined",
            Status::StartupFailed => "startup_failed",
            Status::Cancelled => "cancelled",
            Status::Lost => "lost",
        }
    }

    fn of(state: RunState, outcome: Option<SettledState>, overlay: Option<Overlay>) -> Status {
        match (state, outcome, overlay) {
            (RunState::Settled, Some(SettledState::Complete), _) => Status::Complete,
            (RunState::Settled, Some(SettledState::Failed), _) => Status::Failed,
            (RunState::Settled, Some(SettledState::Recoverable), _) => Status::Recoverable,
            (RunState::Settled, _, _) => Status::Ambiguous,
            (_, _, Some(Overlay::Stopping)) => Status::Stopping,
            (_, _, Some(Overlay::Cancelling)) => Status::Cancelling,
            (RunState::Starting, _, _) => Status::Starting,
            (RunState::Running, _, _) => Status::Running,
            (RunState::Gating, _, _) => Status::Gating,
            (RunState::Declined, _, _) => Status::Declined,
            (RunState::StartupFailed, _, _) => Status::StartupFailed,
            (RunState::Cancelled, _, _) => Status::Cancelled,
            (RunState::Lost, _, _) => Status::Lost,
        }
    }

    /// Whether a Run that ended with it can be Retried (R-RUN-6).
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Status::Failed | Status::Ambiguous | Status::StartupFailed
        )
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The `run` snapshot (R-API-1) and `GET /api/runs/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Run {
    pub id: String,
    /// The Consumer's name; kept after the Consumer is removed (R-CON-7).
    pub consumer: String,
    pub host: String,
    pub kind: QueueKind,
    pub issue: u64,
    /// The issue's title when gale picked it.
    pub title: String,
    /// The Prepared revision the Run is pinned to.
    pub sha: String,
    /// Who launched it.
    pub actor: Actor,
    pub footprint_bytes: u64,
    pub state: RunState,
    /// The signals the Operator sent a live Run.
    pub overlay: Option<Overlay>,
    /// The word a row shows (R-WEB-3): the outcome once settled, the
    /// overlay while live, else the state.
    pub status: Status,
    /// The controls its status allows now (R-RUN-6); Force kill only once
    /// a Cancel has taken longer than the Cancel timeout.
    pub controls: Vec<Control>,
    /// Whether the Run's process is still going.
    pub live: bool,
    /// The current Box pass: `initial`, `fix-pass-N`, `conflict-resolve`.
    pub phase: Option<String>,
    /// The `settled` record's state.
    pub outcome: Option<SettledState>,
    /// Why it ended as it did, as a sentence.
    pub reason: Option<String>,
    pub pr_url: Option<String>,
    /// The Dispatch Record spindrift keeps for it.
    pub record_id: Option<String>,
    /// spindrift's exit status, once it exited.
    pub exit_code: Option<i32>,
    pub created_at: String,
    pub ended_at: Option<String>,
    /// Whether retention removed the Run's directory (R-PKG-4): its row
    /// stays, its logs are gone.
    pub logs_pruned: bool,
    /// Whether a `box` record was seen: spindrift claimed the issue.
    #[serde(skip)]
    pub boxed: bool,
    #[serde(skip)]
    pub report_offset: u64,
    #[serde(skip)]
    pub process: Option<RunProcess>,
    /// When the overlay was set, in Unix milliseconds.
    #[serde(skip)]
    pub overlay_ms: Option<i64>,
    /// The Cancel timeout has passed: Force kill is offered.
    #[serde(skip)]
    pub overdue: bool,
    /// The Operator SIGKILLed it.
    #[serde(skip)]
    pub force_killed: bool,
    /// It settled failed with an outbox bundle or an open PR left: Recover
    /// is offered (R-RUN-6).
    #[serde(skip)]
    pub salvage: bool,
    /// gale Prepared its revision again for a missing Box image: a second
    /// miss is a Startup failure (R-SUP-5).
    #[serde(skip)]
    pub reprepared: bool,
}

impl Run {
    fn refresh_status(&mut self) {
        self.live = self.state.is_live();
        if !self.live {
            self.overlay = None;
        }
        self.status = Status::of(self.state, self.outcome, self.overlay);
        self.controls = match (self.live, self.overlay) {
            (true, None) => vec![Control::Stop, Control::Cancel],
            (true, Some(Overlay::Stopping)) => vec![Control::Cancel],
            (true, Some(Overlay::Cancelling)) if self.overdue && !self.force_killed => {
                vec![Control::ForceKill]
            }
            (true, Some(Overlay::Cancelling)) => Vec::new(),
            (false, _) => {
                let mut controls = Vec::new();
                if self.status.retryable() {
                    controls.push(Control::Retry);
                }
                if self.salvage && self.outcome == Some(SettledState::Failed) {
                    controls.push(Control::Recover);
                }
                controls
            }
        };
    }

    /// The row's second line for a live Run.
    pub fn describe(&self) -> String {
        let phase = self
            .phase
            .as_deref()
            .map(|p| format!(" ({p})"))
            .unwrap_or_default();
        match self.overlay {
            Some(Overlay::Stopping) => {
                return "Stopping: spindrift is letting its Box finish and settle.".into();
            }
            Some(Overlay::Cancelling) if self.force_killed => {
                return "Cancelling: gale force-killed spindrift.".into();
            }
            Some(Overlay::Cancelling) => {
                return "Cancelling: spindrift is aborting its Box and releasing the issue.".into();
            }
            None => {}
        }
        match self.state {
            RunState::Starting => self
                .reason
                .clone()
                .unwrap_or_else(|| "Starting: spindrift is being launched.".into()),
            RunState::Running => format!("Running{phase}: spindrift's Box is working on it."),
            RunState::Gating => match &self.pr_url {
                Some(pr) => format!("Gating: waiting on CI for {pr}."),
                None => "Gating: spindrift is landing its work.".into(),
            },
            _ => self.reason.clone().unwrap_or_default(),
        }
    }
}

const COLUMNS: &str = "id, consumer, host, kind, issue, title, sha, actor, footprint_bytes, \
     state, phase, outcome, reason, pr_url, record_id, boxed, pid, pid_start, wrapper_pid, \
     wrapper_start, report_offset, exit_code, created_at, ended_at, logs_pruned, overlay, \
     overlay_ms, force_killed, salvage, reprepared";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Run> {
    let state: String = row.get(9)?;
    let outcome: Option<String> = row.get(11)?;
    let wrapper_pid: Option<u32> = row.get(18)?;
    let mut run = Run {
        id: row.get(0)?,
        consumer: row.get(1)?,
        host: row.get(2)?,
        kind: QueueKind::parse(&row.get::<_, String>(3)?).unwrap_or(QueueKind::Dispatch),
        issue: row.get::<_, i64>(4)? as u64,
        title: row.get(5)?,
        sha: row.get(6)?,
        actor: Actor::parse(&row.get::<_, String>(7)?).unwrap_or(Actor::Gale),
        footprint_bytes: row.get::<_, i64>(8)? as u64,
        state: RunState::parse(&state).unwrap_or(RunState::Lost),
        overlay: row
            .get::<_, Option<String>>(25)?
            .as_deref()
            .and_then(Overlay::parse),
        overlay_ms: row.get(26)?,
        overdue: false,
        force_killed: row.get(27)?,
        salvage: row.get(28)?,
        reprepared: row.get(29)?,
        controls: Vec::new(),
        status: Status::Starting,
        live: false,
        phase: row.get(10)?,
        outcome: outcome.as_deref().and_then(SettledState::parse),
        reason: row.get(12)?,
        pr_url: row.get(13)?,
        record_id: row.get(14)?,
        boxed: row.get(15)?,
        process: wrapper_pid
            .map(|wrapper_pid| -> rusqlite::Result<RunProcess> {
                Ok(RunProcess {
                    run: row.get(0)?,
                    pid: row.get(16)?,
                    pid_start: row.get(17)?,
                    wrapper_pid,
                    wrapper_start: row.get(19)?,
                })
            })
            .transpose()?,
        report_offset: row.get::<_, i64>(20)? as u64,
        exit_code: row.get(21)?,
        created_at: row.get(22)?,
        ended_at: row.get(23)?,
        logs_pruned: row.get(24)?,
    };
    run.refresh_status();
    Ok(run)
}

/// What [`Runs::launch`] needs to know about the pick.
#[derive(Debug, Clone)]
pub struct Launch {
    pub consumer: String,
    pub kind: QueueKind,
    pub issue: u64,
    pub title: String,
    pub prepared: PreparedRevision,
    pub footprint_bytes: u64,
    pub actor: Actor,
    /// gale recovers an `agent-failed` issue on its own: counts towards
    /// the automatic recover cap (R-REC-1).
    pub failed_recover: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RunsError {
    #[error("no such Run")]
    NotFound,
    /// A Secret the Run needs did not resolve (R-SEC-3): nothing launched.
    #[error("{0}")]
    SecretsUnavailable(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
}

/// Why gale did not launch a Run again after its Box image went missing
/// (R-SUP-5). Each message is a sentence.
#[derive(Debug)]
enum Relaunch {
    /// The image is still missing right after a re-Prepare: a Startup
    /// failure.
    StillMissing(String),
    /// The runtime did not answer, the re-Prepare failed, or a Secret did
    /// not resolve: not the Consumer's fault, so not a Startup failure.
    NotRelaunched(String),
}

impl From<String> for Relaunch {
    fn from(why: String) -> Relaunch {
        Relaunch::NotRelaunched(why)
    }
}

/// Why a Run control did nothing (R-API-3). Each message is a sentence.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("no such Run")]
    NotFound,
    /// It ended, or has no process to signal yet.
    #[error("{0}")]
    NotRunning(String),
    /// The control would repeat a signal already sent.
    #[error("{0}")]
    AlreadySignalled(String),
    /// Force kill without a Cancel first.
    #[error("{0}")]
    NotCancelling(String),
    /// Force kill before the Cancel timeout.
    #[error("{0}")]
    TooSoon(String),
    /// Its pid is gone or is another process now (R-SUP-4).
    #[error("{0}")]
    PidMismatch(String),
    /// Retry on a Run that did not fail.
    #[error("{0}")]
    NotRetryable(String),
    /// Recover on a Run that did not fail with its work left to land.
    #[error("{0}")]
    NotRecoverable(String),
    /// The issue has a live Run.
    #[error("{0}")]
    IssueLive(String),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// How the Run controls are timed.
#[derive(Debug, Clone, Copy)]
pub struct ControlTiming {
    /// How long a Cancel may take before Force kill is offered.
    pub cancel_timeout: Duration,
    /// The pause between Cancel's two SIGTERMs.
    pub signal_gap: Duration,
}

impl Default for ControlTiming {
    fn default() -> ControlTiming {
        ControlTiming {
            cancel_timeout: CANCEL_TIMEOUT,
            signal_gap: SIGNAL_GAP,
        }
    }
}

/// A filter for `GET /api/runs`.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub consumer: Option<String>,
    /// One issue's Runs (of any Consumer, unless `consumer` is given too).
    pub issue: Option<u64>,
    /// A state or a status word (`settled`, `complete`, `running`…).
    pub state: Option<String>,
    pub kind: Option<String>,
    /// Only Runs older than this id (the cursor).
    pub before: Option<String>,
    pub limit: u32,
}

/// A change to a Run, announced on [`Runs::changes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub consumer: String,
    pub run: String,
    /// The Run ended with this change.
    pub ended: bool,
    /// It ended after the Operator's Stop, Cancel or Force kill.
    pub by_operator: bool,
}

/// Automatic recovers of one issue in a row after which gale stops
/// recovering it on its own (R-REC-1, ADR 0002).
pub const AUTO_RECOVERS: u32 = 3;

/// How many issues whose latest Run ended each Consumer's Queue shows
/// (R-WEB-3), the most recent.
pub const ENDED_ROWS: usize = 100;

/// Declines in a row of one issue that make a Startup failure (R-RUN-4).
pub const DECLINES: u32 = 3;

/// Startup failures in a row that make a Consumer Unhealthy (R-RUN-5).
pub const UNHEALTHY_AFTER: u32 = 2;

/// What an ending did to the Startup-failure counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counted {
    /// The Consumer's first Startup failure in a row: label the issue.
    Label,
    /// Its second: the Consumer is now Unhealthy, and no issue is labelled.
    Unhealthy,
    /// The Consumer was Unhealthy already (a Run launched before it was).
    AlreadyUnhealthy,
}

/// A Startup failure's label swap (ADR 0002): `agent-startup-failed` on,
/// the labels that put the issue in its Queue off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelSwap {
    pub consumer: String,
    pub run: String,
    pub issue: u64,
    pub remove: Vec<String>,
}

struct Inner {
    label_swaps: broadcast::Sender<LabelSwap>,
    store: Store,
    events: Events,
    host: Arc<dyn Host>,
    secrets: Secrets,
    observe_every: Duration,
    timing: ControlTiming,
    /// Held while a control signals a Run, so two never interleave.
    controlling: tokio::sync::Mutex<()>,
    /// Every live Run, by id.
    live: Mutex<HashMap<String, Run>>,
    /// The Secret names each live Run was given, dropped from the cache on
    /// an ending that looks like an auth failure (R-SEC-2).
    resolved: Mutex<HashMap<String, Vec<(Scope, Name)>>>,
    /// Held while launching, and while a Consumer is removed, so no Run
    /// starts for a Consumer on its way out.
    launching: tokio::sync::Mutex<()>,
    prepares: Prepares,
    changes: broadcast::Sender<Change>,
    /// Each issue's latest Run once it ended, by (Consumer, issue): the
    /// rows of issues no Queue list holds any more (R-WEB-3). At most
    /// [`ENDED_ROWS`] per Consumer, the most recent.
    ended: Mutex<HashMap<(String, u64), Run>>,
    /// Set once this gale stops: its supervisors let go of their Runs, which
    /// live on for the next gale to adopt.
    stopped: tokio::sync::watch::Sender<bool>,
    /// The gale credential, for App-backed Runs' Forge credential (R-SEC-6).
    credential: Option<Credential>,
}

/// A Run's resolved Secret env, the names to unset, the entries resolved,
/// and the App installation token file for `--gh-token-refresh-file`.
type Resolution = (
    Vec<(String, Secret)>,
    Vec<String>,
    Vec<(Scope, Name)>,
    Option<PathBuf>,
);

/// Every Run on the `local` Host. Cheap to clone.
#[derive(Clone)]
pub struct Runs {
    inner: Arc<Inner>,
}

impl Runs {
    pub fn new(
        store: Store,
        events: Events,
        host: Arc<dyn Host>,
        secrets: Secrets,
        prepares: Prepares,
        observe_every: Duration,
        timing: ControlTiming,
    ) -> Runs {
        Runs {
            inner: Arc::new(Inner {
                label_swaps: broadcast::channel(256).0,
                store,
                events,
                host,
                secrets,
                observe_every,
                timing,
                controlling: tokio::sync::Mutex::new(()),
                live: Mutex::default(),
                resolved: Mutex::default(),
                launching: tokio::sync::Mutex::new(()),
                prepares,
                changes: broadcast::channel(1024).0,
                ended: Mutex::default(),
                stopped: tokio::sync::watch::Sender::new(false),
                credential: None,
            }),
        }
    }

    /// Gives Runs of an owner the App installation covers its installation
    /// token as their Forge credential, unless the Consumer has its own
    /// `GH_TOKEN` (R-SEC-6). Call it before cloning the handle.
    pub fn with_credential(mut self, credential: Credential) -> Runs {
        Arc::get_mut(&mut self.inner)
            .expect("with_credential is called before Runs is shared")
            .credential = Some(credential);
        self
    }

    /// The App's installation token for the Consumer's Runs: `None` when
    /// the Consumer has its own `GH_TOKEN`, or the credential is not an App
    /// with an installation for its owner.
    async fn app_forge(&self, consumer: &str) -> Result<Option<AppForge>, RunsError> {
        let Some(credential) = &self.inner.credential else {
            return Ok(None);
        };
        let name = Name::parse(spindrift::FORGE_SECRET).expect("a valid name");
        match self
            .inner
            .secrets
            .entry(&Scope::Consumer(consumer.to_owned()), &name)
            .await
        {
            Ok(_) => return Ok(None),
            Err(SecretsError::NotFound) => {}
            Err(err) => return Err(err.into()),
        }
        let owned = consumer.to_owned();
        let repo = self
            .inner
            .store
            .call(move |conn| {
                conn.query_row("SELECT repo FROM consumers WHERE name = ?1", [owned], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
            })
            .await?
            .unwrap_or_default();
        let owner = crate::consumers::Repo::owner_of(&repo);
        match credential.app_forge(owner).await? {
            Ok(app) => Ok(app),
            Err(failure) => Err(RunsError::SecretsUnavailable(format!(
                "the Forge credential, {failure}"
            ))),
        }
    }

    /// Supervises every live Run again (adoption, ADR 0006). A Run that
    /// never got as far as a process is Lost.
    pub async fn start(&self) -> Result<(), StoreError> {
        let ended: Vec<Run> = self
            .inner
            .store
            .call(|conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs r WHERE state NOT IN ('starting', 'running', \
                     'gating') AND id = (SELECT MAX(id) FROM runs r2 \
                     WHERE r2.consumer = r.consumer AND r2.issue = r.issue) ORDER BY id"
                ))?
                .query_map([], from_row)?
                .collect()
            })
            .await?;
        for run in ended {
            self.keep_ended(run);
        }
        let live: Vec<Run> = self
            .inner
            .store
            .call(|conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs WHERE state IN ('starting', 'running', 'gating') \
                     ORDER BY id"
                ))?
                .query_map([], from_row)?
                .collect()
            })
            .await?;
        for run in live {
            self.inner
                .live
                .lock()
                .unwrap()
                .insert(run.id.clone(), run.clone());
            self.publish(&run);
            match run.process.clone() {
                Some(process) => self.supervise(run.id.clone(), process, run.report_offset),
                None => {
                    let this = self.clone();
                    tokio::spawn(async move {
                        this.end(
                            &run.id,
                            RunState::Lost,
                            Some("gale stopped before it finished launching this Run.".to_owned()),
                            None,
                        )
                        .await;
                    });
                }
            }
        }
        Ok(())
    }

    /// Stops supervising, leaving every Run as it is recorded (gale is
    /// going away; the next start adopts them). Nothing ends a Run after
    /// this.
    pub fn stop(&self) {
        self.inner.stopped.send_replace(true);
    }

    fn stopped(&self) -> bool {
        *self.inner.stopped.borrow()
    }

    /// Sleeps one observation interval; false once stopped.
    async fn pause(&self) -> bool {
        let mut stopped = self.inner.stopped.subscribe();
        tokio::select! {
            _ = tokio::time::sleep(self.inner.observe_every) => !self.stopped(),
            _ = stopped.wait_for(|s| *s) => false,
        }
    }

    /// Every change, as it happens.
    pub fn changes(&self) -> broadcast::Receiver<Change> {
        self.inner.changes.subscribe()
    }

    /// Holds off launches until dropped (Consumer removal, admission).
    pub async fn hold_launches(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.inner.launching.lock().await
    }

    /// Every live Run, oldest first.
    pub fn live(&self) -> Vec<Run> {
        let mut out: Vec<Run> = self.inner.live.lock().unwrap().values().cloned().collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Whether Run `id` is live.
    pub fn is_live(&self, id: &str) -> bool {
        self.inner.live.lock().unwrap().contains_key(id)
    }

    /// The Consumer's live Runs, oldest first.
    pub fn live_for(&self, consumer: &str) -> Vec<Run> {
        self.live()
            .into_iter()
            .filter(|r| r.consumer == consumer)
            .collect()
    }

    /// The Consumer's issues whose latest Run ended, with that Run, oldest
    /// first (R-WEB-3).
    pub fn ended_for(&self, consumer: &str) -> Vec<Run> {
        let mut out: Vec<Run> = self
            .inner
            .ended
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.consumer == consumer)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Keeps `run` as its issue's latest ended Run, dropping the
    /// Consumer's oldest past [`ENDED_ROWS`].
    fn keep_ended(&self, run: Run) {
        let mut ended = self.inner.ended.lock().unwrap();
        let consumer = run.consumer.clone();
        ended.insert((consumer.clone(), run.issue), run);
        let mut mine: Vec<(String, (String, u64))> = ended
            .iter()
            .filter(|((c, _), _)| *c == consumer)
            .map(|(k, r)| (r.id.clone(), k.clone()))
            .collect();
        if mine.len() > ENDED_ROWS {
            mine.sort();
            let over = mine.len() - ENDED_ROWS;
            for (_, key) in mine.into_iter().take(over) {
                ended.remove(&key);
            }
        }
    }

    /// The live Runs' Footprints, added up.
    pub fn used_bytes(&self) -> u64 {
        self.live().iter().map(|r| r.footprint_bytes).sum()
    }

    pub async fn get(&self, id: &str) -> Result<Run, RunsError> {
        if let Some(run) = self.inner.live.lock().unwrap().get(id) {
            return Ok(run.clone());
        }
        let id = id.to_owned();
        self.inner
            .store
            .call(move |conn| {
                conn.query_row(
                    &format!("SELECT {COLUMNS} FROM runs WHERE id = ?1"),
                    [id],
                    from_row,
                )
                .optional()
            })
            .await?
            .ok_or(RunsError::NotFound)
    }

    /// Runs matching `filter`, newest first.
    pub async fn list(&self, filter: Filter) -> Result<Vec<Run>, RunsError> {
        let limit = filter.limit.clamp(1, MAX_PAGE);
        let runs = self
            .inner
            .store
            .call(move |conn| {
                let mut sql = format!("SELECT {COLUMNS} FROM runs WHERE 1 = 1");
                let mut args: Vec<String> = Vec::new();
                if let Some(c) = filter.consumer {
                    args.push(c);
                    sql.push_str(&format!(" AND consumer = ?{}", args.len()));
                }
                if let Some(n) = filter.issue {
                    args.push(n.to_string());
                    sql.push_str(&format!(" AND issue = CAST(?{} AS INTEGER)", args.len()));
                }
                if let Some(s) = filter.state {
                    args.push(s);
                    sql.push_str(&format!(
                        " AND (state = ?{n} OR (state = 'settled' AND outcome = ?{n}))",
                        n = args.len()
                    ));
                }
                if let Some(k) = filter.kind {
                    args.push(k);
                    sql.push_str(&format!(" AND kind = ?{}", args.len()));
                }
                if let Some(b) = filter.before {
                    args.push(b);
                    sql.push_str(&format!(" AND id < ?{}", args.len()));
                }
                sql.push_str(&format!(" ORDER BY id DESC LIMIT {limit}"));
                conn.prepare(&sql)?
                    .query_map(rusqlite::params_from_iter(args), from_row)?
                    .collect::<rusqlite::Result<Vec<Run>>>()
            })
            .await?;
        // A live Run's freshest state is in memory.
        let live = self.inner.live.lock().unwrap();
        Ok(runs
            .into_iter()
            .map(|r| live.get(&r.id).cloned().unwrap_or(r))
            .collect())
    }

    /// Every Run that ended at or after `at` (RFC 3339), oldest first.
    pub async fn ended_since(&self, at: &str) -> Result<Vec<Run>, StoreError> {
        let at = at.to_owned();
        self.inner
            .store
            .call(move |conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs WHERE ended_at IS NOT NULL \
                     AND julianday(ended_at) >= julianday(?1) ORDER BY id"
                ))?
                .query_map([at], from_row)?
                .collect()
            })
            .await
    }

    /// Marks an ended Run's logs pruned (R-PKG-4) and publishes it.
    pub async fn mark_logs_pruned(&self, id: &str) -> Result<(), RunsError> {
        let rid = id.to_owned();
        self.inner
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET logs_pruned = 1, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
                    [rid],
                )
            })
            .await?;
        let run = self.get(id).await?;
        self.publish(&run);
        Ok(())
    }

    /// Launches `launch` (R-SUP-1). The caller holds
    /// [`Runs::hold_launches`]. Fails only when a Secret it needs does not
    /// resolve, or on a store error; a Host that cannot launch it ends the
    /// Run `startup_failed`.
    pub async fn launch(&self, launch: Launch) -> Result<Run, RunsError> {
        let (env, unset, names, refresh) = self.resolve(&launch.consumer, &launch.prepared).await?;
        let id = ulid();
        let host = self.inner.host.name();
        let row = {
            let l = launch.clone();
            let id = id.clone();
            self.inner
                .store
                .call(move |conn| {
                    conn.query_row(
                        &format!(
                            "INSERT INTO runs (id, consumer, host, kind, issue, title, sha, actor, \
                             footprint_bytes, state, failed_recover) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'starting', ?10) \
                             RETURNING {COLUMNS}"
                        ),
                        params![
                            id,
                            l.consumer,
                            host,
                            l.kind.as_str(),
                            l.issue as i64,
                            l.title,
                            l.prepared.sha,
                            l.actor.as_str(),
                            l.footprint_bytes as i64,
                            l.failed_recover
                        ],
                        from_row,
                    )
                })
                .await?
        };
        self.inner
            .live
            .lock()
            .unwrap()
            .insert(id.clone(), row.clone());
        self.inner
            .resolved
            .lock()
            .unwrap()
            .insert(id.clone(), names);
        self.publish(&row);
        self.announce(&row, false);
        actions::record(
            &self.inner.store,
            NewAction {
                actor: launch.actor,
                consumer: Some(launch.consumer.clone()),
                issue: Some(launch.issue),
                run: Some(id.clone()),
                what: "launch".into(),
                detail: format!(
                    "Launched {} of #{} at {}.",
                    launch.kind.as_str(),
                    launch.issue,
                    short(&launch.prepared.sha)
                ),
            },
        )
        .await?;

        // Probe before launch (R-SUP-6): spindrift checks nothing before
        // claiming on bwrap without in-Box Nix, and `recover` builds a
        // missing image itself.
        if probes_first(&row, &launch.prepared)
            && let Err(HostFailure(missing)) = self
                .inner
                .host
                .probe_image(image_spec(&launch.consumer, &launch.prepared))
                .await
        {
            self.relaunch_later(row, missing);
            return self.get(&id).await;
        }
        self.spawn_process(&row, &launch.prepared, env, unset, refresh)
            .await?;
        self.get(&id).await
    }

    /// Starts a recorded `starting` Run's spindrift and supervises it; a
    /// Host that cannot launch it ends the Run `startup_failed`.
    async fn spawn_process(
        &self,
        run: &Run,
        prepared: &PreparedRevision,
        env: Vec<(String, Secret)>,
        unset: Vec<String>,
        refresh_file: Option<PathBuf>,
    ) -> Result<(), StoreError> {
        let id = run.id.clone();
        let mut args =
            spindrift::launch_args(run.kind.as_str(), run.issue, prepared.memory_limit_bytes);
        if let Some(file) = refresh_file {
            args.extend(spindrift::refresh_file_args(&file));
        }
        let spec = LaunchSpec {
            run: id.clone(),
            consumer: run.consumer.clone(),
            sha: prepared.sha.clone(),
            args,
            env,
            unset,
        };
        match self.inner.host.launch(spec).await {
            Ok(process) => {
                let p = process.clone();
                let rid = id.clone();
                self.inner
                    .store
                    .call(move |conn| {
                        conn.execute(
                            "UPDATE runs SET pid = ?1, pid_start = ?2, wrapper_pid = ?3, \
                             wrapper_start = ?4, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                             WHERE id = ?5",
                            params![p.pid, p.pid_start, p.wrapper_pid, p.wrapper_start, rid],
                        )
                    })
                    .await?;
                if let Some(run) = self.inner.live.lock().unwrap().get_mut(&id) {
                    run.process = Some(process.clone());
                }
                tracing::info!(run = %id, consumer = %run.consumer, issue = run.issue, "launched a Run");
                self.supervise(id, process, 0);
            }
            Err(HostFailure(why)) => {
                tracing::warn!(run = %id, reason = %why, "could not launch a Run");
                self.end(
                    &id,
                    RunState::StartupFailed,
                    Some(format!("gale could not launch spindrift: {why}")),
                    None,
                )
                .await;
            }
        }
        Ok(())
    }

    /// Prepares a `starting` Run's revision again and then launches it, in
    /// the background: its Box image is missing (R-SUP-5, R-SUP-6).
    fn relaunch_later(&self, run: Run, missing: String) {
        let this = self.clone();
        tokio::spawn(async move {
            match this.prepare_again_and_launch(&run, &missing).await {
                Ok(()) => {}
                // A second miss right after a re-Prepare (R-SUP-5).
                Err(Relaunch::StillMissing(why)) => {
                    this.end(&run.id, RunState::StartupFailed, Some(why), None)
                        .await;
                }
                // Not the Consumer's fault (R-SUP-5, R-SEC-3): spindrift
                // never took it, and nothing is labelled or counted.
                Err(Relaunch::NotRelaunched(why)) => {
                    this.end(&run.id, RunState::Declined, Some(why), None).await;
                }
            }
        });
    }

    /// Probes the runtime, re-Prepares the pinned revision, probes again
    /// where gale probes before a launch, and launches. The error says why
    /// it did not launch, and whether that is a Startup failure.
    async fn prepare_again_and_launch(&self, run: &Run, missing: &str) -> Result<(), Relaunch> {
        let sha = short(&run.sha).to_owned();
        tracing::info!(run = %run.id, %missing, "a Run's Box image is missing: Preparing again");
        if let Err(err) = actions::record(
            &self.inner.store,
            NewAction {
                actor: Actor::Gale,
                consumer: Some(run.consumer.clone()),
                issue: Some(run.issue),
                run: Some(run.id.clone()),
                what: "reprepare".into(),
                detail: format!(
                    "The Box image of {sha} is missing ({missing}): Preparing it again before \
                     launching #{}.",
                    run.issue
                ),
            },
        )
        .await
        {
            tracing::error!(%err, run = %run.id, "could not record an Action");
        }
        let prepared = self.prepared(run).await?;
        if let Err(HostFailure(why)) = self.inner.host.probe_runtime(&prepared.runtime).await {
            return Err(Relaunch::NotRelaunched(format!(
                "Its Box image looked missing, but {} is not answering ({why}), so gale did not \
                 Prepare {sha} again.",
                prepared.runtime
            )));
        }
        self.inner
            .prepares
            .prepare_again(&run.consumer, &run.sha)
            .await
            .map_err(|why| format!("gale could not Prepare {sha} again: {why}"))?;
        self.mark_reprepared(&run.id).await;
        // The build may have recorded a new image tag.
        let prepared = self.prepared(run).await?;
        if probes_first(run, &prepared)
            && let Err(HostFailure(missing)) = self
                .inner
                .host
                .probe_image(image_spec(&run.consumer, &prepared))
                .await
        {
            return Err(Relaunch::StillMissing(format!(
                "Its Box image is still missing right after gale Prepared {sha} again: {missing}."
            )));
        }
        let (env, unset, names, refresh) = self.resolve(&run.consumer, &prepared).await.map_err(|err| match err {
            RunsError::SecretsUnavailable(why) => why,
            other => {
                tracing::error!(err = %other, run = %run.id, "could not resolve a Run's Secrets");
                "gale could not resolve the Run's Secrets.".to_owned()
            }
        })?;
        if !self.inner.live.lock().unwrap().contains_key(&run.id) {
            return Ok(());
        }
        self.inner
            .resolved
            .lock()
            .unwrap()
            .insert(run.id.clone(), names);
        let current = self.get(&run.id).await.map_err(|err| {
            tracing::error!(%err, run = %run.id, "could not read a Run");
            "gale could not read the Run.".to_owned()
        })?;
        self.spawn_process(&current, &prepared, env, unset, refresh)
            .await
            .map_err(|err| {
                tracing::error!(%err, run = %run.id, "could not record a Run");
                "gale could not record the Run's launch.".to_owned()
            })
            .map_err(Relaunch::NotRelaunched)
    }

    /// Records that gale Prepared a live Run's revision again (R-SUP-5).
    async fn mark_reprepared(&self, id: &str) {
        let updated = self.inner.live.lock().unwrap().get_mut(id).map(|r| {
            r.reprepared = true;
            r.clone()
        });
        if let Some(run) = updated
            && let Err(err) = self.save(&run).await
        {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
    }

    /// The Prepared revision a Run is pinned to.
    async fn prepared(&self, run: &Run) -> Result<PreparedRevision, String> {
        let (c, s) = (run.consumer.clone(), run.sha.clone());
        let host = self.inner.host.name();
        self.inner
            .store
            .call(move |conn| prepare::load_prepared(conn, &c, host, &s))
            .await
            .map_err(|err| {
                tracing::error!(%err, "could not read a Prepared revision");
                "gale could not read the Run's revision.".to_owned()
            })?
            .ok_or_else(|| format!("Its revision {} is no longer Prepared.", short(&run.sha)))
    }

    /// Puts a Run whose spindrift found no Box image back to `starting`,
    /// with no process, and Prepares it again (R-SUP-5).
    async fn missed_image(&self, id: &str, line: &str) {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            let Some(run) = live.get_mut(id) else {
                return;
            };
            run.state = RunState::Starting;
            run.process = None;
            run.exit_code = None;
            run.report_offset = 0;
            run.reason = Some(format!(
                "Its Box image is missing: gale is Preparing {} again.",
                short(&run.sha)
            ));
            run.refresh_status();
            run.clone()
        };
        let rid = id.to_owned();
        let cleared = self
            .inner
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET pid = NULL, pid_start = NULL, wrapper_pid = NULL, \
                     wrapper_start = NULL WHERE id = ?1",
                    [rid],
                )
            })
            .await;
        if let Err(err) = cleared {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
        if let Err(err) = self.save(&updated).await {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
        self.publish(&updated);
        self.announce(&updated, false);
        self.relaunch_later(updated, line.to_owned());
    }

    /// Resolves the Secrets a Run of `consumer` needs, without launching
    /// anything (R-SEC-3): `Err(RunsError::SecretsUnavailable)` when one
    /// fails. Values that resolve stay cached for the launch.
    /// `driver` is the Prepared revision's Driver, or `""` when there is
    /// none yet (then only `GH_TOKEN` is needed).
    pub async fn check_secrets(&self, consumer: &str, driver: &str) -> Result<(), RunsError> {
        let app = self.app_forge(consumer).await?.is_some();
        for wanted in spindrift::needed_secrets(driver) {
            if app && wanted == spindrift::FORGE_SECRET {
                continue;
            }
            let name = Name::parse(wanted).expect("a valid name");
            match self.inner.secrets.resolve_for(consumer, &name).await {
                Ok(Resolved {
                    scope,
                    value: Err(failure),
                }) => return Err(unavailable(&scope, wanted, &failure)),
                Ok(_) | Err(SecretsError::NotFound) => {}
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    /// The Run's Secret env (R-SEC-2): the Driver's credential and
    /// `GH_TOKEN` (the Forge credential, R-SEC-6), each from the Consumer's
    /// own entry or else the gale-wide one, and only if one is set; the
    /// names to keep out of the environment (the knobs, every candidate
    /// gale did not resolve, and every `<NAME>_CMD`, since gale never uses
    /// spindrift's `_CMD`); and the entries resolved.
    /// With an App installation as the Forge credential, `GH_TOKEN` is its
    /// token and the Run gets its refresh file.
    async fn resolve(
        &self,
        consumer: &str,
        prepared: &PreparedRevision,
    ) -> Result<Resolution, RunsError> {
        let mut env = Vec::new();
        let mut unset: Vec<String> = prepared.knobs.clone();
        let mut names = Vec::new();
        let app = self.app_forge(consumer).await?;
        let refresh_file = app.as_ref().map(|a| a.refresh_file.clone());
        for wanted in spindrift::needed_secrets(&prepared.driver) {
            let name = Name::parse(wanted).expect("a valid name");
            unset.push(format!("{wanted}_CMD"));
            if wanted == spindrift::FORGE_SECRET
                && let Some(app) = &app
            {
                env.push((wanted.to_owned(), app.token.clone()));
                continue;
            }
            match self.inner.secrets.resolve_for(consumer, &name).await {
                Ok(Resolved {
                    scope,
                    value: Ok(value),
                }) => {
                    env.push((wanted.to_owned(), value));
                    names.push((scope, name));
                }
                Ok(Resolved {
                    scope,
                    value: Err(failure),
                }) => return Err(unavailable(&scope, wanted, &failure)),
                Err(SecretsError::NotFound) => unset.push(wanted.to_owned()),
                Err(err) => return Err(err.into()),
            }
        }
        Ok((env, unset, names, refresh_file))
    }

    fn supervise(&self, id: String, process: RunProcess, offset: u64) {
        let this = self.clone();
        tokio::spawn(async move {
            let mut tail = Tail::new(offset);
            // Pass logs named by `box` records, not linked yet (R-SUP-7):
            // after a restart, those named before the saved offset too.
            let mut passes: Vec<String> = this.passes_before(&id, offset).await;
            while !this.stopped() {
                let observed = match this
                    .inner
                    .host
                    .observe(process.clone(), tail.offset())
                    .await
                {
                    Ok(o) => o,
                    Err(err) => {
                        tracing::warn!(run = %id, %err, "could not look at a Run");
                        if !this.pause().await {
                            return;
                        }
                        continue;
                    }
                };
                if this.stopped() {
                    return;
                }
                let more = observed.report.len() >= OBSERVE_LIMIT;
                match this.take(&id, &mut tail, &observed).await {
                    Ok(named) => passes.extend(named),
                    Err(err) => tracing::error!(run = %id, %err, "could not record a Run"),
                }
                if more {
                    continue;
                }
                this.link_passes(&id, &mut passes).await;
                this.check_overdue(&id).await;
                if let Some(code) = observed.exit_code {
                    this.exited(&id, code).await;
                    return;
                }
                if observed.gone {
                    this.end(
                        &id,
                        RunState::Lost,
                        Some(
                            "Its process is gone and it left no exit status: gale cannot tell \
                             how it ended."
                                .to_owned(),
                        ),
                        None,
                    )
                    .await;
                    return;
                }
                if !this.pause().await {
                    return;
                }
            }
        });
    }

    /// The Pass logs the `box` records of the Run's issue name in its
    /// report before `offset`: what an earlier gale had read (R-SUP-7).
    /// Already-linked ones link again as a no-op.
    async fn passes_before(&self, id: &str, offset: u64) -> Vec<String> {
        let Some(issue) = self.inner.live.lock().unwrap().get(id).map(|r| r.issue) else {
            return Vec::new();
        };
        let mut tail = Tail::new(0);
        let mut passes = Vec::new();
        while tail.offset() < offset {
            let limit = (offset - tail.offset()).min(OBSERVE_LIMIT as u64) as usize;
            let chunk = match self
                .inner
                .host
                .read_log(id, &run_log::LogSource::Report, tail.offset(), limit)
                .await
            {
                Ok(chunk) if !chunk.is_empty() => chunk,
                Ok(_) => break,
                Err(err) => {
                    tracing::warn!(run = %id, %err, "could not read a Run's report");
                    break;
                }
            };
            let before = tail.offset();
            for record in tail.feed(&chunk) {
                if let Record::Box {
                    issue: n,
                    pass_log: Some(pass_log),
                    ..
                } = &record
                    && *n == issue
                    && let Some(file) = run_log::pass_log_file(pass_log)
                    && !passes.iter().any(|p| p == file)
                {
                    passes.push(file.to_owned());
                }
            }
            if tail.offset() == before {
                break;
            }
        }
        passes
    }

    /// Hardlinks each of `passes` that exists by now into the Run's
    /// directory, keeping the rest for the next look.
    async fn link_passes(&self, id: &str, passes: &mut Vec<String>) {
        let Some(consumer) = self
            .inner
            .live
            .lock()
            .unwrap()
            .get(id)
            .map(|r| r.consumer.clone())
        else {
            return;
        };
        let mut waiting = Vec::new();
        for file in passes.drain(..) {
            match self.inner.host.link_pass_log(id, &consumer, &file).await {
                Ok(true) => {}
                Ok(false) => waiting.push(file),
                Err(err) => tracing::warn!(run = %id, file, %err, "could not link a Pass log"),
            }
        }
        *passes = waiting;
    }

    /// Applies newly read report records and saves the offset. Returns the
    /// Pass logs the records named.
    async fn take(
        &self,
        id: &str,
        tail: &mut Tail,
        observed: &Observed,
    ) -> Result<Vec<String>, StoreError> {
        let before = tail.offset();
        let records = tail.feed(&observed.report);
        if tail.offset() == before {
            return Ok(Vec::new());
        }
        let mut passes = Vec::new();
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            let Some(run) = live.get_mut(id) else {
                return Ok(passes);
            };
            for record in records {
                if let Record::Box {
                    issue,
                    pass_log: Some(pass_log),
                    ..
                } = &record
                    && *issue == run.issue
                    && let Some(file) = run_log::pass_log_file(pass_log)
                {
                    passes.push(file.to_owned());
                }
                apply(run, record);
            }
            run.report_offset = tail.offset();
            run.refresh_status();
            run.clone()
        };
        self.save(&updated).await?;
        if self.publish(&updated) {
            self.announce(&updated, false);
        }
        Ok(passes)
    }

    /// Settles a Run whose `exit_code` appeared (R-SUP-3): the outcome from
    /// the `settled` record, never from the code.
    async fn exited(&self, id: &str, code: i32) {
        let Some(run) = self.inner.live.lock().unwrap().get(id).cloned() else {
            return;
        };
        let output = self.inner.host.run_output(id).await;
        let said = output
            .stderr
            .clone()
            .or(output.stdout.clone())
            .map(|l| format!(": {l}"))
            .unwrap_or_else(|| ".".into());
        // A missing Box image (R-SUP-5): exit 1, an empty report and
        // spindrift's text, so nothing was claimed. Once per Run; a second
        // miss right after Preparing again is a Startup failure.
        let missed = code == 1
            && !run.boxed
            && run.outcome.is_none()
            && run.report_offset == 0
            && output
                .stderr
                .as_deref()
                .is_some_and(spindrift::is_missing_image);
        let again = run.reprepared;
        if missed && !again {
            self.missed_image(id, output.stderr.as_deref().unwrap_or_default())
                .await;
            return;
        }
        let mut run_ambiguous = false;
        let (state, reason) = match run.outcome {
            None if missed => (
                RunState::StartupFailed,
                Some(format!(
                    "spindrift still found no Box image right after gale Prepared {} again{said}",
                    short(&run.sha)
                )),
            ),
            Some(SettledState::Complete) => (RunState::Settled, None),
            None if run.force_killed && run.boxed => (
                RunState::Lost,
                Some(format!(
                    "The Operator force-killed spindrift after it claimed #{}: its labels are \
                     left as they were.",
                    run.issue
                )),
            ),
            None if run.force_killed => (
                RunState::Cancelled,
                Some(format!(
                    "The Operator force-killed spindrift before it claimed #{}.",
                    run.issue
                )),
            ),
            Some(_) => {
                let recorded = match &run.record_id {
                    Some(rid) => self.inner.host.dispatch_reason(&run.consumer, rid).await,
                    None => None,
                };
                (RunState::Settled, recorded.or(run.reason.clone()))
            }
            None if code == 7 => (
                RunState::Cancelled,
                Some("spindrift was stopped by a signal (exit 7).".to_owned()),
            ),
            // It exited, so it is not Lost (R-SUP-4), and spindrift tore
            // its Box down; but nothing says how the issue ended.
            None if run.boxed => {
                run_ambiguous = true;
                (
                    RunState::Settled,
                    Some(format!(
                        "spindrift exited {code} after starting a Box, without settling #{}{said} \
                         gale cannot tell how it ended.",
                        run.issue,
                        said = full_stop(Some(&said)),
                    )),
                )
            }
            // The flake is broken or provides no spindrift (R-RUN-4).
            None if output
                .stderr
                .as_deref()
                .is_some_and(spindrift::is_broken_flake) =>
            {
                (
                    RunState::StartupFailed,
                    Some(format!(
                        "spindrift exited {code} before starting a Box{said}"
                    )),
                )
            }
            // Anything else before a Box: spindrift did not take it.
            None => (
                RunState::Declined,
                Some(format!(
                    "spindrift did not take #{} (exit {code}){said}",
                    run.issue
                )),
            ),
        };
        // Exit 5 (host-tainted, R-RUN-5): the Host's fault, not the issue's
        // or the Consumer's. Launches pause host-wide; a Run that never got
        // its Box is Declined, so nothing is labelled or counted.
        let (state, reason) = if code == 5 && run.outcome.is_none() {
            let why = format!(
                "spindrift exited 5 (host-tainted) in {}#{}{said}",
                run.consumer, run.issue
            );
            tracing::warn!(run = %id, reason = %why, "the Host is tainted: pausing launches");
            if let Err(err) = settings::set_tainted(&self.inner.store, Some(why)).await {
                tracing::error!(%err, "could not record the host-tainted pause");
            }
            if state == RunState::Declined {
                (
                    RunState::Declined,
                    Some(format!(
                        "spindrift found this Host tainted (exit 5) and halted before taking \
                         #{}{said}",
                        run.issue
                    )),
                )
            } else {
                (state, reason)
            }
        } else if state == RunState::Declined && self.declines(&run).await >= DECLINES - 1 {
            // The third decline in a row is a Startup failure (R-RUN-4).
            (
                RunState::StartupFailed,
                Some(format!(
                    "spindrift declined #{} three times in a row, the last time with exit \
                     {code}{said}",
                    run.issue
                )),
            )
        } else {
            (state, reason)
        };
        if matches!(state, RunState::StartupFailed | RunState::Lost)
            && [&output.stderr, &output.stdout]
                .into_iter()
                .flatten()
                .any(|l| looks_like_auth_failure(l))
        {
            let names = self.inner.resolved.lock().unwrap().get(id).cloned();
            for (scope, name) in names.unwrap_or_default() {
                tracing::info!(run = %id, secret = %name, "dropping a cached Secret after an auth failure");
                self.inner.secrets.forget(&scope, &name);
            }
        }
        if run_ambiguous && let Some(r) = self.inner.live.lock().unwrap().get_mut(id) {
            r.outcome = Some(SettledState::Ambiguous);
        }
        self.end(id, state, reason, Some(code)).await;
    }

    /// Ends a live Run.
    async fn end(&self, id: &str, state: RunState, reason: Option<String>, code: Option<i32>) {
        if self.stopped() {
            return;
        }
        let Some(mut run) = self.inner.live.lock().unwrap().get(id).cloned() else {
            return;
        };
        // Read before the ending clears the overlay (R-NOT-1).
        let by_operator = run.overlay.is_some() || run.force_killed;
        run.state = state;
        run.reason = reason;
        run.exit_code = code;
        if run.outcome == Some(SettledState::Failed) {
            run.salvage = run.pr_url.is_some()
                || self
                    .inner
                    .host
                    .traces(&run.consumer, vec![run.issue])
                    .await
                    .first()
                    .is_some_and(|t| t.bundle);
        }
        run.refresh_status();
        let counted = match self.count(&run).await {
            Ok(counted) => counted,
            Err(err) => {
                tracing::error!(run = %id, %err, "could not count a Startup failure");
                None
            }
        };
        match counted {
            Some(Counted::Label) => {
                run.reason = Some(format!(
                    "{} gale is labelling #{} {} so it is not picked again.",
                    full_stop(run.reason.as_deref()),
                    run.issue,
                    spindrift::STARTUP_FAILED_LABEL
                ));
            }
            Some(Counted::Unhealthy) => {
                run.reason = Some(format!(
                    "{} It is {}'s second Startup failure in a row, so the Consumer is now \
                     Unhealthy and the issue is left as it is.",
                    full_stop(run.reason.as_deref()),
                    run.consumer
                ));
            }
            Some(Counted::AlreadyUnhealthy) | None => {}
        }
        let rid = run.id.clone();
        let ended_at = self
            .inner
            .store
            .call(move |conn| {
                conn.query_row(
                    "UPDATE runs SET ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                     WHERE id = ?1 RETURNING ended_at",
                    [rid],
                    |r| r.get::<_, String>(0),
                )
            })
            .await;
        match ended_at {
            Ok(at) => run.ended_at = Some(at),
            Err(err) => tracing::error!(run = %id, %err, "could not record a Run's end"),
        }
        if let Err(err) = self.save(&run).await {
            tracing::error!(run = %id, %err, "could not record a Run's end");
        }
        self.inner.live.lock().unwrap().remove(id);
        self.keep_ended(run.clone());
        self.inner.resolved.lock().unwrap().remove(id);
        tracing::info!(run = %id, status = %run.status, "a Run ended");
        self.publish(&run);
        let _ = self.inner.changes.send(Change {
            consumer: run.consumer.clone(),
            run: run.id.clone(),
            ended: true,
            by_operator,
        });
        if state == RunState::Lost {
            self.remove_box(&run).await;
        }
        if counted == Some(Counted::Label) {
            self.label_later(&run).await;
        }
    }

    /// Consecutive declines of the Run's issue so far (R-RUN-4).
    async fn declines(&self, run: &Run) -> u32 {
        let (consumer, issue) = (run.consumer.clone(), run.issue as i64);
        self.inner
            .store
            .call(move |conn| {
                conn.query_row(
                    "SELECT count FROM declines WHERE consumer = ?1 AND issue = ?2",
                    params![consumer, issue],
                    |r| r.get::<_, u32>(0),
                )
                .optional()
            })
            .await
            .unwrap_or_else(|err| {
                tracing::error!(%err, "could not read an issue's declines");
                None
            })
            .unwrap_or(0)
    }

    /// Counts an ending towards the Startup-failure counters (R-RUN-4,
    /// R-RUN-5, persisted per R-STO-1): a decline spindrift made (not a
    /// host-tainted one)
    /// adds one to its issue's; a Startup failure clears its issue's and
    /// adds one to its Consumer's, the second in a row making the Consumer
    /// Unhealthy; a Run that got its Box clears both.
    async fn count(&self, run: &Run) -> Result<Option<Counted>, StoreError> {
        let (consumer, issue) = (run.consumer.clone(), run.issue as i64);
        let (state, boxed, code) = (run.state, run.boxed, run.exit_code);
        self.inner
            .store
            .call(move |conn| {
                let tx = conn.transaction()?;
                let counted = match state {
                    // A decline with no exit status is gale not relaunching
                    // it (R-SUP-5): it counts nothing.
                    RunState::Declined if code.is_some_and(|c| c != 5) => {
                        tx.execute(
                            "INSERT INTO declines (consumer, issue, count) VALUES (?1, ?2, 1) \
                             ON CONFLICT (consumer, issue) DO UPDATE SET count = count + 1",
                            params![consumer, issue],
                        )?;
                        None
                    }
                    RunState::StartupFailed => {
                        tx.execute(
                            "DELETE FROM declines WHERE consumer = ?1 AND issue = ?2",
                            params![consumer, issue],
                        )?;
                        let row: Option<(u32, Option<String>)> = tx
                            .query_row(
                                "UPDATE consumers SET startup_failures = startup_failures + 1 \
                                 WHERE name = ?1 RETURNING startup_failures, unhealthy",
                                [&consumer],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        match row {
                            None => None,
                            Some((_, Some(_))) => Some(Counted::AlreadyUnhealthy),
                            Some((n, None)) if n >= UNHEALTHY_AFTER => {
                                tx.execute(
                                    "UPDATE consumers SET unhealthy = ?1 WHERE name = ?2",
                                    params![
                                        format!(
                                            "{n} Startup failures in a row, the last on #{issue}."
                                        ),
                                        consumer
                                    ],
                                )?;
                                Some(Counted::Unhealthy)
                            }
                            Some(_) => Some(Counted::Label),
                        }
                    }
                    _ if boxed => {
                        tx.execute(
                            "DELETE FROM declines WHERE consumer = ?1 AND issue = ?2",
                            params![consumer, issue],
                        )?;
                        tx.execute(
                            "UPDATE consumers SET startup_failures = 0 WHERE name = ?1",
                            [&consumer],
                        )?;
                        None
                    }
                    _ => None,
                };
                tx.commit()?;
                Ok(counted)
            })
            .await
    }

    /// Asks for the Run's issue to be labelled `agent-startup-failed`
    /// (ADR 0002): the swap goes out on [`Runs::label_swaps`].
    async fn label_later(&self, run: &Run) {
        let prepared = match self.prepared(run).await {
            Ok(p) => p,
            Err(why) => {
                tracing::error!(run = %run.id, reason = %why, "cannot label a Startup failure");
                return;
            }
        };
        let remove = prepared.labels.queue_labels(run.kind);
        let swap = LabelSwap {
            consumer: run.consumer.clone(),
            run: run.id.clone(),
            issue: run.issue,
            remove,
        };
        let row = swap.clone();
        let kept = self
            .inner
            .store
            .call(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO label_swaps (run, consumer, issue, remove) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        row.run,
                        row.consumer,
                        row.issue as i64,
                        serde_json::to_string(&row.remove).expect("strings serialize")
                    ],
                )
            })
            .await;
        if let Err(err) = kept {
            tracing::error!(run = %run.id, %err, "could not record a label swap");
        }
        let _ = self.inner.label_swaps.send(swap);
    }

    /// The label swaps GitHub has not taken yet, oldest first.
    pub async fn pending_label_swaps(&self) -> Result<Vec<LabelSwap>, StoreError> {
        self.inner
            .store
            .call(|conn| {
                conn.prepare("SELECT run, consumer, issue, remove FROM label_swaps ORDER BY run")?
                    .query_map([], |r| {
                        let remove: String = r.get(3)?;
                        Ok(LabelSwap {
                            run: r.get(0)?,
                            consumer: r.get(1)?,
                            issue: r.get::<_, i64>(2)? as u64,
                            remove: serde_json::from_str(&remove).unwrap_or_default(),
                        })
                    })?
                    .collect()
            })
            .await
    }

    /// Forgets a label swap: GitHub took it, or it can no longer be done.
    pub async fn label_swap_done(&self, run: &str) -> Result<(), StoreError> {
        let run = run.to_owned();
        self.inner
            .store
            .call(move |conn| conn.execute("DELETE FROM label_swaps WHERE run = ?1", [run]))
            .await?;
        Ok(())
    }

    /// The automatic recovers (Actor gale) of the issue as an `agent-failed`
    /// one (not for the trigger label) since the count last
    /// reset (R-REC-1): since the Operator last acted on it (a Run of
    /// theirs, Retry, Recover or Run next) or a dispatch Run of it settled.
    /// Derived from `runs` and `actions`, so it survives restarts.
    pub async fn auto_recovers(&self, consumer: &str, issue: u64) -> Result<u32, StoreError> {
        let (consumer, issue) = (consumer.to_owned(), issue as i64);
        self.inner
            .store
            .call(move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM runs WHERE consumer = ?1 AND issue = ?2 \
                     AND kind = 'recover' AND actor = 'gale' AND failed_recover = 1 \
                     AND created_at > COALESCE(( \
                       SELECT MAX(at) FROM ( \
                         SELECT created_at AS at FROM runs WHERE consumer = ?1 AND issue = ?2 \
                           AND (actor = 'operator' OR (kind = 'dispatch' AND state = 'settled')) \
                         UNION ALL \
                         SELECT at FROM actions WHERE consumer = ?1 AND issue = ?2 \
                           AND actor = 'operator' AND what IN ('retry', 'recover', 'run_next') \
                       )), '')",
                    params![consumer, issue],
                    |r| r.get::<_, u32>(0),
                )
            })
            .await
    }

    /// Every label swap a Startup failure asks for, as it happens; each is
    /// also kept in [`Runs::pending_label_swaps`] until it is done.
    pub fn label_swaps(&self) -> broadcast::Receiver<LabelSwap> {
        self.inner.label_swaps.subscribe()
    }

    /// Stop (R-RUN-6): one SIGTERM, after which spindrift drains, settles
    /// and exits.
    pub async fn stop_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        if let Some(overlay) = run.overlay {
            return Err(ControlError::AlreadySignalled(format!(
                "Run {id} is already {}.",
                overlay.as_str()
            )));
        }
        self.send(&run, Signal::Term).await?;
        let run = self.set_overlay(id, Overlay::Stopping).await?;
        self.record_control(&run, actor, "stop", "Stopped").await?;
        Ok(run)
    }

    /// Cancel (R-RUN-6): two SIGTERMs in all (one more after a Stop), after
    /// which spindrift aborts, releases the issue and exits 7.
    pub async fn cancel_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        let drained = match run.overlay {
            Some(Overlay::Cancelling) => {
                return Err(ControlError::AlreadySignalled(format!(
                    "Run {id} is already cancelling."
                )));
            }
            Some(Overlay::Stopping) => false,
            None => {
                self.send(&run, Signal::Term).await?;
                self.set_overlay(id, Overlay::Stopping).await?;
                tokio::time::sleep(self.inner.timing.signal_gap).await;
                true
            }
        };
        match self.send(&run, Signal::Term).await {
            Ok(()) => {}
            // The first SIGTERM already ended it: the stream tells how.
            Err(ControlError::PidMismatch(_)) if drained => {
                let run = self.get(id).await.map_err(|err| match err {
                    RunsError::Store(err) => err.into(),
                    other => ControlError::Failed(other.to_string()),
                })?;
                self.record_control(&run, actor, "cancel", "Cancelled")
                    .await?;
                return Ok(run);
            }
            Err(err) => return Err(err),
        }
        let run = self.set_overlay(id, Overlay::Cancelling).await?;
        self.record_control(&run, actor, "cancel", "Cancelled")
            .await?;
        Ok(run)
    }

    /// Force kill (R-RUN-6): once a Cancel has taken longer than the
    /// Cancel timeout, SIGKILL, then remove the Box container.
    pub async fn force_kill_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        if run.overlay != Some(Overlay::Cancelling) {
            return Err(ControlError::NotCancelling(format!(
                "Run {id} is not cancelling: Cancel it first."
            )));
        }
        if run.force_killed {
            return Err(ControlError::AlreadySignalled(format!(
                "Run {id} was already force-killed."
            )));
        }
        if !self.is_overdue(&run) {
            return Err(ControlError::TooSoon(format!(
                "Run {id} has been cancelling for less than {} seconds.",
                self.inner.timing.cancel_timeout.as_secs()
            )));
        }
        self.send(&run, Signal::Kill).await?;
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            live.get_mut(id).map(|r| {
                r.force_killed = true;
                r.refresh_status();
                r.clone()
            })
        };
        let run = match updated {
            Some(r) => {
                self.save(&r).await?;
                self.publish(&r);
                self.announce(&r, false);
                r
            }
            None => run,
        };
        self.remove_box(&run).await;
        self.record_control(&run, actor, "force_kill", "Force-killed")
            .await?;
        Ok(run)
    }

    /// The live Run `id`, which a control may signal.
    async fn live_run(&self, id: &str) -> Result<Run, ControlError> {
        if let Some(run) = self.inner.live.lock().unwrap().get(id) {
            return Ok(run.clone());
        }
        match self.get(id).await {
            Ok(run) => Err(ControlError::NotRunning(format!(
                "Run {id} is not running: it is {}.",
                run.status
            ))),
            Err(RunsError::NotFound) => Err(ControlError::NotFound),
            Err(RunsError::Store(err)) => Err(err.into()),
            Err(other) => Err(ControlError::Failed(other.to_string())),
        }
    }

    /// Sends `signal` to the Run's spindrift.
    async fn send(&self, run: &Run, signal: Signal) -> Result<(), ControlError> {
        let Some(process) = run.process.clone().filter(|p| p.pid.is_some()) else {
            return Err(ControlError::NotRunning(format!(
                "Run {} has no spindrift process yet.",
                run.id
            )));
        };
        match self.inner.host.signal(process, signal).await {
            Ok(()) => {
                tracing::info!(run = %run.id, ?signal, "signalled a Run");
                Ok(())
            }
            Err(SignalFailure::Mismatch) => Err(ControlError::PidMismatch(format!(
                "Run {}'s spindrift is gone or is not the process gale started: gale sent \
                 nothing.",
                run.id
            ))),
            Err(SignalFailure::Failed(why)) => Err(ControlError::Failed(format!(
                "gale could not signal Run {}: {why}",
                run.id
            ))),
        }
    }

    /// Sets a live Run's overlay, saves and publishes it.
    async fn set_overlay(&self, id: &str, overlay: Overlay) -> Result<Run, ControlError> {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            live.get_mut(id).map(|r| {
                r.overlay = Some(overlay);
                r.overlay_ms = Some(now_ms());
                r.overdue = false;
                r.refresh_status();
                r.clone()
            })
        };
        match updated {
            Some(run) => {
                self.save(&run).await?;
                self.publish(&run);
                self.announce(&run, false);
                Ok(run)
            }
            // It ended meanwhile.
            None => self.get(id).await.map_err(|err| match err {
                RunsError::Store(err) => err.into(),
                other => ControlError::Failed(other.to_string()),
            }),
        }
    }

    fn is_overdue(&self, run: &Run) -> bool {
        run.overlay == Some(Overlay::Cancelling)
            && run.overlay_ms.is_some_and(|at| {
                now_ms().saturating_sub(at) >= self.inner.timing.cancel_timeout.as_millis() as i64
            })
    }

    /// Offers Force kill once a Cancel has run past the Cancel timeout.
    async fn check_overdue(&self, id: &str) {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            let Some(run) = live.get_mut(id) else {
                return;
            };
            if run.overdue || !self.is_overdue(run) {
                return;
            }
            run.overdue = true;
            run.refresh_status();
            run.clone()
        };
        self.publish(&updated);
        self.announce(&updated, false);
    }

    async fn record_control(
        &self,
        run: &Run,
        actor: Actor,
        what: &str,
        done: &str,
    ) -> Result<(), StoreError> {
        actions::record(
            &self.inner.store,
            NewAction {
                actor,
                consumer: Some(run.consumer.clone()),
                issue: Some(run.issue),
                run: Some(run.id.clone()),
                what: what.into(),
                detail: format!("{done} Run {} of #{}.", run.id, run.issue),
            },
        )
        .await?;
        Ok(())
    }

    /// Removes the Box container a Lost Run may have left (R-REC-3): its
    /// name would block the issue's next Box. Labels are left alone.
    async fn remove_box(&self, run: &Run) {
        let (consumer, host, sha) = (run.consumer.clone(), run.host.clone(), run.sha.clone());
        let runtime = self
            .inner
            .store
            .call(move |conn| {
                conn.query_row(
                    &format!("SELECT runtime FROM revisions WHERE {REVISION}"),
                    [consumer, host, sha],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })
            .await;
        let runtime = match runtime {
            Ok(Some(Some(runtime))) => runtime,
            Ok(_) => return,
            Err(err) => {
                tracing::error!(run = %run.id, %err, "could not read a Lost Run's runtime");
                return;
            }
        };
        let spec = BoxSpec {
            consumer: run.consumer.clone(),
            issue: run.issue,
            runtime,
        };
        if let Err(err) = self.inner.host.remove_box(spec).await {
            tracing::warn!(run = %run.id, %err, "could not remove a Lost Run's Box");
        }
    }

    async fn save(&self, run: &Run) -> Result<(), StoreError> {
        let r = run.clone();
        self.inner
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET state = ?1, phase = ?2, outcome = ?3, reason = ?4, \
                     pr_url = ?5, record_id = ?6, boxed = ?7, report_offset = ?8, exit_code = ?9, \
                     overlay = ?11, overlay_ms = ?12, force_killed = ?13, salvage = ?14, reprepared = ?15, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?10",
                    params![
                        r.state.as_str(),
                        r.phase,
                        r.outcome.map(SettledState::as_str),
                        r.reason,
                        r.pr_url,
                        r.record_id,
                        r.boxed,
                        r.report_offset as i64,
                        r.exit_code,
                        r.id,
                        r.overlay.map(Overlay::as_str),
                        r.overlay_ms,
                        r.force_killed,
                        r.salvage,
                        r.reprepared
                    ],
                )
            })
            .await?;
        Ok(())
    }

    /// Publishes the Run's snapshot; whether it changed.
    fn publish(&self, run: &Run) -> bool {
        self.inner.events.publish(Kind::Run, &run.id, run).is_some()
    }

    fn announce(&self, run: &Run, ended: bool) {
        let _ = self.inner.changes.send(Change {
            consumer: run.consumer.clone(),
            run: run.id.clone(),
            ended,
            by_operator: false,
        });
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Applies one report record to a live Run.
fn apply(run: &mut Run, record: Record) {
    match record {
        Record::Box {
            issue,
            phase,
            record_id,
            ..
        } if issue == run.issue => {
            run.boxed = true;
            run.state = if phase == "recover" {
                RunState::Gating
            } else {
                RunState::Running
            };
            run.phase = Some(phase);
            if record_id.is_some() {
                run.record_id = record_id;
            }
        }
        Record::CiWait { issue, pr_url } if issue == run.issue => {
            run.state = RunState::Gating;
            if pr_url.is_some() {
                run.pr_url = pr_url;
            }
        }
        Record::Settled {
            issue,
            state,
            note,
            pr_url,
            record_id,
        } if issue == run.issue => {
            run.outcome = Some(state);
            run.reason = note;
            if pr_url.is_some() {
                run.pr_url = pr_url;
            }
            if record_id.is_some() {
                run.record_id = record_id;
            }
        }
        _ => {}
    }
}

/// Secrets unavailable (R-SEC-3), saying whose entry failed and how.
fn unavailable(scope: &Scope, wanted: &str, failure: &crate::secrets::Failure) -> RunsError {
    let whose = match scope {
        Scope::Gale => "the gale-wide Secret".to_owned(),
        Scope::Consumer(c) => format!("{c}'s own Secret"),
    };
    RunsError::SecretsUnavailable(format!("{whose} {wanted} did not resolve ({failure})"))
}

/// Whether a Run's last output line looks like a credential was refused,
/// so the Secrets it was given are resolved afresh next time (R-SEC-2).
pub fn looks_like_auth_failure(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    [
        "bad credentials",
        "401",
        "unauthorized",
        "authentication failed",
        "authentication_error",
        "invalid api key",
        "invalid x-api-key",
        "oauth token has expired",
        "invalid bearer token",
    ]
    .iter()
    .any(|p| l.contains(p))
}

/// Whether gale checks the Box image before launching `run` (R-SUP-6): on
/// bwrap, and for every recover Run.
fn probes_first(run: &Run, prepared: &PreparedRevision) -> bool {
    prepared.runtime == "bwrap" || run.kind == QueueKind::Recover
}

fn image_spec(consumer: &str, prepared: &PreparedRevision) -> ImageSpec {
    ImageSpec {
        consumer: consumer.to_owned(),
        runtime: prepared.runtime.clone(),
        image_tag: prepared.image_tag.clone(),
        generation: prepared.generation.clone(),
        nix_in_box: prepared.nix_in_box,
        closure_paths: prepared.closure_paths.clone(),
    }
}

/// The footprint a Prepared revision's Runs take (R-ADM-1).
pub fn footprint(prepared: &PreparedRevision, overhead: u64) -> u64 {
    prepared
        .memory_limit_bytes
        .unwrap_or(ASSUMED_MEMORY_LIMIT)
        .saturating_add(overhead)
}

/// A reason ending in a full stop, so a sentence can follow it.
fn full_stop(reason: Option<&str>) -> String {
    let text = reason.unwrap_or_default().trim_end();
    if text.is_empty() || text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

/// A new ULID (R-STO-4): 48 bits of milliseconds and 80 random bits, in
/// Crockford base32. Ids made in the same millisecond increase.
pub fn ulid() -> String {
    static LAST: Mutex<(u64, u128)> = Mutex::new((0, 0));
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let (ms, random) = {
        let mut last = LAST.lock().unwrap();
        *last = if ms <= last.0 {
            (last.0, last.1 + 1)
        } else {
            (ms, rand::random::<u128>() & ((1u128 << 79) - 1))
        };
        *last
    };
    let value: u128 = ((ms as u128) << 80) | (random & ((1u128 << 80) - 1));
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    (0..26)
        .rev()
        .map(|i| ALPHABET[((value >> (i * 5)) & 31) as usize] as char)
        .collect()
}
