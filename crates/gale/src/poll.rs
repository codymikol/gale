//! Polling GitHub (R-POL-1 to R-POL-5) and the **Queue** it shows (R-RUN-1).
//!
//! Every [`EVERY`], gale polls every cloned Consumer with the gale
//! credential: Consumers are grouped by the token that serves them, and
//! each group is asked in `Poll` queries of 50 or fewer ([`GitHub::poll`]).
//! A Consumer with a Prepared revision has its three label lists read
//! (dispatch, research, recover trigger, with the label names Prepare
//! read); one without is asked only for its default branch tip.
//!
//! Blockers: native open-blocker counts come with the poll; native
//! blockers are named, and body-declared ones resolved, with one `Refs`
//! query per 100 issues. Closed body refs are remembered, as closed is
//! final enough. Ended Runs' issues the poll did not read have their state
//! asked with a `Refs` query per Consumer, and only a closed one is hidden.
//!
//! Touch-sets (R-RUN-2): each poll asks, with `Touches` queries, for the
//! body and open-PR changed files of every touch-gated item (dispatch and
//! recover) and every live Run's issue, which spindrift has usually moved
//! off the polled lists. An item's touch-set is its declared `## Touches`
//! plus those files; a live Run keeps its last known one when a query
//! fails.
//!
//! When GitHub's default branch tip differs from the Clone's, the Consumer
//! is fetched (at most one fetch each at a time), which Prepares the new
//! tip (R-CON-4). A Consumer the credential cannot see is Unreachable: it
//! is left out of polls, and a cheap `Reach` query every [`RECHECK_EVERY`]
//! clears it once it can be seen again. A failing gale credential stops
//! polling for all of gale, and `status.poll` says why.
//!
//! Poll results live in memory only (R-POL-4): each Consumer's [`Queue`]
//! is published whole on the state stream and served by
//! `GET /api/consumers/{name}/queue`, with each candidate's position and
//! verdict from the last admission walk.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::actor::Actor;
use crate::admission::walk::{self, Code, Key, Verdict, Walk};
use crate::blockers::{self, Ref};
use crate::consumers::{CloneState, Consumers, ConsumersError, Repo, Snapshot};
use crate::credential::{Credential, Serving};
use crate::events::{Events, Kind};
use crate::github::{
    self, GitHub, IssueRef, Lists, NativeBlocker, PollTarget, Polled, PolledIssue, PolledRepo,
    QueryError, Resolved, TouchAsk, Touched,
};
use crate::host::{Host, Traces};
use crate::runs::{self, Control, Filter, Overlay, Run, RunState, Runs, Status};
use crate::secrets::Secret;
use crate::spindrift::{self, Labels, Tier};
use crate::touches;

/// How often gale polls (R-POL-1).
pub const EVERY: Duration = Duration::from_secs(60);

/// How often gale checks whether Unreachable Consumers can be seen again.
pub const RECHECK_EVERY: Duration = Duration::from_secs(5 * 60);

/// Which spindrift queue a Queue item is in: its **Kind**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    Dispatch,
    Research,
    Recover,
}

impl QueueKind {
    /// The Kind as spindrift's verb and gale's wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            QueueKind::Dispatch => "dispatch",
            QueueKind::Research => "research",
            QueueKind::Recover => "recover",
        }
    }

    pub fn parse(text: &str) -> Option<QueueKind> {
        Some(match text {
            "dispatch" => QueueKind::Dispatch,
            "research" => QueueKind::Research,
            "recover" => QueueKind::Recover,
            _ => return None,
        })
    }
}

/// A Queue item's status (R-RUN-1), or its live Run's state (R-WEB-3:
/// rows are issues, and an issue being worked shows its Run). Touch-gated
/// comes from the admission walk's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    Eligible,
    Recover,
    Blocked,
    TouchGated,
    /// spindrift shows it in progress, but nothing holds its claim and gale
    /// did not start it (R-REC-4): treated as locked, left to the Operator.
    Stranded,
    /// spindrift failed it with an unexpected reason, but gale stopped
    /// recovering it on its own (R-REC-1): left to the Operator.
    Failed,
    Starting,
    Running,
    Gating,
    Stopping,
    Cancelling,
    // The issue's latest Run ended and no Queue list holds it now: its
    // Run's status (R-WEB-3). `Failed` above doubles as a failed Run's.
    StartupFailed,
    Ambiguous,
    Recoverable,
    Lost,
    Complete,
    Declined,
    Cancelled,
}

/// One issue in a Consumer's Queue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub kind: QueueKind,
    pub status: ItemStatus,
    /// The status's reason, as a sentence.
    pub reason: String,
    /// The open blockers, as the app names them: `#12`, `acme/web#6`.
    pub blockers: Vec<String>,
    pub updated_at: String,
    /// The live Run working it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// spindrift's Dispatch priority tier, from its priority labels.
    pub tier: Tier,
    /// Its place in the last admission walk, while it is a candidate
    /// (R-ADM-4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
    /// Why it did or did not launch in that walk; its sentence is the
    /// item's `reason`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Code>,
    /// Its touch-set: the globs its body's `## Touches` declares, then its
    /// open PR's changed files (R-RUN-2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    /// A recover of an `agent-failed` issue, not one the trigger label asked
    /// for: it counts towards the automatic recover cap (R-REC-1).
    #[serde(skip)]
    pub failed_recover: bool,
    /// The controls its ended Run allows (R-RUN-6): Retry, Recover.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
    /// The issue is closed on the forge, so only its ended Run keeps it in
    /// the Queue; the web hides it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

