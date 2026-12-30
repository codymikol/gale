//! The GitHub [`Forge`]: the adapter over [`crate::github`]'s client and the
//! gale [`Credential`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::actor::Actor;
use crate::blockers::{self, Ref};
use crate::consumers::{self, Repo};
use crate::credential::{Credential, CredentialError, Serving, View};
use crate::github::{GitHub, Lists, PollTarget, Polled, PolledRepo, QueryError, Resolved};
use crate::poll;
use crate::secrets::{GITHUB_FORGE, Name, Scope, Secret, Secrets, SecretsError};
use crate::spindrift;
use crate::store::StoreError;
use tokio::sync::watch;

use super::{
    Forge, ForgeError, ForgeFuture, Health, Issue, IssueRef, NativeBlocker, NativeBlockers,
    Observation, Observed, Reach, RunCredential, RunForge, StateAsk, TouchAsk, Touched, Watch,
};

const UNREADABLE: &str = "gale could not read its credential";

#[derive(Clone)]
pub struct GitHubForge {
    github: GitHub,
    credential: Credential,
    secrets: Secrets,
    git_url: String,
    interval: Duration,
    prefetched: Arc<Mutex<Prefetched>>,
}

impl GitHubForge {
    pub fn new(github: GitHub, credential: Credential, secrets: Secrets) -> GitHubForge {
        GitHubForge {
            github,
            credential,
            secrets,
            git_url: consumers::GITHUB.to_owned(),
            interval: poll::EVERY,
            prefetched: Arc::default(),
        }
    }

    /// Clones from `git_url` rather than GitHub.
    pub fn with_git_url(mut self, git_url: impl Into<String>) -> GitHubForge {
        self.git_url = git_url.into().trim_end_matches('/').to_owned();
        self
    }

    pub fn with_interval(mut self, interval: Duration) -> GitHubForge {
        self.interval = interval;
        self
    }

    async fn observe_into(&self, watches: &[Watch], reach: &mut [Option<Reach>]) -> Health {
        // One group per token (R-POL-1): per App installation, or the one Token.
        let mut groups: Vec<(Secret, Vec<usize>)> = Vec::new();
        for (i, w) in watches.iter().enumerate() {
            let token = match self.credential.serve(Repo::owner_of(&w.repo)).await {
                Ok(Serving::Token(token)) => token,
                Ok(Serving::NoInstallation) => {
                    reach[i] = Some(Reach::NoInstallation);
                    continue;
                }
                Ok(Serving::Failed(failure)) => {
                    return Health::Stopped(failure.reason().to_owned());
                }
                Err(err) => {
                    unreadable(err);
                    return Health::Unknown;
                }
            };
            match groups.iter_mut().find(|(t, _)| *t == token) {
                Some((_, members)) => members.push(i),
                None => groups.push((token, vec![i])),
            }
        }

        let mut health = Health::Ok;
        for (mut token, members) in groups {
            let failed = match self
                .observe_group(&mut token, watches, &members, reach)
                .await
            {
                Ok(()) => continue,
                Err(err) => err,
            };
            let why = failed.to_string();
            for &i in &members {
                match &mut reach[i] {
                    Some(Reach::Reappeared(unread)) => unread.clone_from(&why),
                    other => {
                        other.get_or_insert_with(|| Reach::Failed(why.clone()));
                    }
                }
            }
            match failed {
                ForgeError::Stopped(why) => return Health::Stopped(why),
                _ => health = Health::Failing(why),
            }
        }
        health
    }

