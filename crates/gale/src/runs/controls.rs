//! The Operator's Run controls (R-RUN-6): Stop, Cancel and Force kill,
//! and the Cancel timeout after which Force kill is offered.

use super::*;

impl Runs {
    /// Stop (R-RUN-6): one SIGTERM, after which spindrift drains, settles
    /// and exits.
    pub async fn stop_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        if let Some(overlay) = run.overlay {
            return Err(ControlError::AlreadySignalled(format!(
                "Run {id} is already {}.",
                overlay.as_str()
            )));
        }
        self.send(&run, Signal::Term).await?;
        let run = self.set_overlay(id, Overlay::Stopping).await?;
        self.record_control(&run, actor, "stop", "Stopped").await?;
        Ok(run)
    }

    /// Cancel (R-RUN-6): two SIGTERMs in all (one more after a Stop), after
    /// which spindrift aborts, releases the issue and exits 7.
    pub async fn cancel_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        let drained = match run.overlay {
            Some(Overlay::Cancelling) => {
                return Err(ControlError::AlreadySignalled(format!(
                    "Run {id} is already cancelling."
                )));
            }
            Some(Overlay::Stopping) => false,
            None => {
                self.send(&run, Signal::Term).await?;
                self.set_overlay(id, Overlay::Stopping).await?;
                tokio::time::sleep(self.inner.timing.signal_gap).await;
                true
            }
        };
        match self.send(&run, Signal::Term).await {
            Ok(()) => {}
            // The first SIGTERM already ended it: the stream tells how.
            Err(ControlError::PidMismatch(_)) if drained => {
                let run = self.get(id).await.map_err(|err| match err {
                    RunsError::Store(err) => err.into(),
                    other => ControlError::Failed(other.to_string()),
                })?;
                self.record_control(&run, actor, "cancel", "Cancelled")
                    .await?;
                return Ok(run);
            }
            Err(err) => return Err(err),
        }
        let run = self.set_overlay(id, Overlay::Cancelling).await?;
        self.record_control(&run, actor, "cancel", "Cancelled")
            .await?;
        Ok(run)
    }

    /// Force kill (R-RUN-6): once a Cancel has taken longer than the
    /// Cancel timeout, SIGKILL, then remove the Box container.
    pub async fn force_kill_run(&self, id: &str, actor: Actor) -> Result<Run, ControlError> {
        let _controlling = self.inner.controlling.lock().await;
        let run = self.live_run(id).await?;
        if run.overlay != Some(Overlay::Cancelling) {
            return Err(ControlError::NotCancelling(format!(
                "Run {id} is not cancelling: Cancel it first."
            )));
        }
        if run.force_killed {
            return Err(ControlError::AlreadySignalled(format!(
                "Run {id} was already force-killed."
            )));
        }
        if !self.is_overdue(&run) {
            return Err(ControlError::TooSoon(format!(
                "Run {id} has been cancelling for less than {} seconds.",
                self.inner.timing.cancel_timeout.as_secs()
            )));
        }
        self.send(&run, Signal::Kill).await?;
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            live.get_mut(id).map(|r| {
                r.force_killed = true;
                r.refresh_status();
                r.clone()
            })
        };
        let run = match updated {
            Some(r) => {
                self.save(&r).await?;
                self.publish(&r);
                self.announce(&r, false);
                r
            }
            None => run,
        };
        self.remove_box(&run).await;
        self.record_control(&run, actor, "force_kill", "Force-killed")
            .await?;
        Ok(run)
    }

    /// The live Run `id`, which a control may signal.
    pub(super) async fn live_run(&self, id: &str) -> Result<Run, ControlError> {
        if let Some(run) = self.inner.live.lock().unwrap().get(id) {
            return Ok(run.clone());
        }
        match self.get(id).await {
            Ok(run) => Err(ControlError::NotRunning(format!(
                "Run {id} is not running: it is {}.",
                run.status
            ))),
            Err(RunsError::NotFound) => Err(ControlError::NotFound),
            Err(RunsError::Store(err)) => Err(err.into()),
            Err(other) => Err(ControlError::Failed(other.to_string())),
        }
    }

    /// Sends `signal` to the Run's spindrift.
    pub(super) async fn send(&self, run: &Run, signal: Signal) -> Result<(), ControlError> {
        let Some(process) = run.process.clone().filter(|p| p.pid.is_some()) else {
            return Err(ControlError::NotRunning(format!(
                "Run {} has no spindrift process yet.",
                run.id
            )));
        };
        match self.inner.host.signal(process, signal).await {
            Ok(()) => {
                tracing::info!(run = %run.id, ?signal, "signalled a Run");
                Ok(())
            }
            Err(SignalFailure::Mismatch) => Err(ControlError::PidMismatch(format!(
                "Run {}'s spindrift is gone or is not the process gale started: gale sent \
                 nothing.",
                run.id
            ))),
            Err(SignalFailure::Failed(why)) => Err(ControlError::Failed(format!(
                "gale could not signal Run {}: {why}",
                run.id
            ))),
        }
    }

    /// Sets a live Run's overlay, saves and publishes it.
    pub(super) async fn set_overlay(
        &self,
        id: &str,
        overlay: Overlay,
    ) -> Result<Run, ControlError> {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            live.get_mut(id).map(|r| {
                r.overlay = Some(overlay);
                r.overlay_ms = Some(now_ms());
                r.overdue = false;
                r.refresh_status();
                r.clone()
            })
        };
        match updated {
            Some(run) => {
                self.save(&run).await?;
                self.publish(&run);
                self.announce(&run, false);
                Ok(run)
            }
            // It ended meanwhile.
            None => self.get(id).await.map_err(|err| match err {
                RunsError::Store(err) => err.into(),
                other => ControlError::Failed(other.to_string()),
            }),
        }
    }

    pub(super) fn is_overdue(&self, run: &Run) -> bool {
        run.overlay == Some(Overlay::Cancelling)
            && run.overlay_ms.is_some_and(|at| {
                now_ms().saturating_sub(at) >= self.inner.timing.cancel_timeout.as_millis() as i64
            })
    }

    /// Offers Force kill once a Cancel has run past the Cancel timeout.
    pub(super) async fn check_overdue(&self, id: &str) {
        let updated = {
            let mut live = self.inner.live.lock().unwrap();
            let Some(run) = live.get_mut(id) else {
                return;
            };
            if run.overdue || !self.is_overdue(run) {
                return;
            }
            run.overdue = true;
            run.refresh_status();
            run.clone()
        };
        self.publish(&updated);
        self.announce(&updated, false);
    }

    pub(super) async fn record_control(
        &self,
        run: &Run,
        actor: Actor,
        what: &str,
        done: &str,
    ) -> Result<(), StoreError> {
        actions::record(
            &self.inner.store,
            NewAction {
                actor,
                consumer: Some(run.consumer.clone()),
                issue: Some(run.issue),
                run: Some(run.id.clone()),
                what: what.into(),
                detail: format!("{done} Run {} of #{}.", run.id, run.issue),
            },
        )
        .await?;
        Ok(())
    }
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
