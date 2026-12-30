//! What gale asks of a Forge (ADR 0015), in gale's terms rather than any
//! API's query shapes. One [`Forge`] is one stored Forge.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::OptionalExtension;
use tokio::sync::watch;

use crate::actor::Actor;
use crate::credential::{CredentialError, View};
use crate::secrets::{self, Failure, GITHUB_FORGE, Secret};
use crate::store::{Store, StoreError};

pub mod github;
pub mod memory;
pub mod token;

pub type ForgeFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// An issue somewhere on a Forge: `owner/name` and its number.
pub type IssueRef = (String, u64);

/// One Forge, behind which its API, batching and tokens stay. Object safe.
pub trait Forge: Send + Sync + 'static {
    /// Its row id in the `forges` table.
    fn name(&self) -> &str;

    /// What to call it to the Operator: `GitHub`.
    fn title(&self) -> &'static str;

    /// Where its web pages are: only issue URLs under this are references in
    /// its issues' bodies.
    fn base_url(&self) -> &str;

    fn issue_url(&self, repo: &str, issue: u64) -> String;

    /// How long to wait before the next `observe`.
    fn next_interval(&self) -> Duration;

    /// Whether [`Forge::next_interval`] is longer than usual to stay within a
    /// rate limit.
    fn stretched(&self) -> bool {
        false
    }

    /// Each watched Consumer as the Forge has it now, and how the Forge is
    /// doing.
    fn observe<'a>(&'a self, watches: &'a [Watch]) -> ForgeFuture<'a, Observation>;

    /// Whether each issue a body names is open, in the order asked; `None`
    /// for one gale cannot see.
    fn states<'a>(
        &'a self,
        asks: &'a [StateAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<bool>>, ForgeError>>;

    /// Each issue's body and open-PR files, in the order asked; `None` for a
    /// repo gale cannot see. How fresh is the adapter's choice.
    fn touches<'a>(
        &'a self,
        asks: &'a [TouchAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<Touched>>, ForgeError>>;

    /// gale's only write: puts `add` on the issue, then takes `remove` off
    /// (ones it does not carry are fine). With `create`, `add` is first
    /// created in the repo if it is missing.
    fn relabel<'a>(
        &'a self,
        repo: &'a str,
        issue: u64,
        add: &'a str,
        remove: &'a [String],
        create: bool,
    ) -> ForgeFuture<'a, Result<(), ForgeError>>;

    /// What a Run, a clone or a fetch of the Consumer's `repo` needs.
    fn run_forge<'a>(
        &'a self,
        consumer: &'a str,
        repo: &'a str,
    ) -> ForgeFuture<'a, Result<RunForge, ForgeError>>;

    /// A Consumer turned Unreachable: re-reads what the credential can see
    /// (R-SEC-5).
    fn relist(&self) -> ForgeFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Tests the gale credential and records that `actor` did (R-SEC-7).
    fn test(&self, actor: Actor) -> ForgeFuture<'_, Result<View, CredentialError>>;

    /// The gale credential as the API shows it.
    fn view(&self) -> ForgeFuture<'_, Result<View, StoreError>>;

    /// What the gale credential holds in memory, without resolving it: for a
    /// GitHub App, the App's private key, so check the credential's kind first.
    fn held_token(&self) -> Option<Secret> {
        None
    }

    /// Ticks when [`Forge::view`] may answer differently.
    fn changes(&self) -> watch::Receiver<u64>;
}

/// The adapter of each stored Forge gale has one for.
#[derive(Clone, Default)]
pub struct Forges(Arc<[Arc<dyn Forge>]>);

impl Forges {
    pub fn new(all: Vec<Arc<dyn Forge>>) -> Forges {
        Forges(all.into())
    }

    pub fn each(&self) -> &[Arc<dyn Forge>] {
        &self.0
    }

