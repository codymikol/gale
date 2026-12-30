//! A [`Forge`] held in memory, for tests of what sits above the seam.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::actor::Actor;
use crate::credential::{self, CredentialError, CredentialKind, View};
use crate::spindrift;
use crate::store::StoreError;
use tokio::sync::watch;

use super::{
    Forge, ForgeError, ForgeFuture, Health, Issue, IssueRef, NativeBlocker, NativeBlockers,
    Observation, Observed, Reach, RunCredential, RunForge, StateAsk, TouchAsk, Touched, Watch,
};

/// When every seeded issue was last updated.
const UPDATED_AT: &str = "2026-01-01T00:00:00Z";

const UNKNOWN: &str = "gale could not read its own state";

/// A [`Forge::relabel`] that was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relabel {
    pub repo: String,
    pub issue: u64,
    pub add: String,
    pub remove: Vec<String>,
    pub create: bool,
}

/// An issue to put in a [`MemoryForge`]: open unless said otherwise.
#[derive(Debug, Clone)]
pub struct SeedIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub closed: bool,
    pub blocked_by: Vec<IssueRef>,
}

impl SeedIssue {
    pub fn new(number: u64, title: &str) -> SeedIssue {
        SeedIssue {
            number,
            title: title.to_owned(),
            body: String::new(),
            labels: Vec::new(),
            closed: false,
            blocked_by: Vec::new(),
        }
    }

    pub fn label(mut self, label: &str) -> SeedIssue {
        self.labels.push(label.to_owned());
        self
    }

    pub fn body(mut self, body: &str) -> SeedIssue {
        self.body = body.to_owned();
        self
    }

    pub fn closed(mut self) -> SeedIssue {
        self.closed = true;
        self
    }

    pub fn blocked_by(mut self, repo: &str, number: u64) -> SeedIssue {
        self.blocked_by.push((repo.to_owned(), number));
        self
    }
}

#[derive(Default)]
struct Repo {
    tip: Option<String>,
    /// What `observe` answers instead of showing it.
    reach: Option<Reach>,
    issues: BTreeMap<u64, SeedIssue>,
    /// Open PRs' changed files, by head branch.
    pulls: HashMap<String, Vec<String>>,
    labels: Vec<String>,
}

#[derive(Default)]
struct State {
    repos: HashMap<String, Repo>,
    relabels: Vec<Relabel>,
    tested: bool,
    delay: Duration,
    relabel_delay: Duration,
    relists: usize,
    /// `None` for [`RunCredential::Unset`].
    run_credential: Option<RunCredential>,
    health: Health,
}

impl State {
    fn open(&self, (repo, number): &IssueRef) -> Option<bool> {
        let issue = self.seen(repo)?.issues.get(number)?;
        Some(!issue.closed)
    }

    /// A Token from a Command, which failed only if the Forge is `Stopped`.
    fn view(&self) -> View {
        let (status, reason) = match &self.health {
            _ if !self.tested => (credential::Health::Untested, None),
            Health::Stopped(why) => (credential::Health::Failed, Some(why.clone())),
            _ => (credential::Health::Ok, None),
        };
        View {
            kind: Some(CredentialKind::Token),
            app_id: None,
            from: None,
            command: None,
            value_set_at: None,
            status,
            reason,
            expires_at: None,
            warning: None,
            bot: None,
            installations: None,
        }
    }

    fn check(&self) -> Result<(), ForgeError> {
        match &self.health {
            Health::Ok => Ok(()),
            Health::Failing(why) => Err(ForgeError::Failed(why.clone())),
            Health::Stopped(why) => Err(ForgeError::Stopped(why.clone())),
            Health::Unknown => Err(ForgeError::Failed(UNKNOWN.into())),
        }
    }

    /// The repo, when the credential can see it.
    fn seen(&self, repo: &str) -> Option<&Repo> {
        self.repos.get(repo).filter(|r| r.reach.is_none())
    }

    fn blockers(&self, issue: &SeedIssue) -> NativeBlockers {
        let named: Vec<NativeBlocker> = issue
            .blocked_by
            .iter()
            .map(|r| NativeBlocker {
                repo: r.0.clone(),
                number: r.1,
                open: self.open(r) != Some(false),
            })
            .collect();
        NativeBlockers {
            open: named.iter().filter(|b| b.open).count() as u64,
            total: named.len() as u64,
            named,
        }
    }

