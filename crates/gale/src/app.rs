//! Booting gale: the data dir, token, store and HTTP app, wired together.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::Router;
use tokio::sync::{broadcast, watch};

use crate::actor::Actor;
use crate::admission::Admission;
use crate::auth::{Guard, LOGIN_PATH, Token};
use crate::capacity::{self, LocalProbe, MemoryProbe, Meter};
use crate::config::Config;
use crate::consumers::{self, Consumers, ConsumersError};
use crate::credential::{self, Credential, FIRST_START_COMMAND};
use crate::data_dir::DataDir;
use crate::events::{Events, Kind};
use crate::forge::github::GitHubForge;
use crate::forge::{Forge, ForgeError, Forges};
use crate::forge_files_move;
use crate::github::{self, GitHub};
use crate::host::Host;
use crate::host::local::LocalHost;
use crate::linux_builder::{self, LinuxBuilder};
use crate::notices::{self, Notices};
use crate::poll::{self, Poller, Pollers};
use crate::prepare::{self, Prepares};
use crate::retention::{self, Retention};
use crate::run_log::Logs;
use crate::runs::{self, Runs};
use crate::secrets::{Name, NewSecret, Scope, Secrets, SecretsError};
use crate::status::{ForgeStatus, Status};
use crate::store::{Store, StoreError};
use crate::{api, web};

/// Shared state for handlers. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    /// The state stream's hub (R-API-1).
    pub events: Events,
    /// The `local` Host's measured memory (R-ADM-2).
    pub meter: Meter,
    /// Gale-wide and per-Consumer Secrets (R-SEC-1).
    pub secrets: Secrets,
    /// The gale credential (R-SEC-5).
    pub credential: Credential,
    /// The Consumers and their Clones (R-CON-1).
    pub consumers: Consumers,
    /// The `local` Host's Prepares (R-PRE-1).
    pub prepares: Prepares,
    /// Polls each Forge and keeps each Consumer's Queue (R-POL-1, R-RUN-1).
    pub poller: Pollers,
    /// Whether the `local` Host can build Linux derivations (R-PRE-7).
    pub linux_builder: LinuxBuilder,
    /// The Runs on the `local` Host (R-RUN-3, R-SUP-1 to R-SUP-4).
    pub runs: Runs,
    /// Launches what fits (R-ADM-1, R-ADM-6).
    pub admission: Admission,
    /// Runs' log streams and their tailers (R-API-2).
    pub logs: Logs,
    /// Prunes old Run directories (R-PKG-4).
    pub retention: Retention,
    /// What the Operator should know about (R-NOT-1).
    pub notices: Notices,
}

impl AppState {
    /// Recomputes the `status` snapshot and publishes it if it changed.
    pub async fn refresh_status(&self) -> anyhow::Result<()> {
        let status = Status::current(self).await?;
        self.events.publish(Kind::Status, "", &status);
        Ok(())
    }

    /// Recomputes every `forge` snapshot and publishes those that changed.
    pub async fn refresh_forges(&self) -> anyhow::Result<()> {
        for poller in self.poller.each() {
            self.refresh_forge(poller).await?;
        }
        Ok(())
    }

    async fn refresh_forge(&self, poller: &Poller) -> anyhow::Result<()> {
        let forge = ForgeStatus::current(self, poller).await?;
        self.events.publish(Kind::Forge, &forge.name, &forge);
        Ok(())
    }
}