    async fn observe_group(
        &self,
        token: &mut Secret,
        watches: &[Watch],
        members: &[usize],
        reach: &mut [Option<Reach>],
    ) -> Result<(), ForgeError> {
        let (unreachable, mut polled): (Vec<usize>, Vec<usize>) =
            members.iter().partition(|&&i| watches[i].unreachable);
        let (unreachable, waiting): (Vec<usize>, Vec<usize>) =
            unreachable.into_iter().partition(|&i| watches[i].recheck);
        for i in waiting {
            reach[i] = Some(Reach::Unreachable);
        }
        if !unreachable.is_empty() {
            let repos: Vec<String> = unreachable
                .iter()
                .map(|&i| watches[i].repo.clone())
                .collect();
            let repos = repos.as_slice();
            let got = self.ask(
                token,
                |t| async move { self.github.reachable(&t, repos).await },
            );
            for (i, seen) in unreachable.into_iter().zip(got.await?) {
                match seen {
                    Some(true) => {
                        polled.push(i);
                        reach[i] = Some(Reach::Reappeared(String::new()));
                    }
                    Some(false) => reach[i] = Some(Reach::Unreachable),
                    None => {
                        reach[i] = Some(Reach::Failed("GitHub did not answer for it".into()));
                    }
                }
            }
        }
        if polled.is_empty() {
            return Ok(());
        }
        let targets: Vec<PollTarget> = polled
            .iter()
            .map(|&i| PollTarget {
                repo: watches[i].repo.clone(),
                lists: lists(&watches[i].labels),
            })
            .collect();
        let answers = self
            .ask(token, |t| {
                let targets = &targets;
                async move { self.github.poll(&t, targets).await }
            })
            .await?;
        for (&i, answer) in polled.iter().zip(answers) {
            reach[i] = Some(match answer {
                Polled::Unreachable => Reach::Unreachable,
                Polled::Failed(why) if watches[i].unreachable => Reach::Reappeared(why),
                Polled::Failed(why) => Reach::Failed(why),
                Polled::Repo(repo) => Reach::Seen(observed(repo, &watches[i].labels)),
            });
        }
        self.resolve_blockers(token, watches, members, reach).await
    }

    /// Names the native blockers of the group's gated issues and, in the same
    /// query, reads the states of those their bodies name (R-POL-3). Failing
    /// to leaves the blockers unnamed, their count standing.
    async fn resolve_blockers(
        &self,
        token: &mut Secret,
        watches: &[Watch],
        members: &[usize],
        reach: &mut [Option<Reach>],
    ) -> Result<(), ForgeError> {
        let mut natives: Vec<IssueRef> = Vec::new();
        let mut states: Vec<IssueRef> = Vec::new();
        for (w, issue) in gated(watches, members, reach) {
            if issue.blockers.total > 0 {
                let r = (w.repo.clone(), issue.number);
                if issue.blockers.open > 0 && !natives.contains(&r) {
                    natives.push(r);
                }
                continue;
            }
            for r in blockers::parse_refs(&issue.body) {
                let r = match r {
                    Ref::Local(n) => (w.repo.clone(), n),
                    Ref::Foreign { repo, number } => (repo, number),
                };
                if !states.contains(&r) && !self.prefetched.lock().unwrap().closed.contains(&r) {
                    states.push(r);
                }
            }
        }
        if natives.is_empty() && states.is_empty() {
            return Ok(());
        }
        match self.resolve(token, &states, &natives).await {
            Ok(resolved) => {
                name(watches, members, reach, &natives, resolved.blockers);
                let mut p = self.prefetched.lock().unwrap();
                for &i in members {
                    let owner = Repo::owner_of(&watches[i].repo).to_owned();
                    p.owners.insert(owner, token.clone());
                }
                for (r, state) in states.into_iter().zip(resolved.states) {
                    if state == Some(false) {
                        p.closed.insert(r.clone());
                    }
                    p.states.entry(r).or_default().push((token.clone(), state));
                }
                Ok(())
            }
            Err(ForgeError::Failed(why)) => {
                tracing::warn!(reason = %why, "resolving blockers failed");
                Ok(())
            }
            Err(err) => {
                // Nothing read is published once the credential has failed.
                for &i in members {
                    if matches!(reach[i], Some(Reach::Seen(_))) {
                        reach[i] = watches[i]
                            .unreachable
                            .then(|| Reach::Reappeared(String::new()));
                    }
                }
                Err(err)
            }
        }
    }

    async fn resolve(
        &self,
        token: &mut Secret,
        states: &[IssueRef],
        natives: &[IssueRef],
    ) -> Result<Resolved, ForgeError> {
        self.ask(token, |t| async move {
            self.github.resolve(&t, states, natives).await
        })
        .await
    }

    /// The positions of `repos` grouped by the token that serves their owner,
    /// leaving out those with no installation.
    async fn by_token<'a>(
        &self,
        repos: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<(Secret, Vec<usize>)>, ForgeError> {
        let mut groups: Vec<(Secret, Vec<usize>)> = Vec::new();
        for (i, repo) in repos.enumerate() {
            let token = match self.credential.serve(Repo::owner_of(repo)).await? {
                Serving::Token(token) => token,
                Serving::NoInstallation => continue,
                Serving::Failed(failure) => {
                    return Err(ForgeError::Stopped(failure.reason().to_owned()));
                }
            };
            match groups.iter_mut().find(|(t, _)| *t == token) {
                Some((_, members)) => members.push(i),
                None => groups.push((token, vec![i])),
            }
        }
        Ok(groups)
    }