    fn observed(&self, repo: &Repo, labels: &[String]) -> Observed {
        // A label matches whatever its case, as on GitHub, and reads as watched.
        let watched = |have: &String| labels.iter().find(|w| w.eq_ignore_ascii_case(have));
        Observed {
            tip: repo.tip.clone(),
            issues: repo
                .issues
                .values()
                .filter(|i| !i.closed && i.labels.iter().any(|l| watched(l).is_some()))
                .map(|i| Issue {
                    number: i.number,
                    title: i.title.clone(),
                    updated_at: UPDATED_AT.to_owned(),
                    body: i.body.clone(),
                    labels: i
                        .labels
                        .iter()
                        .map(|l| watched(l).unwrap_or(l).clone())
                        .collect(),
                    blockers: self.blockers(i),
                })
                .collect(),
        }
    }
}

/// The in-memory adapter. A clone is a handle on the same forge, so a test
/// keeps one to script and inspect.
#[derive(Clone)]
pub struct MemoryForge {
    name: String,
    base_url: String,
    state: Arc<Mutex<State>>,
    changed: watch::Sender<u64>,
}

impl MemoryForge {
    pub fn new(name: impl Into<String>) -> MemoryForge {
        let name = name.into();
        MemoryForge {
            base_url: format!("https://{name}.invalid"),
            name,
            state: Arc::default(),
            changed: watch::channel(0).0,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn add_repo(&self, repo: &str) {
        self.state().repos.entry(repo.to_owned()).or_default();
    }

    pub fn set_tip(&self, repo: &str, tip: &str) {
        self.state().repos.entry(repo.to_owned()).or_default().tip = Some(tip.to_owned());
    }

    /// Answers `reach` for `repo` until given `None`.
    pub fn set_reach(&self, repo: &str, reach: Option<Reach>) {
        self.state().repos.entry(repo.to_owned()).or_default().reach = reach;
    }

    /// Opens a PR in `repo` from `branch` that changes `files`.
    pub fn open_pull(&self, repo: &str, branch: &str, files: &[&str]) {
        let files = files.iter().map(|f| f.to_string()).collect();
        let mut state = self.state();
        let repo = state.repos.entry(repo.to_owned()).or_default();
        repo.pulls.insert(branch.to_owned(), files);
    }

    pub fn labels_of(&self, repo: &str, issue: u64) -> Vec<String> {
        let state = self.state();
        let issue = state.repos.get(repo).and_then(|r| r.issues.get(&issue));
        issue.map(|i| i.labels.clone()).unwrap_or_default()
    }

    /// The labels a `create` relabel made in `repo`.
    pub fn repo_labels(&self, repo: &str) -> Vec<String> {
        let state = self.state();
        state
            .repos
            .get(repo)
            .map(|r| r.labels.clone())
            .unwrap_or_default()
    }

    /// What every `run_forge` hands out from now on.
    pub fn set_run_credential(&self, credential: RunCredential) {
        self.state().run_credential = Some(credential);
    }

    /// Makes each `relabel` take `delay`.
    pub fn set_relabel_delay(&self, delay: Duration) {
        self.state().relabel_delay = delay;
    }

    /// Makes each `observe` take `delay`.
    pub fn set_delay(&self, delay: Duration) {
        self.state().delay = delay;
    }

    pub fn relists(&self) -> usize {
        self.state().relists
    }

    /// Every relabel done, in order.
    pub fn relabels(&self) -> Vec<Relabel> {
        self.state().relabels.clone()
    }

    /// The health every call meets from now on: unless `Ok`, nothing is
    /// answered.
    pub fn set_health(&self, health: Health) {
        self.state().health = health;
        self.changed.send_modify(|n| *n += 1);
    }

    /// Adds `issue` to `repo`, replacing any with its number.
    pub fn put_issue(&self, repo: &str, issue: SeedIssue) {
        let mut state = self.state();
        let repo = state.repos.entry(repo.to_owned()).or_default();
        repo.issues.insert(issue.number, issue);
    }
}

impl Forge for MemoryForge {
    fn name(&self) -> &str {
        &self.name
    }

    fn title(&self) -> &'static str {
        "Memory"
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn issue_url(&self, repo: &str, issue: u64) -> String {
        format!("{}/{repo}/issues/{issue}", self.base_url)
    }

    fn next_interval(&self) -> Duration {
        Duration::from_secs(60)
    }

    fn run_forge<'a>(
        &'a self,
        _consumer: &'a str,
        repo: &'a str,
    ) -> ForgeFuture<'a, Result<RunForge, ForgeError>> {
        Box::pin(async move {
            let credential = self.state().run_credential.clone();
            Ok(RunForge {
                secret: spindrift::FORGE_SECRET,
                credential: credential.unwrap_or(RunCredential::Unset),
                refresh_file: None,
                flags: Vec::new(),
                clone_url: format!("{}/{repo}.git", self.base_url),
                askpass_user: "x-access-token",
            })
        })
    }

