//! The Host seam (R-HOST-1, ADR 0008).
//!
//! The scheduler side of gale (polling, picking, admission, the Run state
//! machine and SQLite) reaches a **Host** only through [`Host`]. A Host holds
//! the Clones and runs the steps of Prepare, and later launches, observes and
//! signals Runs. It is handed everything already resolved: it never resolves
//! a Secret, never touches SQLite and never talks to GitHub's API.
//!
//! v1 has one Host, [`local::LocalHost`], named [`LOCAL`]. It knows its own
//! Capacity: the scheduler reads it only through [`Host::measure_memory`]
//! and [`Host::available_memory`] (kept by [`crate::capacity::Meter`]).

use std::future::Future;
use std::pin::Pin;

use crate::capacity::Measurement;
use crate::run_log::LogSource;
use crate::secrets::Secret;

pub mod local;

/// The one Host of v1.
pub const LOCAL: &str = "local";

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a Host needs to make a Consumer's Clone.
#[derive(Debug, Clone)]
pub struct CloneSpec {
    /// The Consumer's name: its Clone's directory on the Host.
    pub consumer: String,
    /// The repo's git URL, never carrying a credential.
    pub url: String,
    /// The Consumer's Forge credential, resolved by the scheduler, or `None`
    /// to clone anonymously. Supplied to git per call (R-CON-5).
    pub token: Option<Secret>,
}

/// What a Host needs to fetch a Consumer's Clone.
#[derive(Debug, Clone)]
pub struct FetchSpec {
    pub consumer: String,
    /// The default branch, whose tip the fetch returns.
    pub branch: String,
    /// The Consumer's Forge credential, as for [`CloneSpec::token`].
    pub token: Option<Secret>,
}

/// A Clone whose default branch tip carries a root Consumer flake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cloned {
    pub default_branch: String,
    /// The default branch's tip commit.
    pub tip: String,
}

/// Why a Host could not do something, in words gale wrote (a git error's
/// last line at most). Never holds a credential.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct HostFailure(pub String);

/// One revision of a Consumer's Clone, to Prepare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareSpec {
    pub consumer: String,
    /// The commit, already in the Clone.
    pub sha: String,
}

/// What [`Host::inspect`] read from a revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspected {
    /// The release in the locked spindrift's `.release-please-manifest.json`,
    /// as written there (`0.39.1`).
    pub release: String,
    /// The locked spindrift commit.
    pub spindrift_rev: String,
}

/// What [`Host::build`] built.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Built {
    /// The Box image tag from `spindrift build`'s `==> image '<tag>'` line,
    /// when it printed one (OCI).
    pub image_tag: Option<String>,
}

/// Why a step of Prepare failed, in words gale wrote (a child's last error
/// line at most).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct PrepareFailure {
    pub reason: String,
    /// Whether trying the same revision again could succeed. A failure
    /// read from the revision's own content (no root flake, a `harness.env`)
    /// can't.
    pub retry: bool,
}

impl PrepareFailure {
    /// A failure worth retrying.
    pub fn transient(reason: impl Into<String>) -> PrepareFailure {
        PrepareFailure {
            reason: reason.into(),
            retry: true,
        }
    }

    /// A failure the same revision will always have.
    pub fn of_revision(reason: impl Into<String>) -> PrepareFailure {
        PrepareFailure {
            reason: reason.into(),
            retry: false,
        }
    }
}

/// Everything a Host needs to launch one Run, fully resolved by the
/// scheduler (R-HOST-1, R-SUP-1).
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    /// The Run's id: its directory on the Host.
    pub run: String,
    /// The Consumer whose Clone the Run starts from (its root is the cwd).
    pub consumer: String,
    /// The Prepared revision the Run is pinned to.
    pub sha: String,
    /// The arguments after `nix run <flakeref># --`.
    pub args: Vec<String>,
    /// The resolved Secrets, which reach the child only through its
    /// environment (R-SEC-2).
    pub env: Vec<(String, Secret)>,
    /// Names kept out of the child's environment: the revision's knobs
    /// (a knob set as an env var makes spindrift exit 6) and any Secret
    /// name gale did not resolve.
    pub unset: Vec<String>,
}

/// The Box image or generation a Prepared revision recorded, for
/// [`Host::probe_image`] (R-SUP-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSpec {
    pub consumer: String,
    /// `podman`, `docker`, `nerdctl`, `bwrap`…
    pub runtime: String,
    /// The OCI tag.
    pub image_tag: Option<String>,
    /// The bwrap generation.
    pub generation: Option<String>,
    pub nix_in_box: bool,
    /// On bwrap without in-Box Nix, the store paths a Box mounts.
    pub closure_paths: Vec<String>,
}