/// The `queue` snapshot (R-API-1): one Consumer's whole Queue.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Queue {
    pub consumer: String,
    /// When it was last polled; `None` before the first poll.
    pub polled_at: Option<String>,
    pub items: Vec<Item>,
    /// Which poll this is, counting up across all Consumers: admission
    /// launches an issue at most once per poll that shows it eligible.
    #[serde(skip)]
    pub poll: u64,
    /// When this poll asked GitHub, in Unix milliseconds: a Run that ended
    /// after then is newer than the labels it read.
    #[serde(skip)]
    pub asked_ms: i64,
}

impl Queue {
    fn empty(consumer: &str) -> Queue {
        Queue {
            consumer: consumer.to_owned(),
            polled_at: None,
            items: Vec::new(),
            poll: 0,
            asked_ms: 0,
        }
    }

    /// The Queue with each live Run shown on its issue, adding the issue
    /// when the poll no longer lists it (spindrift swapped its label on
    /// claiming it); then a row for each issue whose latest Run ended and
    /// that no list holds now, with that Run's status (R-WEB-3: rows are
    /// issues). An issue listed by a poll after its Run ended shows as
    /// polled (labels win); a poll from before then is out of date for it.
    fn with_runs(mut self, live: &[Run], ended: &[Run], closed: &HashSet<Key>) -> Queue {
        for run in ended.iter().filter(|r| r.consumer == self.consumer) {
            if live.iter().any(|l| l.issue == run.issue) {
                continue;
            }
            // The poll asked GitHub before the Run ended: its labels are
            // older than the Run's ending.
            let stale = run
                .ended_at
                .as_deref()
                .and_then(rfc3339_ms)
                .is_some_and(|ended| self.asked_ms < ended);
            // A failed automatic recover leaves the issue as it was: gale is
            // still recovering it (R-REC-1), as its polled row says.
            let recovering = run.kind == QueueKind::Recover
                && run.actor == Actor::Gale
                && run.status == Status::Failed;
            if let Some(at) = self.items.iter().position(|i| i.number == run.issue) {
                if !stale || recovering {
                    continue;
                }
                self.items.remove(at);
            }
            let Some(status) = ended_status(run) else {
                continue;
            };
            self.items.push(Item {
                number: run.issue,
                title: run.title.clone(),
                kind: run.kind,
                status,
                reason: run.reason.clone().unwrap_or_default(),
                blockers: Vec::new(),
                updated_at: run.ended_at.clone().unwrap_or(run.created_at.clone()),
                run: Some(run.id.clone()),
                tier: Tier::Normal,
                position: None,
                verdict: None,
                touches: Vec::new(),
                failed_recover: false,
                controls: run.controls.clone(),
                closed: closed.contains(&(self.consumer.clone(), run.issue)),
            });
        }
        for run in live.iter().filter(|r| r.consumer == self.consumer) {
            let status = match (run.overlay, run.state) {
                (Some(Overlay::Stopping), _) => ItemStatus::Stopping,
                (Some(Overlay::Cancelling), _) => ItemStatus::Cancelling,
                (None, RunState::Starting) => ItemStatus::Starting,
                (None, RunState::Gating) => ItemStatus::Gating,
                (None, _) => ItemStatus::Running,
            };
            let item = match self.items.iter_mut().find(|i| i.number == run.issue) {
                Some(item) => item,
                None => {
                    self.items.push(Item {
                        number: run.issue,
                        title: run.title.clone(),
                        kind: run.kind,
                        status,
                        reason: String::new(),
                        blockers: Vec::new(),
                        updated_at: run.created_at.clone(),
                        run: None,
                        tier: Tier::Normal,
                        position: None,
                        verdict: None,
                        touches: Vec::new(),
                        failed_recover: false,
                        controls: Vec::new(),
                        closed: false,
                    });
                    self.items.last_mut().expect("just pushed")
                }
            };
            item.status = status;
            item.reason = run.describe();
            item.blockers.clear();
            item.run = Some(run.id.clone());
            item.controls.clear();
        }
        self.items.sort_by_key(|i| i.number);
        self
    }

    /// The Queue with each candidate's position and verdict from the last
    /// admission walk; a waiting item's reason is its verdict.
    fn with_walk(mut self, walk: &HashMap<Key, (u32, Verdict)>) -> Queue {
        for item in self.items.iter_mut().filter(|i| i.run.is_none()) {
            let key = (self.consumer.clone(), item.number);
            if let Some((position, verdict)) = walk.get(&key) {
                item.position = Some(*position);
                item.verdict = Some(verdict.code);
                if verdict.code != Code::Launch {
                    item.reason = verdict.sentence.clone();
                }
                if verdict.code == Code::TouchGated {
                    item.status = ItemStatus::TouchGated;
                }
            }
        }
        self
    }
}

/// How polling is going, for `status.poll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PollState {
    /// Nothing to poll yet: no cloned Consumer.
    Idle,
    Ok,
    /// The last poll could not reach GitHub, or GitHub failed it.
    Failing,
    /// The gale credential failed: nothing is polled until it works.
    Stopped,
}

/// `status.poll`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Health {
    pub state: PollState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When the last poll finished.
    pub polled_at: Option<String>,
}

struct Memory {
    queues: HashMap<String, Queue>,
    health: Health,
    /// Body-declared blockers known to be closed.
    closed: HashSet<IssueRef>,
    /// Consumer issues showing only as an ended Run that are closed on the
    /// forge.
    ended_closed: HashSet<Key>,
    /// When Unreachable Consumers are next checked; `None` for now.
    next_recheck: Option<Instant>,
    /// Queues published so far, numbering each one's poll.
    polls: u64,
    /// Each candidate's position and verdict in the last admission walk.
    walk: HashMap<Key, (u32, Verdict)>,
    /// The touch-sets of polled items and live Runs' issues (R-RUN-2).
    touches: HashMap<Key, Vec<String>>,
}