    /// [`Forge::run_forge`] of the Consumer's Forge.
    pub async fn run_forge(&self, store: &Store, consumer: &str) -> Result<RunForge, ForgeError> {
        let name = consumer.to_owned();
        let row = store
            .call(move |conn| {
                conn.query_row(
                    "SELECT forge, repo FROM consumers WHERE name = ?1",
                    [name],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
            })
            .await?;
        // No such Consumer has only what a Secret scope of its name holds.
        let (forge, repo) = row.unwrap_or_else(|| (GITHUB_FORGE.to_owned(), String::new()));
        let adapter = self.0.iter().find(|f| f.name() == forge).ok_or_else(|| {
            ForgeError::Failed(format!("gale has no adapter for the Forge {forge}"))
        })?;
        adapter.run_forge(consumer, &repo).await
    }
}

#[derive(Debug, Clone)]
pub struct RunForge {
    /// The Secret its Forge credential is passed in: `GH_TOKEN`.
    pub secret: &'static str,
    pub credential: RunCredential,
    /// Kept current by the adapter while the Run lives.
    pub refresh_file: Option<PathBuf>,
    /// Arguments spindrift takes because of this Forge, the refresh file's
    /// among them.
    pub flags: Vec<String>,
    /// Never carries a credential.
    pub clone_url: String,
    /// The user git's askpass answers with.
    pub askpass_user: &'static str,
}

/// The Forge credential, in ADR 0013's order.
#[derive(Debug, Clone)]
pub enum RunCredential {
    /// None is set anywhere.
    Unset,
    /// The Secret entry that applies, resolved or not.
    Entry(secrets::Resolved),
    /// A token the adapter made itself (GitHub's App), or why it could not.
    Minted(Result<Secret, Failure>),
}

/// Why a call to a Forge did not do it.
#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    /// The gale credential cannot serve it: why. Polling stops on this.
    #[error("{0}")]
    Stopped(String),
    /// In words gale wrote.
    #[error("{0}")]
    Failed(String),
    /// gale could not read its own state.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// An issue a body names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateAsk {
    /// The repo of the Consumer whose issue named it: gale asks with that
    /// repo's access, which may not reach all the Forge holds.
    pub by: String,
    pub issue: IssueRef,
}

/// What to observe of one Consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    /// The Consumer's name.
    pub consumer: String,
    /// `owner/name`.
    pub repo: String,
    /// The open issues wanted are those carrying any of these; empty reads
    /// none (a Consumer with no Prepared revision has no labels yet).
    pub labels: Vec<String>,
    /// Of `labels`, those whose issues wait on their blockers: an adapter
    /// may leave the native blockers of other issues unnamed.
    pub gated: Vec<String>,
    /// It is Unreachable: it is read only if a `recheck` sees it.
    pub unreachable: bool,
    /// Check cheaply whether an Unreachable one can be seen again. Without,
    /// it is answered [`Reach::Unreachable`] unasked, unless the credential
    /// itself says more.
    pub recheck: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// One per [`Watch`], in its order.
    pub consumers: Vec<Reach>,
    pub health: Health,
}

/// How the Forge is doing, as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Health {
    #[default]
    Ok,
    /// It could not be asked, or failed to answer: why.
    Failing(String),
    /// The gale credential failed: nothing is asked until it works. Why.
    Stopped(String),
    /// gale could not read its own state, so nothing was learned of the
    /// Forge.
    Unknown,
}

/// Whether the Forge showed a Consumer, and what it showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Seen(Observed),
    /// The gale credential cannot see it (R-POL-5).
    Unreachable,
    /// The credential has no installation for its owner (GitHub's App).
    NoInstallation,
    /// Not answered for it this time: why, in words gale wrote.
    Failed(String),
    /// The check of an Unreachable one saw it, but it was then not read: why.
    Reappeared(String),
}

/// A Consumer's repo as observed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Observed {
    /// The default branch's tip commit, when it has one.
    pub tip: Option<String>,
    /// The open issues carrying any watched label, each once, in no
    /// particular order. Which list one is in is read from its labels.
    pub issues: Vec<Issue>,
}

/// An open issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    /// RFC 3339.
    pub updated_at: String,
    pub body: String,
    pub labels: Vec<String>,
    pub blockers: NativeBlockers,
}

/// An issue's native blockers, as the Forge's own links have them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NativeBlockers {
    pub open: u64,
    /// Open and closed. With none, the body's references apply.
    pub total: u64,
    /// Those the adapter could name: possibly only some, or none, of them.
    pub named: Vec<NativeBlocker>,
}

/// An issue whose touch-set gale needs (R-RUN-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TouchAsk {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    /// The head branch its open PR would be from.
    pub branch: String,
}

/// What was learned of one issue's touch-set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Touched {
    /// Its body; `None` when gale cannot see the issue.
    pub body: Option<String>,
    /// The changed files of its open PR from the asked branch, if any.
    pub pr_files: Vec<String>,
}

/// A native blocker: where it is and whether it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBlocker {
    pub repo: String,
    pub number: u64,
    pub open: bool,
}