/// What gale talks to outside itself, so tests can stand in for it.
pub struct Options {
    /// Measures the `local` Host's memory.
    pub probe: Arc<dyn MemoryProbe>,
    /// GitHub's API.
    pub github_api: String,
    /// A directory searched before the usual `PATH` when gale runs a
    /// Command (a Secret's or the credential's).
    pub command_path_prefix: Option<PathBuf>,
    /// The forge Consumers are cloned from, `https://github.com`; a repo
    /// `owner/name` is cloned from `<git_url>/owner/name.git`.
    pub git_url: String,
    /// The wait before a failed Prepare's first retry (R-PRE-4); each later
    /// one waits 4 times longer.
    pub prepare_backoff: Duration,
    /// How often gale polls GitHub; `None` polls no Forge until asked
    /// ([`Pollers::poll_now`]).
    pub poll_every: Option<Duration>,
    /// How often gale checks the Host's Linux builder (R-PRE-7).
    pub builder_recheck: Duration,
    /// How often gale looks at each live Run's directory.
    pub observe_every: Duration,
    /// Whether admission passes run on their own (after polls and Run
    /// endings); `false` runs them only when asked ([`Admission::pass`]).
    pub admit: bool,
    /// How often gale prunes old Run directories; `None` prunes only when
    /// asked ([`Retention::prune`]).
    pub prune_every: Option<Duration>,
    /// How the Run controls are timed: the Cancel timeout before Force
    /// kill, and the gap between Cancel's two SIGTERMs.
    pub controls: runs::ControlTiming,
    /// How old a GitHub App installation token gets before gale mints
    /// another, and how long a failed mint waits (R-SEC-5).
    pub remint_after: Duration,
    pub mint_retry: Duration,
    /// Whether gale re-mints due installation tokens on its own; `false`
    /// re-mints only when asked ([`Credential::maintain`]).
    pub remint: bool,
    /// How long after a start a problem held before it is not cleared
    /// ([`notices::GRACE`]).
    pub notice_grace: Duration,
    /// How long a label swap GitHub refused waits before gale tries it
    /// again ([`LABEL_RETRY`]).
    pub label_retry: Duration,
    /// Adapters used for the stored Forges they are named after, in place of
    /// gale's own.
    pub forges: Vec<Arc<dyn Forge>>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            probe: Arc::new(LocalProbe::default()),
            github_api: github::API.to_owned(),
            command_path_prefix: None,
            git_url: consumers::GITHUB.to_owned(),
            prepare_backoff: prepare::BACKOFF,
            poll_every: Some(poll::EVERY),
            builder_recheck: linux_builder::RECHECK_EVERY,
            observe_every: runs::OBSERVE_EVERY,
            admit: true,
            prune_every: Some(retention::PRUNE_EVERY),
            controls: runs::ControlTiming::default(),
            remint_after: credential::REMINT_AFTER,
            mint_retry: credential::MINT_RETRY,
            remint: true,
            notice_grace: notices::GRACE,
            label_retry: LABEL_RETRY,
            forges: Vec::new(),
        }
    }
}

/// A booted gale, ready to serve.
pub struct App {
    data_dir: DataDir,
    port: u16,
    guard: Guard,
    state: AppState,
    first_start: Option<tokio::task::JoinHandle<()>>,
}

/// A stopping gale lets go of its Runs, which outlive it (NF-3): nothing it
/// still has running may end one the next start will adopt.
impl Drop for App {
    fn drop(&mut self) {
        self.state.runs.stop();
    }
}

impl App {
    /// Prepares the data dir, loads or mints the token, opens (migrating if
    /// needed) the database, and measures the Host's Capacity.
    pub async fn boot(config: &Config) -> anyhow::Result<App> {
        App::boot_with_options(config, Options::default()).await
    }

    /// [`App::boot`], measuring Capacity with `probe`. gale measures again
    /// every [`capacity::REMEASURE_EVERY`] while the App lives.
    pub async fn boot_with(config: &Config, probe: Arc<dyn MemoryProbe>) -> anyhow::Result<App> {
        App::boot_with_options(
            config,
            Options {
                probe,
                ..Options::default()
            },
        )
        .await
    }

