//! The Host seam (R-HOST-1, ADR 0008).
//!
//! The scheduler side of gale (polling, picking, admission, the Run state
//! machine and SQLite) reaches a **Host** only through [`Host`]. A Host holds
//! the Clones and runs the steps of Prepare, and later launches, observes and
//! signals Runs. It is handed everything already resolved: it never resolves
//! a Secret, never touches SQLite and never talks to GitHub's API.
//!
//! v1 has one Host, [`local::LocalHost`], named [`LOCAL`]. Its Capacity is
//! still measured by [`crate::capacity`]; moving that behind this trait is
//! left for when there is a second Host.

use std::future::Future;
use std::pin::Pin;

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

/// A machine gale runs Runs on.
pub trait Host: Send + Sync + 'static {
    /// The Host's name: `local` in v1.
    fn name(&self) -> &'static str;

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

    /// Reads the run input document (`settings` and `artifacts`) with
    /// `nix eval`.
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
}