struct Inner {
    github: GitHub,
    credential: Credential,
    consumers: Consumers,
    events: Events,
    /// Live Runs show on their issues' rows.
    runs: Runs,
    /// Reads spindrift's traces of failed and in-progress issues.
    host: Arc<dyn Host>,
    /// One poll at a time.
    running: tokio::sync::Mutex<()>,
    memory: Mutex<Memory>,
    changed: watch::Sender<u64>,
    /// Ticks after every poll, for the admission pass (R-ADM-6).
    polled: watch::Sender<u64>,
}

/// The poller. Cheap to clone.
#[derive(Clone)]
pub struct Poller {
    inner: Arc<Inner>,
}

/// What a group's query came to.
enum Outcome<T> {
    Answer(T),
    /// The credential failed: polling stops.
    Stopped(String),
    /// This group failed this time.
    Failed(String),
}

impl Poller {
    pub fn new(
        github: GitHub,
        credential: Credential,
        consumers: Consumers,
        events: Events,
        runs: Runs,
        host: Arc<dyn Host>,
    ) -> Poller {
        Poller {
            inner: Arc::new(Inner {
                github,
                credential,
                consumers,
                events,
                runs,
                host,
                running: tokio::sync::Mutex::new(()),
                memory: Mutex::new(Memory {
                    queues: HashMap::new(),
                    health: Health {
                        state: PollState::Idle,
                        reason: None,
                        polled_at: None,
                    },
                    closed: HashSet::new(),
                    ended_closed: HashSet::new(),
                    next_recheck: None,
                    polls: 0,
                    walk: HashMap::new(),
                    touches: HashMap::new(),
                }),
                changed: watch::channel(0).0,
                polled: watch::channel(0).0,
            }),
        }
    }

