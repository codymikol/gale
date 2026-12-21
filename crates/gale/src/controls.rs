//! The Operator's controls that reach past the Host (R-RUN-6): Retry
//! re-labels a failed, ambiguous or startup-failed issue so it is eligible
//! again. Stop, Cancel and Force kill are [`crate::runs::Runs`]'; Run next
//! is [`crate::admission::Admission::run_next`].

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::app::AppState;
use crate::poll::QueueKind;
use crate::runs::{ControlError, Run, RunsError};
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
    if let Some(live) = state
        .runs
        .live_for(&run.consumer)
        .into_iter()
        .find(|r| r.issue == run.issue)
    {
        return Err(ControlError::IssueLive(format!(
            "#{} has a live Run ({}, {}).",
            run.issue, live.id, live.status
        )));
    }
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
    let add = match run.kind {
        QueueKind::Research => labels.research.clone(),
        QueueKind::Dispatch | QueueKind::Recover => labels.dispatch.clone(),
    };
    let remove = vec![
        labels.failed.clone(),
        labels.in_progress.clone(),
        STARTUP_FAILED_LABEL.to_owned(),
    ];
    let owner = consumer.repo.split('/').next().unwrap_or_default();
    let token = match state.credential.token_for(owner).await? {
        Ok(token) => token,
        Err(failure) => {
            return Err(ControlError::Failed(format!(
                "gale has no working GitHub credential to re-label #{}: {}",
                run.issue,
                failure.reason()
            )));
        }
    };
    state
        .github
        .relabel(&token, &consumer.repo, run.issue, &add, &remove)
        .await
        .map_err(|why| {
            ControlError::Failed(format!("Could not re-label #{}: {why}.", run.issue))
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