    /// [`App::boot`] with `options` in place of the real Host and GitHub.
    pub async fn boot_with_options(config: &Config, options: Options) -> anyhow::Result<App> {
        let Options {
            probe,
            github_api,
            command_path_prefix,
            git_url,
            prepare_backoff,
            poll_every,
            builder_recheck,
            observe_every,
            admit,
            prune_every,
            controls,
            remint_after,
            mint_retry,
            remint,
            notice_grace,
            label_retry,
            forges,
        } = options;
        let data_dir = DataDir::prepare(&config.data_dir()?)?;
        let token = Token::load_or_create(&data_dir)?;
        let store = Store::open(&data_dir.db_path()).await?;
        let secrets_dir = data_dir.secrets_dir();
        forge_files_move::run(&secrets_dir).with_context(|| {
            format!(
                "moving the GitHub Forge's files under {}",
                secrets_dir.display()
            )
        })?;
        let events = Events::new();
        let path = command_path(command_path_prefix);
        let secrets = Secrets::new(store.clone(), events.clone(), data_dir.secrets_dir())
            .with_command_path(path.clone());
        let github = GitHub::new(github_api);
        let credential = Credential::new(
            store.clone(),
            data_dir.secrets_dir(),
            github.clone(),
            path.clone(),
        )
        .with_timing(remint_after, mint_retry);
        let host: Arc<dyn Host> = Arc::new(LocalHost::new(
            data_dir.repos_dir(),
            data_dir.runs_dir(),
            data_dir.askpass_path(),
            path,
            probe,
        )?);
        let linux_builder = LinuxBuilder::new(host.clone());
        let mut adapters: Vec<Arc<dyn Forge>> = Vec::new();
        for (name, kind) in stored_forges(&store).await? {
            let adapter = match forges.iter().find(|f| f.name() == name) {
                Some(forge) => forge.clone(),
                None if kind == "github" => Arc::new(
                    GitHubForge::new(github.clone(), credential.clone(), secrets.clone())
                        .with_git_url(git_url.clone())
                        .with_interval(poll_every.unwrap_or(poll::EVERY)),
                ),
                None => {
                    tracing::warn!(forge = %name, %kind, "no adapter for a Forge: not using it");
                    continue;
                }
            };
            adapters.push(adapter);
        }
        let forges = Forges::new(adapters);
        let prepares = Prepares::new(
            store.clone(),
            host.clone(),
            linux_builder.clone(),
            prepare_backoff,
        );
        let consumers = Consumers::new(
            store.clone(),
            events.clone(),
            secrets.clone(),
            host.clone(),
            prepares.clone(),
        )
        .with_forges(forges.clone());
        let retention_host = host.clone();
        let runs = Runs::new(
            store.clone(),
            events.clone(),
            host.clone(),
            secrets.clone(),
            prepares.clone(),
            observe_every,
            controls,
        )
        .with_forges(forges.clone());
        let logs = Logs::new(host.clone(), runs.clone(), observe_every);
        let mut pollers = Vec::new();
        for forge in forges.each() {
            pollers.push(Poller::new(
                forge.clone(),
                consumers.clone(),
                events.clone(),
                runs.clone(),
                host.clone(),
            ));
        }
        let poller = Pollers::new(pollers, consumers.clone());
        let meter = Meter::start(host.clone()).await;
        let admission = Admission::new(
            store.clone(),
            meter.clone(),
            consumers.clone(),
            poller.clone(),
            prepares.clone(),
            runs.clone(),
            linux_builder.clone(),
        );
        let retention = Retention::new(store.clone(), runs.clone(), retention_host);
        let notices = Notices::new(store.clone(), events.clone(), notice_grace).await?;
        let state = AppState {
            notices,
            logs,
            retention,
            runs,
            admission,
            poller,
            store,
            events,
            secrets,
            credential,
            consumers,
            prepares,
            linux_builder,
            meter,
        };
        state.notices.start(&state.runs).await?;
        // Subscribed before anything can change what they report.
        for poller in state.poller.each() {
            let polls = poller.changes();
            let credential = poller.forge().changes();
            let consumers = state.consumers.membership();
            tokio::spawn(follow_forge(
                state.clone(),
                poller.clone(),
                state.secrets.changes(),
                polls,
                credential,
                consumers,
            ));
        }
        let first_start = first_start(&state).await?;
        state.refresh_status().await?;
        state.refresh_forges().await?;
        state.secrets.publish_all().await?;
        tokio::spawn(follow_prepares(state.clone(), state.prepares.changes()));
        tokio::spawn(follow_linux_builder(state.clone()));
        state.linux_builder.start(builder_recheck);
        state.prepares.start().await?;
        state.consumers.start().await?;
        tokio::spawn(follow_runs(state.clone(), state.runs.changes()));
        for poller in state.poller.each() {
            tokio::spawn(follow_label_swaps(
                state.clone(),
                poller.clone(),
                state.runs.label_swaps(),
                label_retry,
            ));
        }
        state.admission.follow_polls();
        tokio::spawn(follow_admission(state.clone()));
        state.runs.start().await?;
        if admit {
            state.admission.start();
        }
        if let Some(every) = prune_every {
            state.retention.start(every);
        }
        tokio::spawn(remeasure(state.clone()));
        if remint {
            state.credential.start();
        }
        if poll_every.is_some() {
            state.poller.each().iter().for_each(Poller::start);
        }
        Ok(App {
            guard: Guard::for_loopback(token, config.port),
            port: config.port,
            data_dir,
            state,
            first_start,
        })
    }