    /// Polls now and then every `every`, for as long as gale runs.
    pub fn start(&self, every: Duration) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                // Fetches run on; the next poll does not wait for them.
                drop(this.poll_once().await);
                tokio::time::sleep(every).await;
            }
        });
    }

    /// Polls once and waits for the fetches it started.
    pub async fn poll_now(&self) {
        for fetch in self.poll_once().await {
            let _ = fetch.await;
        }
    }

    /// Checks Unreachable Consumers on the next poll rather than waiting
    /// for [`RECHECK_EVERY`].
    pub fn recheck_unreachable(&self) {
        self.inner.memory.lock().unwrap().next_recheck = None;
    }

    /// The Consumer's Queue as last polled, with its live Runs and the
    /// last admission walk shown.
    pub fn queue(&self, consumer: &str) -> Queue {
        let (polled, walk, ended_closed) = {
            let m = self.inner.memory.lock().unwrap();
            let polled = m
                .queues
                .get(consumer)
                .cloned()
                .unwrap_or_else(|| Queue::empty(consumer));
            (polled, m.walk.clone(), m.ended_closed.clone())
        };
        polled
            .with_runs(
                &self.inner.runs.live_for(consumer),
                &self.inner.runs.ended_for(consumer),
                &ended_closed,
            )
            .with_walk(&walk)
    }

    /// The touch-set of the Consumer's issue as last polled: its declared
    /// `## Touches` and open-PR changed files (R-RUN-2). Empty when gale
    /// knows none.
    pub fn touches(&self, consumer: &str, issue: u64) -> Vec<String> {
        self.inner
            .memory
            .lock()
            .unwrap()
            .touches
            .get(&(consumer.to_owned(), issue))
            .cloned()
            .unwrap_or_default()
    }

    /// Keeps the admission walk's positions and verdicts for the Queues
    /// (R-ADM-4); the caller republishes them.
    pub fn set_walk(&self, walk: &Walk) {
        self.inner.memory.lock().unwrap().walk = walk
            .candidates
            .iter()
            .map(|p| (p.candidate.key(), (p.position, p.verdict.clone())))
            .collect();
    }

    /// Publishes the Consumer's Queue again, as its live Runs changed.
    pub async fn republish(&self, consumer: &str) {
        let queue = self.queue(consumer);
        if let Err(ConsumersError::NotFound) = self.inner.consumers.get(consumer).await {
            return;
        }
        self.inner.events.publish(Kind::Queue, consumer, &queue);
    }

    /// Ticks after every poll.
    pub fn polls(&self) -> watch::Receiver<u64> {
        self.inner.polled.subscribe()
    }

    /// How polling is going.
    pub fn health(&self) -> Health {
        self.inner.memory.lock().unwrap().health.clone()
    }

    /// Ticks whenever [`Poller::health`] changes, so `status` can follow.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }

    fn set_health(&self, state: PollState, reason: Option<String>, polled_at: Option<String>) {
        let changed = {
            let mut m = self.inner.memory.lock().unwrap();
            let polled_at = polled_at.or_else(|| m.health.polled_at.clone());
            let health = Health {
                state,
                reason,
                polled_at,
            };
            let changed = m.health != health;
            m.health = health;
            changed
        };
        if changed {
            self.inner.changed.send_modify(|n| *n += 1);
        }
    }

    async fn poll_once(&self) -> Vec<JoinHandle<()>> {
        let fetches = self.poll_inner().await;
        self.inner.polled.send_modify(|n| *n += 1);
        fetches
    }

    async fn poll_inner(&self) -> Vec<JoinHandle<()>> {
        let _running = self.inner.running.lock().await;
        let mut fetches = Vec::new();
        let consumers = match self.inner.consumers.list().await {
            Ok(all) => all,
            Err(err) => {
                tracing::error!(%err, "could not list Consumers to poll");
                return fetches;
            }
        };
        {
            let names: HashSet<&str> = consumers.iter().map(|c| c.name.as_str()).collect();
            let mut m = self.inner.memory.lock().unwrap();
            m.queues.retain(|name, _| names.contains(name.as_str()));
            m.ended_closed
                .retain(|(name, _)| names.contains(name.as_str()));
        }
        let cloned: Vec<Snapshot> = consumers
            .into_iter()
            .filter(|c| c.clone.state == CloneState::Cloned)
            .collect();
        if cloned.is_empty() {
            self.set_health(PollState::Idle, None, None);
            return fetches;
        }

        // Group by the token that serves each Consumer (R-POL-1): one per
        // App installation, or the one Token.
        let mut groups: Vec<(Secret, Vec<Snapshot>)> = Vec::new();
        for c in cloned {
            let owner = Repo::owner_of(&c.repo).to_owned();
            let token = match self.inner.credential.serve(&owner).await {
                Ok(Serving::Token(token)) => token,
                Ok(Serving::NoInstallation) => {
                    match self.inner.consumers.set_no_installation(&c.name).await {
                        Ok(true) => self.relist(),
                        Ok(false) => {}
                        Err(err) => {
                            tracing::error!(%err, consumer = %c.name, "could not publish a Consumer")
                        }
                    }
                    self.publish(Queue {
                        consumer: c.name.clone(),
                        polled_at: Some(github::rfc3339(unix_now())),
                        items: Vec::new(),
                        poll: 0,
                        asked_ms: unix_ms(),
                    })
                    .await;
                    continue;
                }
                Ok(Serving::Failed(failure)) => {
                    self.stop(failure.reason());
                    return fetches;
                }
                Err(err) => {
                    tracing::error!(%err, "could not read the gale credential");
                    return fetches;
                }
            };
            match groups.iter_mut().find(|(t, _)| *t == token) {
                Some((_, members)) => members.push(c),
                None => groups.push((token, vec![c])),
            }
        }

        let recheck = {
            let mut m = self.inner.memory.lock().unwrap();
            let due = m.next_recheck.is_none_or(|at| Instant::now() >= at);
            if due {
                m.next_recheck = Some(Instant::now() + RECHECK_EVERY);
            }
            due
        };
        let mut failure = None;
        for (token, members) in groups {
            match self.poll_group(token, members, recheck, &mut fetches).await {
                Outcome::Answer(()) => {}
                Outcome::Stopped(why) => {
                    self.stop(&why);
                    return fetches;
                }
                Outcome::Failed(why) => failure = Some(why),
            }
        }
        let now = Some(github::rfc3339(unix_now()));
        match failure {
            None => self.set_health(PollState::Ok, None, now),
            Some(why) => {
                tracing::warn!(reason = %why, "a poll failed");
                self.set_health(
                    PollState::Failing,
                    Some(format!("The last poll failed: {why}.")),
                    None,
                );
            }
        }
        fetches
    }

    fn stop(&self, why: &str) {
        tracing::warn!(reason = %why, "polling stopped: the gale credential failed");
        self.set_health(
            PollState::Stopped,
            Some(format!(
                "Polling stopped for all of gale: the gale credential failed ({why}). Fix it in \
                 Settings → GitHub."
            )),
            None,
        );
    }

    /// Runs `query` with `token`; on a 401, once more with the token the
    /// credential resolves to next.
    async fn ask<T, F, Fut>(&self, token: &mut Secret, query: F) -> Outcome<T>
    where
        F: Fn(Secret) -> Fut,
        Fut: Future<Output = Result<T, QueryError>>,
    {
        for _ in 0..2 {
            match query(token.clone()).await {
                Ok(answer) => return Outcome::Answer(answer),
                Err(QueryError::Failed(why)) => return Outcome::Failed(why),
                Err(QueryError::Rejected) => match self.inner.credential.rejected(token).await {
                    Ok(Ok(next)) => *token = next,
                    Ok(Err(failure)) => return Outcome::Stopped(failure.reason().to_owned()),
                    Err(err) => {
                        tracing::error!(%err, "could not read the gale credential");
                        return Outcome::Failed("gale could not read its credential".into());
                    }
                },
            }
        }
        Outcome::Stopped("GitHub rejected the token (401)".into())
    }

    async fn poll_group(
        &self,
        mut token: Secret,
        members: Vec<Snapshot>,
        recheck: bool,
        fetches: &mut Vec<JoinHandle<()>>,
    ) -> Outcome<()> {
        let consumers = &self.inner.consumers;
        let (mut polled, unreachable): (Vec<Snapshot>, Vec<Snapshot>) = members
            .into_iter()
            .partition(|c| !consumers.is_unreachable(&c.name));
        if recheck && !unreachable.is_empty() {
            let repos: Vec<String> = unreachable.iter().map(|c| c.repo.clone()).collect();
            let github = &self.inner.github;
            let seen = match self
                .ask(&mut token, |t| {
                    let repos = &repos;
                    async move { github.reachable(&t, repos).await }
                })
                .await
            {
                Outcome::Answer(seen) => seen,
                Outcome::Stopped(why) => return Outcome::Stopped(why),
                Outcome::Failed(why) => return Outcome::Failed(why),
            };
            for (c, seen) in unreachable.into_iter().zip(seen) {
                if seen == Some(true) {
                    self.reachable(&c.name, true).await;
                    polled.push(c);
                }
            }
        }
        if polled.is_empty() {
            return Outcome::Answer(());
        }
        // Issues worked by a Run live when the poll began are never
        // Stranded: the poll may show a label the Run has since swapped.
        let was_live: HashSet<(String, u64)> = polled
            .iter()
            .flat_map(|c| self.inner.runs.live_for(&c.name))
            .map(|r| (r.consumer, r.issue))
            .collect();
        let targets: Vec<PollTarget> = polled
            .iter()
            .map(|c| PollTarget {
                repo: c.repo.clone(),
                lists: c.prepared.as_ref().map(|p| Lists {
                    dispatch: vec![p.labels.dispatch.clone()],
                    research: vec![p.labels.research.clone()],
                    recover: vec![p.labels.recover_trigger.clone()],
                    failed: vec![p.labels.failed.clone()],
                    in_progress: vec![p.labels.in_progress.clone()],
                }),
            })
            .collect();
        let asked_ms = unix_ms();
        let github = &self.inner.github;
        let answers = match self
            .ask(&mut token, |t| {
                let targets = &targets;
                async move { github.poll(&t, targets).await }
            })
            .await
        {
            Outcome::Answer(a) => a,
            Outcome::Stopped(why) => return Outcome::Stopped(why),
            Outcome::Failed(why) => return Outcome::Failed(why),
        };
        let polled_at = github::rfc3339(unix_now());

        let mut seen: Vec<(Snapshot, PolledRepo)> = Vec::new();
        for (c, answer) in polled.into_iter().zip(answers) {
            match answer {
                Polled::Unreachable => {
                    self.reachable(&c.name, false).await;
                    self.publish(Queue {
                        consumer: c.name.clone(),
                        polled_at: Some(polled_at.clone()),
                        items: Vec::new(),
                        poll: 0,
                        asked_ms,
                    })
                    .await;
                }
                Polled::Failed(why) => {
                    tracing::warn!(consumer = %c.name, reason = %why, "polling a Consumer failed");
                }
                Polled::Repo(repo) => {
                    self.reachable(&c.name, true).await;
                    if let Some((_, oid)) = &repo.default_branch
                        && c.clone.tip.as_deref() != Some(oid.as_str())
                    {
                        fetches.push(self.spawn_fetch(c.name.clone()));
                    }
                    seen.push((c, repo));
                }
            }
        }

        // Failed issues gale recovers and Stranded ones (R-REC-1, R-REC-4).
        let mut found = Vec::with_capacity(seen.len());
        for (c, repo) in &seen {
            found.push(self.found(&c.name, repo, &was_live).await);
        }
        // What blockers need resolving (R-POL-3).
        let plans: Vec<Vec<Planned>> = seen
            .iter()
            .zip(&found)
            .map(|((c, repo), found)| {
                plan(&c.repo, repo, c.prepared.as_ref().map(|p| &p.labels), found)
            })
            .collect();
        let (states, natives) = {
            let m = self.inner.memory.lock().unwrap();
            let mut states: Vec<IssueRef> = Vec::new();
            let mut natives: Vec<IssueRef> = Vec::new();
            for p in plans.iter().flatten() {
                match &p.blockers {
                    Blockers::Native { .. } => natives.push(p.issue.clone()),
                    Blockers::Body(refs) => {
                        for r in refs {
                            if !m.closed.contains(r) && !states.contains(r) {
                                states.push(r.clone());
                            }
                        }
                    }
                    Blockers::None => {}
                }
            }
            (states, natives)
        };
        let resolved = if states.is_empty() && natives.is_empty() {
            Some(Resolved::default())
        } else {
            match self
                .ask(&mut token, |t| {
                    let (states, natives) = (&states, &natives);
                    async move { github.resolve(&t, states, natives).await }
                })
                .await
            {
                Outcome::Answer(r) => Some(r),
                Outcome::Stopped(why) => return Outcome::Stopped(why),
                Outcome::Failed(why) => {
                    tracing::warn!(reason = %why, "resolving blockers failed");
                    None
                }
            }
        };
        let open: HashMap<IssueRef, Option<bool>> = match &resolved {
            Some(r) => states
                .iter()
                .cloned()
                .zip(r.states.iter().copied())
                .collect(),
            None => HashMap::new(),
        };
        let named: HashMap<IssueRef, Vec<NativeBlocker>> = match resolved {
            Some(r) => natives
                .iter()
                .cloned()
                .zip(r.blockers)
                .filter_map(|(k, v)| Some((k, v?)))
                .collect(),
            None => HashMap::new(),
        };
        {
            let mut m = self.inner.memory.lock().unwrap();
            for (r, state) in &open {
                if *state == Some(false) {
                    m.closed.insert(r.clone());
                }
            }
        }
        // Touch-sets (R-RUN-2).
        let mut asks: Vec<TouchAsk> = Vec::new();
        let mut live_issues: HashMap<String, Vec<u64>> = HashMap::new();
        for ((c, _), plan) in seen.iter().zip(&plans) {
            let Some(prepared) = &c.prepared else {
                continue;
            };
            let live: Vec<u64> = self
                .inner
                .runs
                .live_for(&c.name)
                .iter()
                .filter(|r| walk::gated(r.kind))
                .map(|r| r.issue)
                .collect();
            let mut numbers: Vec<u64> = plan
                .iter()
                .filter(|p| walk::gated(p.kind))
                .map(|p| p.polled.number)
                .collect();
            numbers.extend(
                live.iter()
                    .filter(|n| !numbers.contains(n))
                    .copied()
                    .collect::<Vec<_>>(),
            );
            asks.extend(numbers.into_iter().map(|number| TouchAsk {
                repo: c.repo.clone(),
                number,
                branch: prepared.labels.branch(number),
            }));
            live_issues.insert(c.name.clone(), live);
        }
        let fetched: HashMap<IssueRef, Touched> = if asks.is_empty() {
            HashMap::new()
        } else {
            match self
                .ask(&mut token, |t| {
                    let asks = &asks;
                    async move { github.touches(&t, asks).await }
                })
                .await
            {
                Outcome::Answer(answers) => asks
                    .iter()
                    .zip(answers)
                    .filter_map(|(a, t)| Some(((a.repo.clone(), a.number), t?)))
                    .collect(),
                Outcome::Stopped(why) => return Outcome::Stopped(why),
                Outcome::Failed(why) => {
                    tracing::warn!(reason = %why, "reading touch-sets failed");
                    HashMap::new()
                }
            }
        };
        for ((c, repo), plan) in seen.iter().zip(plans) {
            let closed = self.inner.memory.lock().unwrap().closed.clone();
            let items: Vec<Item> = plan
                .into_iter()
                .map(|p| {
                    let mut item = p.item(&c.repo, &closed, &open, &named);
                    if let Some(t) = fetched.get(&(c.repo.clone(), item.number)) {
                        add_all(&mut item.touches, &t.pr_files);
                    }
                    item
                })
                .collect();
            {
                let mut m = self.inner.memory.lock().unwrap();
                let live = live_issues.remove(&c.name).unwrap_or_default();
                m.touches.retain(|(name, n), _| {
                    name != &c.name || live.contains(n) || items.iter().any(|i| i.number == *n)
                });
                for item in &items {
                    m.touches
                        .insert((c.name.clone(), item.number), item.touches.clone());
                }
                for n in live {
                    if items.iter().any(|i| i.number == n) {
                        continue;
                    }
                    // Not polled: its own body, else what gale last knew.
                    if let Some(t) = fetched.get(&(c.repo.clone(), n)) {
                        let mut set = t.body.as_deref().map(touches::parse).unwrap_or_default();
                        add_all(&mut set, &t.pr_files);
                        m.touches.insert((c.name.clone(), n), set);
                    }
                }
            }
            // Ended Runs' issues the poll did not read: only the forge says
            // whether they are closed.
            // Every list, not `items`: an open issue may have no row.
            let read: HashSet<u64> = [
                &repo.recover,
                &repo.research,
                &repo.dispatch,
                &repo.failed,
                &repo.in_progress,
            ]
            .into_iter()
            .flatten()
            .map(|i| i.number)
            .collect();
            let unlisted: Vec<IssueRef> = self
                .inner
                .runs
                .ended_for(&c.name)
                .iter()
                .filter(|r| !read.contains(&r.issue))
                .map(|r| (c.repo.clone(), r.issue))
                .collect();
            // Cleared before asking: a listed issue is open even when the
            // query below fails, and a leftover flag would hide its next Run.
            self.inner
                .memory
                .lock()
                .unwrap()
                .ended_closed
                .retain(|(name, n)| name != &c.name || unlisted.iter().any(|(_, u)| u == n));
            if !unlisted.is_empty() {
                match self
                    .ask(&mut token, |t| {
                        let unlisted = &unlisted;
                        async move { github.resolve(&t, unlisted, &[]).await }
                    })
                    .await
                {
                    Outcome::Answer(r) => {
                        let mut m = self.inner.memory.lock().unwrap();
                        m.ended_closed.retain(|(name, _)| name != &c.name);
                        for ((_, n), state) in unlisted.iter().zip(r.states) {
                            if state == Some(false) {
                                m.ended_closed.insert((c.name.clone(), *n));
                            }
                        }
                    }
                    Outcome::Stopped(why) => return Outcome::Stopped(why),
                    Outcome::Failed(why) => {
                        tracing::warn!(reason = %why, "resolving ended Runs' issues failed");
                    }
                }
            }
            self.publish(Queue {
                consumer: c.name.clone(),
                polled_at: Some(polled_at.clone()),
                items,
                poll: 0,
                asked_ms,
            })
            .await;
        }
        Outcome::Answer(())
    }

    /// What gale makes of the issues spindrift left failed or in progress
    /// and that no other list holds: failed ones with an unexpected reason
    /// and no give-up are recovered (R-REC-1); in-progress ones that no
    /// gale Run works or lost, and whose claim lock nothing holds, are
    /// Stranded (R-REC-4).
    async fn found(
        &self,
        consumer: &str,
        repo: &PolledRepo,
        was_live: &HashSet<(String, u64)>,
    ) -> HashMap<u64, Found> {
        let listed: HashSet<u64> = [&repo.recover, &repo.research, &repo.dispatch]
            .into_iter()
            .flatten()
            .map(|i| i.number)
            .collect();
        let live: HashSet<u64> = self
            .inner
            .runs
            .live_for(consumer)
            .into_iter()
            .map(|r| r.issue)
            .chain(
                was_live
                    .iter()
                    .filter(|(c, _)| c == consumer)
                    .map(|(_, n)| *n),
            )
            .collect();
        let open = |issues: &[PolledIssue]| -> Vec<u64> {
            issues
                .iter()
                .map(|i| i.number)
                .filter(|n| !listed.contains(n) && !live.contains(n))
                .collect()
        };
        let failed = open(&repo.failed);
        let mut working = Vec::new();
        for n in open(&repo.in_progress) {
            if failed.contains(&n) {
                continue;
            }
            // A Run gale started that ended Lost shows as Lost instead.
            let latest = self
                .inner
                .runs
                .list(Filter {
                    consumer: Some(consumer.to_owned()),
                    issue: Some(n),
                    limit: 1,
                    ..Filter::default()
                })
                .await;
            match latest {
                Ok(runs) if runs.first().is_some_and(|r| r.state == RunState::Lost) => {}
                Ok(_) => working.push(n),
                Err(err) => {
                    tracing::error!(%err, %consumer, issue = n, "could not read an issue's Runs")
                }
            }
        }
        let asked: Vec<u64> = failed.iter().chain(&working).copied().collect();
        if asked.is_empty() {
            return HashMap::new();
        }
        let traces = self.inner.host.traces(consumer, asked.clone()).await;
        let mut out = HashMap::new();
        for (n, t) in asked.into_iter().zip(traces) {
            if failed.contains(&n) {
                let Some(why) = recover_reason(&t) else {
                    continue;
                };
                match self.inner.runs.auto_recovers(consumer, n).await {
                    Ok(tries) if tries >= runs::AUTO_RECOVERS => {
                        out.insert(n, Found::Stopped(why));
                    }
                    Ok(_) => {
                        out.insert(n, Found::Recover(why));
                    }
                    Err(err) => {
                        tracing::error!(%err, %consumer, issue = n, "could not count an issue's recovers")
                    }
                }
            } else if !t.claimed {
                out.insert(n, Found::Stranded);
            }
        }
        out
    }

    async fn reachable(&self, name: &str, reachable: bool) {
        match self.inner.consumers.set_reachable(name, reachable).await {
            // Installations are re-listed when a Consumer turns Unreachable
            // (R-SEC-5).
            Ok(true) => self.relist(),
            Ok(false) => {}
            Err(err) => tracing::error!(%err, consumer = %name, "could not publish a Consumer"),
        }
    }

    /// Re-lists the App's installations in the background, and checks
    /// Unreachable Consumers again on the next poll.
    fn relist(&self) {
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(err) = this.inner.credential.relist().await {
                tracing::error!(%err, "could not re-list the App's installations");
            }
            this.recheck_unreachable();
        });
    }

    async fn publish(&self, mut queue: Queue) {
        // A Consumer removed meanwhile keeps its tombstone.
        if let Err(ConsumersError::NotFound) = self.inner.consumers.get(&queue.consumer).await {
            return;
        }
        {
            let mut m = self.inner.memory.lock().unwrap();
            m.polls += 1;
            queue.poll = m.polls;
            m.queues.insert(queue.consumer.clone(), queue.clone());
        }
        let live = self.inner.runs.live_for(&queue.consumer);
        let walk = self.inner.memory.lock().unwrap().walk.clone();
        let ended = self.inner.runs.ended_for(&queue.consumer);
        let ended_closed = self.inner.memory.lock().unwrap().ended_closed.clone();
        let shown = queue
            .with_runs(&live, &ended, &ended_closed)
            .with_walk(&walk);
        self.inner
            .events
            .publish(Kind::Queue, &shown.consumer, &shown);
    }

    fn spawn_fetch(&self, name: String) -> JoinHandle<()> {
        let consumers = self.inner.consumers.clone();
        tokio::spawn(async move {
            match consumers.fetch(&name).await {
                Ok(Some(tip)) => tracing::info!(consumer = %name, %tip, "fetched a new tip"),
                Ok(None) | Err(ConsumersError::NotFound) => {}
                Err(err) => tracing::warn!(%err, consumer = %name, "could not fetch"),
            }
        })
    }
}