    fn relist(&self) -> ForgeFuture<'_, ()> {
        Box::pin(async move { self.state().relists += 1 })
    }

    fn test(&self, _actor: Actor) -> ForgeFuture<'_, Result<View, CredentialError>> {
        Box::pin(async move {
            let view = {
                let mut state = self.state();
                state.tested = true;
                state.view()
            };
            self.changed.send_modify(|n| *n += 1);
            Ok(view)
        })
    }

    fn view(&self) -> ForgeFuture<'_, Result<View, StoreError>> {
        Box::pin(async move { Ok(self.state().view()) })
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn relabel<'a>(
        &'a self,
        repo: &'a str,
        issue: u64,
        add: &'a str,
        remove: &'a [String],
        create: bool,
    ) -> ForgeFuture<'a, Result<(), ForgeError>> {
        Box::pin(async move {
            let delay = self.state().relabel_delay;
            tokio::time::sleep(delay).await;
            let mut state = self.state();
            state.check()?;
            let missing = || ForgeError::Failed(format!("there is no {repo}#{issue}"));
            let held = state.repos.get_mut(repo).ok_or_else(missing)?;
            let labels = &mut held.issues.get_mut(&issue).ok_or_else(missing)?.labels;
            if !labels.iter().any(|l| l == add) {
                labels.push(add.to_owned());
            }
            labels.retain(|l| !remove.contains(l));
            if create && !held.labels.iter().any(|l| l == add) {
                held.labels.push(add.to_owned());
            }
            state.relabels.push(Relabel {
                repo: repo.to_owned(),
                issue,
                add: add.to_owned(),
                remove: remove.to_vec(),
                create,
            });
            Ok(())
        })
    }

    fn touches<'a>(
        &'a self,
        asks: &'a [TouchAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<Touched>>, ForgeError>> {
        Box::pin(async move {
            let state = self.state();
            state.check()?;
            Ok(asks
                .iter()
                .map(|a| {
                    let repo = state.seen(&a.repo)?;
                    Some(Touched {
                        body: repo.issues.get(&a.number).map(|i| i.body.clone()),
                        pr_files: repo.pulls.get(&a.branch).cloned().unwrap_or_default(),
                    })
                })
                .collect())
        })
    }

    fn states<'a>(
        &'a self,
        asks: &'a [StateAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<bool>>, ForgeError>> {
        Box::pin(async move {
            let state = self.state();
            state.check()?;
            Ok(asks.iter().map(|a| state.open(&a.issue)).collect())
        })
    }

    fn observe<'a>(&'a self, watches: &'a [Watch]) -> ForgeFuture<'a, Observation> {
        Box::pin(async move {
            let delay = self.state().delay;
            tokio::time::sleep(delay).await;
            let state = self.state();
            let consumers = watches
                .iter()
                .map(|w| match state.repos.get(&w.repo) {
                    _ if let Health::Failing(why) | Health::Stopped(why) = &state.health => {
                        Reach::Failed(why.clone())
                    }
                    _ if state.health == Health::Unknown => Reach::Failed(UNKNOWN.into()),
                    Some(Repo {
                        reach: Some(Reach::NoInstallation),
                        ..
                    }) => Reach::NoInstallation,
                    _ if w.unreachable && !w.recheck => Reach::Unreachable,
                    None => Reach::Unreachable,
                    Some(Repo {
                        reach: Some(reach), ..
                    }) => reach.clone(),
                    Some(repo) => Reach::Seen(state.observed(repo, &w.labels)),
                })
                .collect();
            Observation {
                consumers,
                health: state.health.clone(),
            }
        })
    }
}