    /// Runs `query` with `token`; on a 401, once more with the token the
    /// credential resolves to next, which `token` is left holding.
    async fn ask<T, F, Fut>(&self, token: &mut Secret, query: F) -> Result<T, ForgeError>
    where
        F: Fn(Secret) -> Fut,
        Fut: Future<Output = Result<T, QueryError>>,
    {
        for _ in 0..2 {
            match query(token.clone()).await {
                Ok(answer) => return Ok(answer),
                Err(QueryError::Failed(why)) => return Err(ForgeError::Failed(why)),
                Err(QueryError::Rejected) => match self.credential.rejected(token).await {
                    Ok(Ok(next)) => *token = next,
                    Ok(Err(failure)) => {
                        return Err(ForgeError::Stopped(failure.reason().to_owned()));
                    }
                    Err(err) => return Err(ForgeError::Failed(unreadable(err))),
                },
            }
        }
        Err(ForgeError::Stopped(
            "GitHub rejected the token (401)".into(),
        ))
    }
}

/// The issues of the group whose blockers the Queue waits on.
fn gated<'a>(
    watches: &'a [Watch],
    members: &'a [usize],
    reach: &'a [Option<Reach>],
) -> impl Iterator<Item = (&'a Watch, &'a Issue)> {
    members.iter().flat_map(move |&i| {
        let w = &watches[i];
        let issues = match &reach[i] {
            Some(Reach::Seen(observed)) => observed.issues.as_slice(),
            _ => &[],
        };
        issues
            .iter()
            .filter(|issue| issue.labels.iter().any(|l| w.gated.contains(l)))
            .map(move |issue| (w, issue))
    })
}

/// Puts each of `natives`' blockers on its issue.
fn name(
    watches: &[Watch],
    members: &[usize],
    reach: &mut [Option<Reach>],
    natives: &[IssueRef],
    blockers: Vec<Option<Vec<NativeBlocker>>>,
) {
    let named: HashMap<&IssueRef, Vec<NativeBlocker>> = natives
        .iter()
        .zip(blockers)
        .filter_map(|(r, b)| Some((r, b?)))
        .collect();
    for &i in members {
        let Some(Reach::Seen(observed)) = &mut reach[i] else {
            continue;
        };
        for issue in &mut observed.issues {
            if let Some(b) = named.get(&(watches[i].repo.clone(), issue.number)) {
                issue.blockers.named.clone_from(b);
            }
        }
    }
}

/// How many lists a [`PollTarget`] has.
const LISTS: usize = 5;

/// One label to a list, so that each keeps its own `first` (R-POL-2). The
/// lists are all queried alike, so which label fills which does not matter:
/// only [`observed`] reads a label's position back, and the order of `labels`
/// is the caller's to choose.
fn lists(labels: &[String]) -> Option<Lists> {
    if labels.is_empty() {
        return None;
    }
    let list = |n: usize| labels.iter().skip(n).step_by(LISTS).cloned().collect();
    Some(Lists {
        dispatch: list(0),
        research: list(1),
        recover: list(2),
        failed: list(3),
        in_progress: list(4),
    })
}

/// The union of the repo's lists, each issue once.
fn observed(repo: PolledRepo, labels: &[String]) -> Observed {
    let mut issues: Vec<Issue> = Vec::new();
    let mut at = HashMap::new();
    for (n, list) in [
        repo.dispatch,
        repo.research,
        repo.recover,
        repo.failed,
        repo.in_progress,
    ]
    .into_iter()
    .enumerate()
    {
        for polled in list {
            let i = *at.entry(polled.number).or_insert_with(|| {
                issues.push(Issue {
                    number: polled.number,
                    title: polled.title,
                    updated_at: polled.updated_at,
                    body: polled.body,
                    labels: polled.labels,
                    blockers: NativeBlockers {
                        open: polled.blocked_by,
                        total: polled.total_blocked_by,
                        named: Vec::new(),
                    },
                });
                issues.len() - 1
            });
            // Only an issue's first labels are read, and GitHub matches them
            // whatever their case: the one it was listed by must be there.
            if let (Some(queried), None) = (labels.get(n), labels.get(n + LISTS)) {
                let have = &mut issues[i].labels;
                match have.iter_mut().find(|l| l.eq_ignore_ascii_case(queried)) {
                    Some(l) => l.clone_from(queried),
                    None => have.push(queried.clone()),
                }
            }
        }
    }
    Observed {
        tip: repo.default_branch.map(|(_, oid)| oid),
        issues,
    }
}