/// The processes of a launched Run (ADR 0006): spindrift's, which signals
/// go to, and its shell wrapper's, which writes `exit_code`. A start time is
/// `None` when the process was gone before the Host could read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProcess {
    pub run: String,
    pub pid: Option<u32>,
    pub pid_start: Option<String>,
    pub wrapper_pid: u32,
    pub wrapper_start: Option<String>,
}

/// The Box of one issue of a Consumer, for [`Host::remove_box`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxSpec {
    pub consumer: String,
    pub issue: u64,
    /// The Prepared revision's `RUNTIME` (`podman`, `docker`, `rancher`,
    /// `bwrap`).
    pub runtime: String,
}

/// A signal gale sends a Run's spindrift (R-RUN-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// spindrift's drain, or its abort when it is the second.
    Term,
    /// Force kill: no cleanup at all.
    Kill,
}

/// Why [`Host::signal`] sent nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignalFailure {
    /// The pid is gone or now belongs to another process (R-SUP-4).
    #[error("its process is not the one gale started")]
    Mismatch,
    #[error("{0}")]
    Failed(String),
}

/// What [`Host::observe`] found in a Run's directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Observed {
    /// `report.jsonl` from the asked offset on (at most [`OBSERVE_LIMIT`]).
    pub report: Vec<u8>,
    /// spindrift's exit status, once `exit_code` exists. Read before the
    /// report, so a report read after it is complete.
    pub exit_code: Option<i32>,
    /// No `exit_code`, and the wrapper is gone or not the process it was:
    /// the Run is Lost (R-SUP-4).
    pub gone: bool,
}

/// The most of `report.jsonl` one [`Host::observe`] returns.
pub const OBSERVE_LIMIT: usize = 256 * 1024;

/// The last line a Run's spindrift printed to stdout and to stderr, at most
/// 300 characters each, for its ending's reason.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunOutput {
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

/// What spindrift's files in a Consumer's Clone (`.spindrift/`) say of one
/// issue, for automatic recover (R-REC-1) and Stranded (R-REC-4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Traces {
    /// The newest failed Dispatch Record of the issue: its reason class and
    /// note, either possibly empty.
    pub failure: Option<Failure>,
    /// An outbox bundle waits to be relayed (`outbox/<N>/seam.bundle`).
    pub bundle: bool,
    /// The recover attempt record (`logs/issue-<N>.recover.json`) gave up
    /// on the current bundle.
    pub gave_up: bool,
    /// A process holds the issue's claim lock (`logs/issue-<N>.lock`).
    pub claimed: bool,
}

/// A failed Dispatch Record's reason class and note.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Failure {
    pub reason: String,
    pub note: String,
}

