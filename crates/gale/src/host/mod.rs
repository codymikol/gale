//! The Host seam (R-HOST-1, ADR 0008).
//!
//! The scheduler side of gale (polling, picking, admission, the Run state
//! machine and SQLite) reaches a **Host** only through [`Host`]. A Host holds
//! the Clones, and later Prepares revisions and launches, observes and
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

/// A machine gale runs Runs on.
pub trait Host: Send + Sync + 'static {
    /// The Host's name: `local` in v1.
    fn name(&self) -> &'static str;

    /// Clones `spec.url` in full (non-bare) as the Consumer's Clone,
    /// replacing whatever partial Clone a crash left, then checks that the
    /// default branch tip has a root `flake.nix` using spindrift (R-CON-2).
    /// On any failure the Clone is removed.
    fn clone_consumer(&self, spec: CloneSpec) -> HostFuture<'_, Result<Cloned, HostFailure>>;

    /// Deletes the Consumer's Clone, if there is one.
    fn remove_clone<'a>(&'a self, consumer: &'a str) -> HostFuture<'a, std::io::Result<()>>;
}