/// The row status of an issue whose latest Run ended (R-WEB-3).
fn ended_status(run: &Run) -> Option<ItemStatus> {
    Some(match run.status {
        Status::Complete => ItemStatus::Complete,
        Status::Failed => ItemStatus::Failed,
        Status::Recoverable => ItemStatus::Recoverable,
        Status::Ambiguous => ItemStatus::Ambiguous,
        Status::Declined => ItemStatus::Declined,
        Status::StartupFailed => ItemStatus::StartupFailed,
        Status::Cancelled => ItemStatus::Cancelled,
        Status::Lost => ItemStatus::Lost,
        Status::Starting
        | Status::Running
        | Status::Gating
        | Status::Stopping
        | Status::Cancelling => return None,
    })
}

/// A failed or in-progress issue gale acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// Recovered on its own: the reason, as a sentence.
    Recover(String),
    /// Would be recovered, but gale stopped after
    /// [`runs::AUTO_RECOVERS`] attempts: the reason, as a sentence.
    Stopped(String),
    Stranded,
}

/// Why gale recovers a failed issue on its own, or `None` when its failure
/// is explicit, unknown, or spindrift gave up on it (R-REC-1).
fn recover_reason(t: &Traces) -> Option<String> {
    let failure = t.failure.as_ref()?;
    if t.gave_up || !spindrift::recoverable_failure(&failure.reason, &failure.note, t.bundle) {
        return None;
    }
    let what = if failure.reason.is_empty() {
        failure.note.as_str()
    } else {
        failure.reason.as_str()
    };
    let bundle = if t.bundle {
        " Its outbox bundle waits to be relayed."
    } else {
        ""
    };
    Some(format!(
        "spindrift failed it with {what}, which recover may still land.{bundle}"
    ))
}