/// A machine gale runs Runs on.
pub trait Host: Send + Sync + 'static {
    /// The Host's name: `local` in v1.
    fn name(&self) -> &'static str;

    /// Measures the memory this Host can give Runs (R-ADM-1, ADR 0008: a
    /// Host knows its own Capacity).
    fn measure_memory(&self) -> HostFuture<'_, Measurement>;

    /// The memory available on this Host right now, if it can tell.
    fn available_memory(&self) -> Option<u64>;

    /// Clones `spec.url` in full (non-bare) as the Consumer's Clone,
    /// replacing whatever partial Clone a crash left, then checks that the
    /// default branch tip has a root `flake.nix` using spindrift (R-CON-2).
    /// On any failure the Clone is removed.
    fn clone_consumer(&self, spec: CloneSpec) -> HostFuture<'_, Result<Cloned, HostFailure>>;

    /// `git fetch`es the Consumer's Clone (R-CON-4: never reset, pull or
    /// clean) and returns `origin/<spec.branch>`'s tip.
    fn fetch(&self, spec: FetchSpec) -> HostFuture<'_, Result<String, HostFailure>>;

    /// Deletes the Consumer's Clone, if there is one.
    fn remove_clone<'a>(&'a self, consumer: &'a str) -> HostFuture<'a, std::io::Result<()>>;

    /// Prepare's first step (R-PRE-1, R-PRE-5): checks the revision has a
    /// root `flake.nix` and the Clone root no `harness.env` or
    /// `harness.<driver>.env`, finds the spindrift input in `flake.lock`,
    /// and reads its release with `nix eval`.
    fn inspect(&self, spec: PrepareSpec) -> HostFuture<'_, Result<Inspected, PrepareFailure>>;

    /// Reads the run input document (`settings` and `artifacts`) from disk,
    /// after `nix build` of the `spindrift` package.
    fn evaluate(
        &self,
        spec: PrepareSpec,
    ) -> HostFuture<'_, Result<serde_json::Value, PrepareFailure>>;

    /// Runs `spindrift build` for the revision, with none of `knobs` in its
    /// environment. Fails, killing it, if spindrift falls back to building
    /// inside a container.
    fn build(
        &self,
        spec: PrepareSpec,
        knobs: Vec<String>,
    ) -> HostFuture<'_, Result<Built, PrepareFailure>>;

    /// Whether the Host can build Linux derivations (R-PRE-7): realizes a
    /// trivial derivation for the Host's Linux system, new each time so no
    /// earlier result answers for it.
    fn check_linux_builder(&self) -> HostFuture<'_, Result<(), HostFailure>>;

    /// Launches a Run (R-SUP-1, R-SUP-2): makes its directory and starts
    /// `nix run <Clone at spec.sha># -- <spec.args>` from the Clone root
    /// under a detached shell wrapper, which sends stdout and stderr to
    /// files, relays the fd-3 report pipe into `report.jsonl` and writes
    /// spindrift's exit status to `exit_code`. Returns once spindrift's pid
    /// is known; the Run then lives on without gale.
    fn launch(&self, spec: LaunchSpec) -> HostFuture<'_, Result<RunProcess, HostFailure>>;

    /// Checks that a Prepared revision's Box image is still there (R-SUP-6):
    /// on bwrap with in-Box Nix its generation's snapshot in the Clone, on
    /// bwrap without it every closure path, on OCI `image inspect <tag>`.
    /// What it cannot check (nothing recorded) counts as there. The error
    /// says what is missing.
    fn probe_image(&self, spec: ImageSpec) -> HostFuture<'_, Result<(), HostFailure>>;

    /// Checks that an OCI runtime answers (`<cli> info`), so a stopped
    /// daemon is not taken for a missing image (R-SUP-5). Always fine for
    /// bwrap.
    fn probe_runtime<'a>(&'a self, runtime: &'a str) -> HostFuture<'a, Result<(), HostFailure>>;

    /// Looks at a Run's directory: its exit status if it exited, the report
    /// from `offset` on, and whether it is gone without one.
    fn observe(&self, run: RunProcess, offset: u64) -> HostFuture<'_, std::io::Result<Observed>>;

    /// Sends `signal` to the Run's spindrift (its `pid`, not the process
    /// group, so spindrift's own teardown runs), only after checking the
    /// pid still has the start time recorded at launch (R-SUP-4).
    fn signal(&self, run: RunProcess, signal: Signal) -> HostFuture<'_, Result<(), SignalFailure>>;

    /// Force-removes the Box container a Run of `spec.issue` started from
    /// the Consumer's Clone would have left (R-REC-3), if its runtime has
    /// containers. A missing container is not a failure.
    fn remove_box(&self, spec: BoxSpec) -> HostFuture<'_, Result<(), HostFailure>>;

    /// Deletes an ended Run's directory, if there is one (R-PKG-4).
    fn remove_run_dir<'a>(&'a self, run: &'a str) -> HostFuture<'a, std::io::Result<()>>;

    /// The last lines of a Run's stdout and stderr.
    fn run_output<'a>(&'a self, run: &'a str) -> HostFuture<'a, RunOutput>;

    /// Hardlinks the Consumer's Pass log `file` (under `.spindrift/logs/`
    /// in its Clone) into the Run's `pass/` directory (R-SUP-7). `false`
    /// while the Pass log does not exist yet.
    /// The files of a Run's log that exist, with their lengths.
    fn log_sources<'a>(
        &'a self,
        run: &'a str,
    ) -> HostFuture<'a, std::io::Result<Vec<(LogSource, u64)>>>;

    /// At most `limit` bytes of a Run's log file from `offset` on; empty at
    /// its end, or when it does not exist.
    fn read_log<'a>(
        &'a self,
        run: &'a str,
        source: &'a LogSource,
        offset: u64,
        limit: usize,
    ) -> HostFuture<'a, std::io::Result<Vec<u8>>>;

    fn link_pass_log<'a>(
        &'a self,
        run: &'a str,
        consumer: &'a str,
        file: &'a str,
    ) -> HostFuture<'a, std::io::Result<bool>>;

    /// The failure reason spindrift recorded in the Consumer's Dispatch
    /// Record `record_id` (`.spindrift/dispatch-records.db`, R-SUP-3), if
    /// there is one.
    fn dispatch_reason<'a>(
        &'a self,
        consumer: &'a str,
        record_id: &'a str,
    ) -> HostFuture<'a, Option<String>>;

    /// What spindrift's files in the Consumer's Clone say of each of
    /// `issues`, in order. Reading the claim lock takes it for an instant
    /// when it is free.
    fn traces<'a>(&'a self, consumer: &'a str, issues: Vec<u64>) -> HostFuture<'a, Vec<Traces>>;
}
