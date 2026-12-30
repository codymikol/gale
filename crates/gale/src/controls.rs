//! The Operator's controls that reach past the Host (R-RUN-6): Retry
//! re-labels a failed, ambiguous or startup-failed issue so it is eligible
//! again, and Recover launches `spindrift recover <N>` for a failed issue
//! whose work survived. Stop, Cancel and Force kill are
//! [`crate::runs::Runs`]'; Run next is
//! [`crate::admission::Admission::run_next`].

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::app::AppState;
use crate::forge::ForgeError;
use crate::poll::QueueKind;
use crate::runs::{self, ControlError, Launch, Run, RunsError};
use crate::settings;
use crate::spindrift::STARTUP_FAILED_LABEL;

/// Retry: puts the Run's issue back on the Queue's eligible label (the
/// research label for a research Run, else the dispatch label) and takes
/// off the failed, in-progress and `agent-startup-failed` labels. Only for
/// a Run that ended failed, ambiguous or startup-failed, and only while
/// nothing is working on its issue. The next poll queues it.
pub async fn retry(state: &AppState, id: &str, actor: Actor) -> Result<Run, ControlError> {
    let run = state.runs.get(id).await.map_err(|err| match err {
        RunsError::NotFound => ControlError::NotFound,
        RunsError::Store(err) => err.into(),
        other => ControlError::Failed(other.to_string()),
    })?;
    if !run.controls.contains(&crate::runs::Control::Retry) {
        return Err(ControlError::NotRetryable(format!(
            "Run {id} is {}: only a failed, ambiguous or startup-failed Run can be retried.",
            run.status
        )));
    }
    refuse_if_live(state, &run)?;
    let gone = |_| ControlError::Failed(format!("{} is no longer a Consumer.", run.consumer));
    let consumer = state.consumers.get(&run.consumer).await.map_err(gone)?;
    let prepared = state
        .prepares
        .prepared(&run.consumer)
        .await?
        .ok_or_else(|| {
            ControlError::Failed(format!(
                "{} has no Prepared revision to read its labels from.",
                run.consumer
            ))
        })?;
    let labels = &prepared.labels;
    let add = labels.eligible_label(run.kind).to_owned();
    let remove = vec![
        labels.failed.clone(),
        labels.in_progress.clone(),
        STARTUP_FAILED_LABEL.to_owned(),
    ];
    let forge = state
        .poller
        .of(&run.consumer)
        .await
        .ok_or_else(|| {
            ControlError::Failed(format!("gale has no adapter for {}'s Forge.", run.consumer))
        })?
        .forge();
    forge
        .relabel(&consumer.repo, run.issue, &add, &remove, false)
        .await
        .map_err(|err| match err {
            ForgeError::Stopped(why) => ControlError::Failed(format!(
                "gale has no working {} credential to re-label #{}: {why}",
                forge.title(),
                run.issue,
            )),
            ForgeError::Failed(why) => {
                ControlError::Failed(format!("Could not re-label #{}: {why}.", run.issue))
            }
            ForgeError::Store(err) => err.into(),
        })?;
    actions::record(
        &state.store,
        NewAction {
            actor,
            consumer: Some(run.consumer.clone()),
            issue: Some(run.issue),
            run: Some(run.id.clone()),
            what: "retry".into(),
            detail: format!(
                "Retried #{}: labelled {add}, taking off {}.",
                run.issue,
                remove.join(", ")
            ),
        },
    )
    .await?;
    let poller = state.poller.clone();
    tokio::spawn(async move { poller.poll_now().await });
    Ok(run)
}

/// Refuses while something is working on the Run's issue.
fn refuse_if_live(state: &AppState, run: &Run) -> Result<(), ControlError> {
    match state
        .runs
        .live_for(&run.consumer)
        .into_iter()
        .find(|r| r.issue == run.issue)
    {
        Some(live) => Err(ControlError::IssueLive(format!(
            "#{} has a live Run ({}, {}).",
            run.issue, live.id, live.status
        ))),
        None => Ok(()),
    }
}

/// How often recover resolves afresh because something changed under it.
const RECOVER_ATTEMPTS: usize = 3;

/// Recover (R-RUN-6): launches `spindrift recover <N>` for the Run's issue
/// now, as `actor`. Only for a Run that settled failed with its work still
/// there to land (an outbox bundle or an open PR), and only while nothing
/// is working on its issue. Answers the new recover Run.
pub async fn recover(state: &AppState, id: &str, actor: Actor) -> Result<Run, ControlError> {
    let run = state.runs.get(id).await.map_err(|err| match err {
        RunsError::NotFound => ControlError::NotFound,
        RunsError::Store(err) => err.into(),
        other => ControlError::Failed(other.to_string()),
    })?;
    if !run.controls.contains(&crate::runs::Control::Recover) {
        return Err(ControlError::NotRecoverable(format!(
            "Run {id} is {}: only a failed Run that left an outbox bundle or an open PR can be \
             recovered.",
            run.status
        )));
    }
    let failed = |err| match err {
        RunsError::Store(err) => err.into(),
        other => ControlError::Failed(format!(
            "Could not launch a recover of #{}: {other}",
            run.issue
        )),
    };
    // Before the lock: a Secret's Command or a token mint may be slow, and
    // must not hold up admission. Errors wait for the checks under it, and
    // whatever changed meanwhile is resolved again.
    // Nor should it hold up the plainest refusal, so that one is made twice.
    let mut attempts = 0;
    let (_launching, ready) = loop {
        attempts += 1;
        refuse_if_live(state, &run)?;
        let early = match state.prepares.prepared(&run.consumer).await? {
            Some(prepared) => {
                let resolution = state.runs.resolve(&run.consumer, &prepared).await;
                Some((prepared, resolution))
            }
            None => None,
        };
        let launching = state.runs.hold_launches().await;
        refuse_if_live(state, &run)?;
        state.consumers.get(&run.consumer).await.map_err(|_| {
            ControlError::Failed(format!("{} is no longer a Consumer.", run.consumer))
        })?;
        let Some(now) = state.prepares.prepared(&run.consumer).await? else {
            break (launching, None);
        };
        if let Some((prepared, resolution)) = early
            && prepared == now
        {
            let stale = match &resolution {
                Ok(resolution) => !state.runs.is_current(resolution).await.map_err(failed)?,
                Err(_) => false,
            };
            if !stale {
                break (launching, Some((prepared, resolution)));
            }
        }
        if attempts == RECOVER_ATTEMPTS {
            return Err(ControlError::Failed(format!(
                "Could not launch a recover of #{}: its Secrets or Prepared revision kept changing.",
                run.issue
            )));
        }
    };
    let (prepared, resolution) = ready.ok_or_else(|| {
        ControlError::Failed(format!(
            "{} has no Prepared revision to launch from.",
            run.consumer
        ))
    })?;
    let overhead = settings::load(&state.store).await?.overhead_bytes;
    actions::record(
        &state.store,
        NewAction {
            actor,
            consumer: Some(run.consumer.clone()),
            issue: Some(run.issue),
            run: Some(run.id.clone()),
            what: "recover".into(),
            detail: format!("Recovered #{}: launching spindrift recover.", run.issue),
        },
    )
    .await?;
    let launch = Launch {
        consumer: run.consumer.clone(),
        kind: QueueKind::Recover,
        issue: run.issue,
        title: run.title.clone(),
        footprint_bytes: runs::footprint(&prepared, overhead),
        prepared,
        actor,
        failed_recover: false,
    };
    let launched = state
        .runs
        .launch(launch, resolution.map_err(failed)?)
        .await
        .map_err(failed)?;
    Ok(launched)
}