/// How an issue's blockers are found.
enum Blockers {
    /// Recover items are not gated.
    None,
    /// Native links: `open` of them are open, named by a `Refs` query.
    Native { open: u64 },
    /// No native links: what the body declares.
    Body(Vec<IssueRef>),
}

/// An issue of a poll, before its blockers are known.
struct Planned {
    issue: IssueRef,
    kind: QueueKind,
    polled: PolledIssue,
    blockers: Blockers,
    /// A failed or in-progress issue gale acts on.
    found: Option<Found>,
}

/// One item per open issue, in the first list it is in: recover, then
/// research, then dispatch. A dispatch issue off the Consumer's issue route
/// is left out: launched with `--yes`, spindrift would dispatch it anyway.
/// Then the failed and in-progress issues in `found`: recovered ones as
/// recover items, Stranded ones as dispatch items.
fn plan(
    repo: &str,
    polled: &PolledRepo,
    labels: Option<&Labels>,
    found: &HashMap<u64, Found>,
) -> Vec<Planned> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (kind, issues) in [
        (QueueKind::Recover, &polled.recover),
        (QueueKind::Research, &polled.research),
        (QueueKind::Dispatch, &polled.dispatch),
    ] {
        for issue in issues {
            if kind == QueueKind::Dispatch && labels.is_some_and(|l| !l.on_route(&issue.labels)) {
                continue;
            }
            if !seen.insert(issue.number) {
                continue;
            }
            let blockers = match kind {
                QueueKind::Recover => Blockers::None,
                _ if issue.total_blocked_by > 0 => {
                    if issue.blocked_by > 0 {
                        Blockers::Native {
                            open: issue.blocked_by,
                        }
                    } else {
                        Blockers::None
                    }
                }
                _ => Blockers::Body(
                    blockers::parse_refs(&issue.body)
                        .into_iter()
                        .map(|r| match r {
                            Ref::Local(n) => (repo.to_owned(), n),
                            Ref::Foreign { repo, number } => (repo, number),
                        })
                        .collect(),
                ),
            };
            out.push(Planned {
                issue: (repo.to_owned(), issue.number),
                kind,
                polled: issue.clone(),
                blockers,
                found: None,
            });
        }
    }
    for issue in polled.failed.iter().chain(&polled.in_progress) {
        let Some(f) = found.get(&issue.number) else {
            continue;
        };
        if !seen.insert(issue.number) {
            continue;
        }
        out.push(Planned {
            issue: (repo.to_owned(), issue.number),
            kind: match f {
                Found::Recover(_) | Found::Stopped(_) => QueueKind::Recover,
                Found::Stranded => QueueKind::Dispatch,
            },
            polled: issue.clone(),
            blockers: Blockers::None,
            found: Some(f.clone()),
        });
    }
    out.sort_by_key(|p| p.polled.number);
    out
}