fn unresolvable(err: SecretsError) -> ForgeError {
    tracing::error!(%err, "could not resolve the Forge credential");
    ForgeError::Failed("gale could not read the Forge credential".into())
}

fn unreadable(err: StoreError) -> String {
    tracing::error!(%err, "could not read the gale credential");
    UNREADABLE.into()
}

impl Forge for GitHubForge {
    fn name(&self) -> &str {
        GITHUB_FORGE
    }

    fn title(&self) -> &'static str {
        "GitHub"
    }

    fn base_url(&self) -> &str {
        consumers::GITHUB
    }

    fn issue_url(&self, repo: &str, issue: u64) -> String {
        format!("{}/{repo}/issues/{issue}", self.base_url())
    }

    fn next_interval(&self) -> Duration {
        self.interval
    }

    fn observe<'a>(&'a self, watches: &'a [Watch]) -> ForgeFuture<'a, Observation> {
        Box::pin(async move {
            {
                let mut p = self.prefetched.lock().unwrap();
                p.states.clear();
                p.owners.clear();
            }
            let mut reach = vec![None; watches.len()];
            let health = self.observe_into(watches, &mut reach).await;
            // Only a `Stopped` or `Unknown` credential leaves one unanswered.
            let why = match &health {
                Health::Failing(why) | Health::Stopped(why) => why.clone(),
                Health::Ok => String::new(),
                Health::Unknown => UNREADABLE.into(),
            };
            Observation {
                consumers: reach
                    .into_iter()
                    .map(|r| r.unwrap_or_else(|| Reach::Failed(why.clone())))
                    .collect(),
                health,
            }
        })
    }

    fn states<'a>(
        &'a self,
        asks: &'a [StateAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<bool>>, ForgeError>> {
        Box::pin(async move {
            let mut out = vec![None; asks.len()];
            let mut outcome = Partial::default();
            let groups = match self.by_token(asks.iter().map(|a| a.by.as_str())).await {
                Ok(groups) => groups,
                // The credential may have stopped part way through `observe`:
                // what it read before then still stands.
                Err(err @ ForgeError::Stopped(_)) => {
                    let read = self.prefetched.lock().unwrap().all(asks);
                    return read.ok_or(err);
                }
                Err(err) => return Err(err),
            };
            for (mut token, members) in groups {
                let mut states: HashMap<&IssueRef, Option<bool>> = HashMap::new();
                let mut refs: Vec<IssueRef> = Vec::new();
                {
                    let p = self.prefetched.lock().unwrap();
                    for &i in &members {
                        let r = &asks[i].issue;
                        if let Some(state) = p.read(&token, r) {
                            states.insert(r, state);
                        } else if !refs.contains(r) {
                            refs.push(r.clone());
                        }
                    }
                }
                outcome.answered |= !states.is_empty();
                let resolved = match refs.is_empty() {
                    true => None,
                    false => outcome.note(self.resolve(&mut token, &refs, &[]).await)?,
                };
                for i in members {
                    let asked = refs.iter().position(|r| *r == asks[i].issue);
                    let fresh = asked.and_then(|n| resolved.as_ref()?.states.get(n).copied());
                    out[i] = states.get(&asks[i].issue).copied().or(fresh).flatten();
                }
            }
            outcome.finish(out)
        })
    }

    fn touches<'a>(
        &'a self,
        asks: &'a [TouchAsk],
    ) -> ForgeFuture<'a, Result<Vec<Option<Touched>>, ForgeError>> {
        Box::pin(async move {
            let mut out = vec![None; asks.len()];
            let mut outcome = Partial::default();
            for (mut token, members) in self.by_token(asks.iter().map(|a| a.repo.as_str())).await? {
                let group: Vec<TouchAsk> = members.iter().map(|&i| asks[i].clone()).collect();
                let group = group.as_slice();
                let got = self.ask(&mut token, |t| async move {
                    self.github.touches(&t, group).await
                });
                let answers = outcome.note(got.await)?.into_iter().flatten();
                for (i, answer) in members.into_iter().zip(answers) {
                    out[i] = answer;
                }
            }
            outcome.finish(out)
        })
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
            let token = self
                .credential
                .token_for(Repo::owner_of(repo))
                .await?
                .map_err(|failure| ForgeError::Stopped(failure.reason().to_owned()))?;
            let written = if create {
                match self.github.create_label(&token, repo, add).await {
                    Ok(()) => {
                        self.github
                            .move_labels(&token, repo, issue, add, "the label", remove)
                            .await
                    }
                    Err(why) => Err(why),
                }
            } else {
                self.github.relabel(&token, repo, issue, add, remove).await
            };
            written.map_err(ForgeError::Failed)
        })
    }

    fn run_forge<'a>(
        &'a self,
        consumer: &'a str,
        repo: &'a str,
    ) -> ForgeFuture<'a, Result<RunForge, ForgeError>> {
        Box::pin(async move {
            let name = Name::parse(spindrift::FORGE_SECRET).expect("a valid name");
            let own = Scope::Consumer(consumer.to_owned());
            // The Consumer's own entry comes before the App's token (ADR 0013).
            let app = match self.secrets.entry(&own, &name).await {
                Ok(_) => Ok(None),
                Err(SecretsError::NotFound) => {
                    self.credential.app_forge(Repo::owner_of(repo)).await?
                }
                Err(err) => return Err(unresolvable(err)),
            };
            let mut refresh_file = None;
            let credential = match app {
                Ok(Some(app)) => {
                    refresh_file = Some(app.refresh_file);
                    RunCredential::Minted(Ok(app.token))
                }
                Err(failure) => RunCredential::Minted(Err(failure)),
                Ok(None) => match self.secrets.resolve_for(consumer, &name).await {
                    Ok(entry) => RunCredential::Entry(entry),
                    Err(SecretsError::NotFound) => RunCredential::Unset,
                    Err(err) => return Err(unresolvable(err)),
                },
            };
            let flags = refresh_file
                .as_deref()
                .map(|file| spindrift::refresh_file_args(file).to_vec())
                .unwrap_or_default();
            Ok(RunForge {
                secret: spindrift::FORGE_SECRET,
                credential,
                refresh_file,
                flags,
                clone_url: format!("{}/{repo}.git", self.git_url),
                askpass_user: "x-access-token",
            })
        })
    }

    fn relist(&self) -> ForgeFuture<'_, ()> {
        Box::pin(async move {
            if let Err(err) = self.credential.relist().await {
                tracing::error!(%err, "could not re-list the App's installations");
            }
        })
    }

    fn test(&self, actor: Actor) -> ForgeFuture<'_, Result<View, CredentialError>> {
        Box::pin(self.credential.test(actor))
    }

    fn view(&self) -> ForgeFuture<'_, Result<View, StoreError>> {
        Box::pin(self.credential.view())
    }

    fn held_token(&self) -> Option<Secret> {
        self.credential.held_token()
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.credential.changes()
    }
}