    /// The whole HTTP app: API, web app and login, behind the auth checks.
    pub fn router(&self) -> Router {
        let app = Router::new()
            .nest("/api", api::router())
            .merge(web::router())
            .with_state(self.state.clone());
        self.guard.protect(app)
    }

    /// The URL that logs the Operator in, printed on every start.
    pub fn login_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}{LOGIN_PATH}?token={}",
            self.port,
            self.guard.token().secret()
        )
    }

    pub fn token(&self) -> &Token {
        self.guard.token()
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn data_dir(&self) -> &DataDir {
        &self.data_dir
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Waits for the first start's checks of the credential and the
    /// GitHub Forge's `GH_TOKEN` (R-SEC-7), if this start had them.
    pub async fn settled(&mut self) {
        if let Some(task) = self.first_start.take() {
            let _ = task.await;
        }
    }
}

/// Each stored Forge's row id and kind.
async fn stored_forges(store: &Store) -> Result<Vec<(String, String)>, StoreError> {
    store
        .call(|conn| {
            conn.prepare("SELECT name, kind FROM forges ORDER BY name")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .await
}

/// Measures the Host again every [`capacity::REMEASURE_EVERY`] and publishes
/// `status` when Capacity changed.
async fn remeasure(state: AppState) {
    loop {
        tokio::time::sleep(capacity::REMEASURE_EVERY).await;
        if state.meter.remeasure().await
            && let Err(err) = state.refresh_status().await
        {
            tracing::error!(%err, "could not publish status");
        }
    }
}

/// On a fresh install (no gale credential), pre-fills the Token-kind
/// credential and, unless it exists, the GitHub Forge's `GH_TOKEN` Secret as the
/// Command `gh auth token`, then tests both in the background (R-SEC-7).
async fn first_start(state: &AppState) -> anyhow::Result<Option<tokio::task::JoinHandle<()>>> {
    if !state.credential.prefill().await? {
        return Ok(None);
    }
    let forge = Scope::github();
    let gh_token = Name::parse("GH_TOKEN").expect("GH_TOKEN is a valid name");
    let fill_secret = match state.secrets.entry(&forge, &gh_token).await {
        Err(SecretsError::NotFound) => true,
        other => {
            other?;
            false
        }
    };
    if fill_secret {
        state
            .secrets
            .set(
                &forge,
                &gh_token,
                NewSecret::Command(FIRST_START_COMMAND.into()),
                Actor::Gale,
            )
            .await?;
    }
    let state = state.clone();
    Ok(Some(tokio::spawn(async move {
        if let Err(err) = state.credential.test(Actor::Gale).await {
            tracing::error!(%err, "could not test the gale credential");
        }
        if let Err(err) = state.secrets.test(&forge, &gh_token, Actor::Gale).await {
            tracing::error!(%err, "could not test the GitHub Forge's GH_TOKEN");
        }
        if let Err(err) = state.refresh_forges().await {
            tracing::error!(%err, "could not publish the Forges");
        }
    })))
}

/// Publishes a Consumer, and `status` (the Prepare reservation), whenever
/// its Prepare changes.
async fn follow_prepares(state: AppState, mut changes: broadcast::Receiver<String>) {
    loop {
        let name = match changes.recv().await {
            Ok(name) => Some(name),
            Err(broadcast::error::RecvError::Lagged(_)) => None,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let names = match name {
            Some(name) => vec![name],
            None => match state.consumers.list().await {
                Ok(all) => all.into_iter().map(|c| c.name).collect(),
                Err(err) => {
                    tracing::error!(%err, "could not list Consumers");
                    Vec::new()
                }
            },
        };
        for name in names {
            match state.consumers.publish(&name).await {
                Ok(_) | Err(ConsumersError::NotFound) => {}
                Err(err) => tracing::error!(%err, consumer = %name, "could not publish a Consumer"),
            }
        }
        if let Err(err) = state.refresh_status().await {
            tracing::error!(%err, "could not publish status");
        }
    }
}

/// Follows every Run change: the Consumer's Queue shows its live Runs,
/// `status` its Footprints, and a Run that ended frees Capacity for an
/// admission pass (R-ADM-6).
async fn follow_runs(state: AppState, mut changes: broadcast::Receiver<runs::Change>) {
    loop {
        let changed = match changes.recv().await {
            Ok(change) => vec![change],
            Err(broadcast::error::RecvError::Lagged(_)) => state
                .consumers
                .list()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|c| runs::Change {
                    consumer: c.name,
                    run: String::new(),
                    ended: true,
                    by_operator: false,
                })
                .collect(),
            Err(broadcast::error::RecvError::Closed) => return,
        };
        for change in &changed {
            state.poller.republish(&change.consumer).await;
            // An ending may have made the Consumer Unhealthy (R-RUN-5).
            if change.ended {
                match state.consumers.publish(&change.consumer).await {
                    Ok(_) | Err(ConsumersError::NotFound) => {}
                    Err(err) => {
                        tracing::error!(%err, consumer = %change.consumer, "could not publish a Consumer")
                    }
                }
            }
        }
        if let Err(err) = state.refresh_status().await {
            tracing::error!(%err, "could not publish status");
        }
        if changed.iter().any(|c| c.ended) {
            state.admission.kick();
        }
    }
}

/// How long gale waits before trying again a label swap GitHub refused.
pub const LABEL_RETRY: Duration = Duration::from_secs(60);

/// Swaps `agent-startup-failed` onto each issue a Startup failure asks
/// for (R-RUN-4, ADR 0002), on the Forge of `poller`, recording it as an
/// Action by gale. Every swap is kept until the Forge takes it
/// ([`Runs::pending_label_swaps`]), so one it refused is tried again
/// every `retry`, and those a stopped gale left are done at the next start.
/// Each Forge has its own, so a slow one holds up no other's.
async fn follow_label_swaps(
    state: AppState,
    poller: Poller,
    mut swaps: broadcast::Receiver<runs::LabelSwap>,
    retry: Duration,
) {
    loop {
        let pending = match state.runs.pending_label_swaps().await {
            Ok(pending) => pending,
            Err(err) => {
                tracing::error!(%err, "could not read the label swaps");
                Vec::new()
            }
        };
        let mut waiting = false;
        for swap in pending {
            match label(&state, &poller, &swap).await {
                Swapped::Done => {
                    if let Err(err) = state.runs.label_swap_done(&swap.run).await {
                        tracing::error!(%err, "could not record a label swap");
                    }
                }
                Swapped::Later => waiting = true,
                Swapped::Elsewhere => {}
            }
        }
        let next = tokio::time::sleep(retry);
        tokio::select! {
            got = swaps.recv() => {
                if let Err(broadcast::error::RecvError::Closed) = got {
                    return;
                }
            }
            _ = next, if waiting => {}
        }
    }
}

/// What became of one label swap.
enum Swapped {
    /// The Forge took it, or it can no longer be done: forget it.
    Done,
    /// Try again later.
    Later,
    /// Another Forge's to do.
    Elsewhere,
}

async fn label(state: &AppState, poller: &Poller, swap: &runs::LabelSwap) -> Swapped {
    let repo = match state.consumers.get(&swap.consumer).await {
        Ok(c) if c.forge != poller.forge_name() => return Swapped::Elsewhere,
        Ok(c) => c.repo,
        Err(err) => {
            tracing::warn!(%err, consumer = %swap.consumer, "cannot label a Startup failure");
            return Swapped::Done;
        }
    };
    let written = poller
        .forge()
        .relabel(
            &repo,
            swap.issue,
            crate::spindrift::STARTUP_FAILED_LABEL,
            &swap.remove,
            true,
        )
        .await;
    match written {
        Ok(()) => {}
        Err(ForgeError::Stopped(why)) => {
            tracing::warn!(reason = %why, issue = swap.issue, "no gale credential to label a Startup failure");
            return Swapped::Later;
        }
        Err(ForgeError::Store(err)) => {
            tracing::error!(%err, "could not read the gale credential");
            return Swapped::Later;
        }
        Err(ForgeError::Failed(why)) => {
            tracing::warn!(reason = %why, %repo, issue = swap.issue, "could not label a Startup failure: trying again later");
            return Swapped::Later;
        }
    }
    tracing::info!(%repo, issue = swap.issue, "labelled a Startup failure");
    let detail = format!(
        "Labelled #{} {} after a Startup failure, taking off {}.",
        swap.issue,
        crate::spindrift::STARTUP_FAILED_LABEL,
        swap.remove.join(", ")
    );
    if let Err(err) = crate::actions::record(
        &state.store,
        crate::actions::NewAction {
            actor: Actor::Gale,
            consumer: Some(swap.consumer.clone()),
            issue: Some(swap.issue),
            run: Some(swap.run.clone()),
            what: "label".into(),
            detail,
        },
    )
    .await
    {
        tracing::error!(%err, "could not record an Action");
    }
    Swapped::Done
}

/// After every admission pass, publishes every Queue (R-ADM-6: positions
/// and verdicts) and `status` (the split and the candidates).
async fn follow_admission(state: AppState) {
    let mut passes = state.admission.changes();
    while passes.changed().await.is_ok() {
        match state.consumers.list().await {
            Ok(all) => {
                for c in all {
                    state.poller.republish(&c.name).await;
                }
            }
            Err(err) => tracing::error!(%err, "could not list Consumers"),
        }
        if let Err(err) = state.refresh_status().await {
            tracing::error!(%err, "could not publish status");
        }
    }
}

/// Publishes `status` whenever the Linux builder check's finding changes.
async fn follow_linux_builder(state: AppState) {
    let mut changes = state.linux_builder.changes();
    while changes.changed().await.is_ok() {
        if let Err(err) = state.refresh_status().await {
            tracing::error!(%err, "could not publish status");
        }
    }
}

/// Publishes a Forge's snapshot whenever its polling, its gale credential, a
/// Secret or the set of Consumers changes.
async fn follow_forge(
    state: AppState,
    poller: Poller,
    mut secrets: watch::Receiver<u64>,
    mut polls: watch::Receiver<u64>,
    mut credential: watch::Receiver<u64>,
    mut consumers: watch::Receiver<u64>,
) {
    loop {
        let changed = tokio::select! {
            changed = polls.changed() => changed,
            changed = credential.changed() => changed,
            changed = consumers.changed() => changed,
            changed = secrets.changed() => changed,
        };
        if changed.is_err() {
            return;
        }
        if let Err(err) = state.refresh_forge(&poller).await {
            tracing::error!(%err, "could not publish a Forge");
        }
    }
}

/// The `PATH` Commands run with: `prefix`, then gale's service path.
fn command_path(prefix: Option<PathBuf>) -> std::ffi::OsString {
    let base = capacity::service_path();
    let Some(prefix) = prefix else {
        return base;
    };
    let mut dirs = vec![prefix];
    dirs.extend(std::env::split_paths(&base));
    std::env::join_paths(dirs).unwrap_or(base)
}