/// Appends each of `more` not already in `set`.
fn add_all(set: &mut Vec<String>, more: &[String]) {
    for m in more {
        if !set.contains(m) {
            set.push(m.clone());
        }
    }
}

/// `#12` in `repo` itself, else `owner/name#12`.
fn name_ref(repo: &str, (r, n): &IssueRef) -> String {
    if r == repo {
        format!("#{n}")
    } else {
        format!("{r}#{n}")
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

impl Planned {
    fn item(
        self,
        repo: &str,
        closed: &HashSet<IssueRef>,
        open: &HashMap<IssueRef, Option<bool>>,
        named: &HashMap<IssueRef, Vec<NativeBlocker>>,
    ) -> Item {
        let (blockers, reason) = match &self.blockers {
            Blockers::None => (Vec::new(), None),
            Blockers::Native { open: count } => {
                let names: Vec<String> = named
                    .get(&self.issue)
                    .map(|bs| {
                        bs.iter()
                            .filter(|b| b.open)
                            .map(|b| name_ref(repo, &(b.repo.clone(), b.number)))
                            .collect()
                    })
                    .unwrap_or_default();
                let reason = if names.is_empty() {
                    format!(
                        "Blocked by {count} open issue{}.",
                        if *count == 1 { "" } else { "s" }
                    )
                } else {
                    let more = count.saturating_sub(names.len() as u64);
                    let mut list = names.clone();
                    if more > 0 {
                        list.push(format!("{more} more"));
                    }
                    format!("Blocked by {}.", and_list(&list))
                };
                (names, Some(reason))
            }
            Blockers::Body(refs) => {
                let mut unseen = Vec::new();
                let names: Vec<String> = refs
                    .iter()
                    .filter(|r| !closed.contains(*r))
                    .filter(|r| match open.get(*r) {
                        Some(Some(false)) => false,
                        Some(Some(true)) => true,
                        // Unseen or unresolved: treated as open, as
                        // spindrift would not start it either.
                        _ => {
                            unseen.push(name_ref(repo, r));
                            true
                        }
                    })
                    .map(|r| name_ref(repo, r))
                    .collect();
                if names.is_empty() {
                    (names, None)
                } else {
                    let mut reason = format!("Blocked by {}.", and_list(&names));
                    if !unseen.is_empty() {
                        reason.push_str(&format!(
                            " gale could not see whether {} {} closed.",
                            and_list(&unseen),
                            if unseen.len() == 1 { "is" } else { "are" }
                        ));
                    }
                    (names, Some(reason))
                }
            }
        };
        let (status, reason) = match (self.kind, reason, &self.found) {
            (_, _, Some(Found::Stranded)) => (
                ItemStatus::Stranded,
                "Stranded: spindrift shows it in progress, but nothing holds its claim and gale \
                 did not start it. gale keeps it locked until you free it."
                    .to_owned(),
            ),
            (QueueKind::Recover, _, Some(Found::Recover(why))) => {
                (ItemStatus::Recover, why.clone())
            }
            (_, _, Some(Found::Stopped(why))) => (
                ItemStatus::Failed,
                format!(
                    "Automatic recover stopped after {} attempts: {why} Use Recover to try again.",
                    runs::AUTO_RECOVERS
                ),
            ),
            (QueueKind::Recover, _, _) => (
                ItemStatus::Recover,
                "The recover trigger label asks gale to adopt its open PR.".to_owned(),
            ),
            (_, Some(reason), _) => (ItemStatus::Blocked, reason),
            (QueueKind::Research, None, _) => (ItemStatus::Eligible, "Queued for research.".into()),
            (QueueKind::Dispatch, None, _) => (ItemStatus::Eligible, "Queued for dispatch.".into()),
        };
        Item {
            number: self.polled.number,
            title: self.polled.title,
            kind: self.kind,
            status,
            reason,
            blockers,
            tier: Tier::of(&self.polled.labels),
            updated_at: self.polled.updated_at,
            run: None,
            position: None,
            verdict: matches!(self.found, Some(Found::Stopped(_))).then_some(Code::RecoverStopped),
            touches: touches::parse(&self.polled.body),
            failed_recover: matches!(self.found, Some(Found::Recover(_))),
            controls: Vec::new(),
            closed: false,
        }
    }
}

/// Now, in Unix milliseconds.
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// An RFC 3339 UTC time with optional fraction, in Unix milliseconds.
fn rfc3339_ms(text: &str) -> Option<i64> {
    let secs = github::parse_rfc3339(text)?;
    let frac = text
        .trim()
        .trim_end_matches('Z')
        .split_once('.')
        .map_or("", |(_, f)| f);
    let ms: String = frac.chars().chain("000".chars()).take(3).collect();
    Some(secs * 1000 + ms.parse::<i64>().ok()?)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