/// The states of the issues bodies named, read along with the last
/// observation so that asking for them costs no second query.
#[derive(Default)]
struct Prefetched {
    /// By the token that read each: another may see differently.
    states: HashMap<IssueRef, Vec<(Secret, Option<bool>)>>,
    /// The token each owner's repos were read with: a stopped credential no
    /// longer serves it.
    owners: HashMap<String, Secret>,
    /// Seen closed; not read along again, as the Queue does not ask for them
    /// again.
    closed: HashSet<IssueRef>,
}

impl Prefetched {
    fn read(&self, token: &Secret, issue: &IssueRef) -> Option<Option<bool>> {
        let read = self.states.get(issue)?;
        let (_, state) = read.iter().find(|(t, _)| t == token)?;
        Some(*state)
    }

    /// Every ask's answer, or `None` when any was not read.
    fn all(&self, asks: &[StateAsk]) -> Option<Vec<Option<bool>>> {
        asks.iter()
            .map(|a| self.read(self.owners.get(Repo::owner_of(&a.by))?, &a.issue))
            .collect()
    }
}

/// The outcome of asking group by group: one group's failure leaves its
/// answers empty, and fails the call only when no group answered.
#[derive(Default)]
struct Partial {
    answered: bool,
    failed: Option<String>,
}

impl Partial {
    fn note<T>(&mut self, got: Result<T, ForgeError>) -> Result<Option<T>, ForgeError> {
        match got {
            Ok(answer) => {
                self.answered = true;
                Ok(Some(answer))
            }
            Err(ForgeError::Failed(why)) => {
                tracing::warn!(reason = %why, "asking GitHub failed");
                self.failed = Some(why);
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    fn finish<T>(self, answers: T) -> Result<T, ForgeError> {
        match self.failed {
            Some(why) if !self.answered => Err(ForgeError::Failed(why)),
            _ => Ok(answers),
        }
    }
}
