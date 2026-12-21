//! A missing Box image (R-SUP-5, R-SUP-6): probing, Preparing the pinned
//! revision again and relaunching the Run in its own directory.

use super::*;

impl Runs {
    /// Prepares a `starting` Run's revision again and then launches it, in
    /// the background: its Box image is missing (R-SUP-5, R-SUP-6).
    pub(super) fn relaunch_later(&self, run: Run, missing: String) {
        let this = self.clone();
        tokio::spawn(async move {
            match this.prepare_again_and_launch(&run, &missing).await {
                Ok(()) => {}
                // A second miss right after a re-Prepare (R-SUP-5).
                Err(Relaunch::StillMissing(why)) => {
                    this.end(&run.id, RunState::StartupFailed, Some(why), None)
                        .await;
                }
                // Not the Consumer's fault (R-SUP-5, R-SEC-3): spindrift
                // never took it, and nothing is labelled or counted.
                Err(Relaunch::NotRelaunched(why)) => {
                    this.end(&run.id, RunState::Declined, Some(why), None).await;
                }
            }
        });
    }

    /// Probes the runtime, re-Prepares the pinned revision, probes again
    /// where gale probes before a launch, and launches. The error says why
    /// it did not launch, and whether that is a Startup failure.
    pub(super) async fn prepare_again_and_launch(
        &self,
        run: &Run,
        missing: &str,
    ) -> Result<(), Relaunch> {
        let sha = short(&run.sha).to_owned();
        tracing::info!(run = %run.id, %missing, "a Run's Box image is missing: Preparing again");
        if let Err(err) = actions::record(
            &self.inner.store,
            NewAction {
                actor: Actor::Gale,
                consumer: Some(run.consumer.clone()),
                issue: Some(run.issue),
                run: Some(run.id.clone()),
                what: "reprepare".into(),
                detail: format!(
                    "The Box image of {sha} is missing ({missing}): Preparing it again before \
                     launching #{}.",
                    run.issue
                ),
            },
        )
        .await
        {
            tracing::error!(%err, run = %run.id, "could not record an Action");
        }
        let prepared = self.prepared(run).await?;
        if let Err(HostFailure(why)) = self.inner.host.probe_runtime(&prepared.runtime).await {
            return Err(Relaunch::NotRelaunched(format!(
                "Its Box image looked missing, but {} is not answering ({why}), so gale did not \
                 Prepare {sha} again.",
                prepared.runtime
            )));
        }
        self.inner
            .prepares
            .prepare_again(&run.consumer, &run.sha)
            .await
            .map_err(|why| format!("gale could not Prepare {sha} again: {why}"))?;
        self.mark_reprepared(&run.id).await;
        // The build may have recorded a new image tag.
        let prepared = self.prepared(run).await?;
        if probes_first(run, &prepared)
            && let Err(HostFailure(missing)) = self
                .inner
                .host
                .probe_image(image_spec(&run.consumer, &prepared))
                .await
        {
            return Err(Relaunch::StillMissing(format!(
                "Its Box image is still missing right after gale Prepared {sha} again: {missing}."
            )));
        }
        let (env, unset, names, refresh) = self.resolve(&run.consumer, &prepared).await.map_err(|err| match err {
            RunsError::SecretsUnavailable(why) => why,
            other => {
                tracing::error!(err = %other, run = %run.id, "could not resolve a Run's Secrets");
                "gale could not resolve the Run's Secrets.".to_owned()
            }
        })?;
        if !self.inner.live.lock().unwrap().contains_key(&run.id) {
            return Ok(());
        }
        self.inner
            .resolved
            .lock()
            .unwrap()
            .insert(run.id.clone(), names);
        let current = self.get(&run.id).await.map_err(|err| {
            tracing::error!(%err, run = %run.id, "could not read a Run");
            "gale could not read the Run.".to_owned()
        })?;
        self.spawn_process(&current, &prepared, env, unset, refresh)
            .await
            .map_err(|err| {
                tracing::error!(%err, run = %run.id, "could not record a Run");
                "gale could not record the Run's launch.".to_owned()
            })
            .map_err(Relaunch::NotRelaunched)
    }

    /// Records that gale Prepared a live Run's revision again (R-SUP-5).
    pub(super) async fn mark_reprepared(&self, id: &str) {
        let updated = self.inner.live.lock().unwrap().get_mut(id).map(|r| {
            r.reprepared = true;
            r.clone()
        });
        if let Some(run) = updated
            && let Err(err) = self.save(&run).await
        {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
    }

    /// Puts a Run whose spindrift found no Box image back to `starting`,
    /// with no process, and Prepares it again (R-SUP-5).
    pub(super) async fn missed_image(&self, id: &str, line: &str) {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            let Some(run) = live.get_mut(id) else {
                return;
            };
            run.state = RunState::Starting;
            run.process = None;
            run.exit_code = None;
            run.report_offset = 0;
            run.reason = Some(format!(
                "Its Box image is missing: gale is Preparing {} again.",
                short(&run.sha)
            ));
            run.refresh_status();
            run.clone()
        };
        let rid = id.to_owned();
        let cleared = self
            .inner
            .store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET pid = NULL, pid_start = NULL, wrapper_pid = NULL, \
                     wrapper_start = NULL WHERE id = ?1",
                    [rid],
                )
            })
            .await;
        if let Err(err) = cleared {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
        if let Err(err) = self.save(&updated).await {
            tracing::error!(run = %id, %err, "could not record a Run");
        }
        self.publish(&updated);
        self.announce(&updated, false);
        self.relaunch_later(updated, line.to_owned());
    }
}

/// Why gale did not launch a Run again after its Box image went missing
/// (R-SUP-5). Each message is a sentence.
#[derive(Debug)]
pub(super) enum Relaunch {
    /// The image is still missing right after a re-Prepare: a Startup
    /// failure.
    StillMissing(String),
    /// The runtime did not answer, the re-Prepare failed, or a Secret did
    /// not resolve: not the Consumer's fault, so not a Startup failure.
    NotRelaunched(String),
}

impl From<String> for Relaunch {
    fn from(why: String) -> Relaunch {
        Relaunch::NotRelaunched(why)
    }
}

/// Whether gale checks the Box image before launching `run` (R-SUP-6): on
/// bwrap, and for every recover Run.
pub(super) fn probes_first(run: &Run, prepared: &PreparedRevision) -> bool {
    prepared.runtime == "bwrap" || run.kind == QueueKind::Recover
}

pub(super) fn image_spec(consumer: &str, prepared: &PreparedRevision) -> ImageSpec {
    ImageSpec {
        consumer: consumer.to_owned(),
        runtime: prepared.runtime.clone(),
        image_tag: prepared.image_tag.clone(),
        generation: prepared.generation.clone(),
        nix_in_box: prepared.nix_in_box,
        closure_paths: prepared.closure_paths.clone(),
    }
}
