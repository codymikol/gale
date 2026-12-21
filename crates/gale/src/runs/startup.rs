//! Startup failures (R-RUN-4, R-RUN-5, ADR 0002): the decline and
//! Startup-failure counters, the label swap, and the automatic recover
//! count (R-REC-1).

use super::*;

impl Runs {
    /// Consecutive declines of the Run's issue so far (R-RUN-4).
    pub(super) async fn declines(&self, run: &Run) -> u32 {
        let (consumer, issue) = (run.consumer.clone(), run.issue as i64);
        self.inner
            .store
            .call(move |conn| {
                conn.query_row(
                    "SELECT count FROM declines WHERE consumer = ?1 AND issue = ?2",
                    params![consumer, issue],
                    |r| r.get::<_, u32>(0),
                )
                .optional()
            })
            .await
            .unwrap_or_else(|err| {
                tracing::error!(%err, "could not read an issue's declines");
                None
            })
            .unwrap_or(0)
    }

    /// Counts an ending towards the Startup-failure counters (R-RUN-4,
    /// R-RUN-5, persisted per R-STO-1): a decline spindrift made (not a
    /// host-tainted one)
    /// adds one to its issue's; a Startup failure clears its issue's and
    /// adds one to its Consumer's, the second in a row making the Consumer
    /// Unhealthy; a Run that got its Box clears both.
    pub(super) async fn count(&self, run: &Run) -> Result<Option<Counted>, StoreError> {
        let (consumer, issue) = (run.consumer.clone(), run.issue as i64);
        let (state, boxed, code) = (run.state, run.boxed, run.exit_code);
        self.inner
            .store
            .call(move |conn| {
                let tx = conn.transaction()?;
                let counted = match state {
                    // A decline with no exit status is gale not relaunching
                    // it (R-SUP-5): it counts nothing.
                    RunState::Declined if code.is_some_and(|c| c != 5) => {
                        tx.execute(
                            "INSERT INTO declines (consumer, issue, count) VALUES (?1, ?2, 1) \
                             ON CONFLICT (consumer, issue) DO UPDATE SET count = count + 1",
                            params![consumer, issue],
                        )?;
                        None
                    }
                    RunState::StartupFailed => {
                        tx.execute(
                            "DELETE FROM declines WHERE consumer = ?1 AND issue = ?2",
                            params![consumer, issue],
                        )?;
                        let row: Option<(u32, Option<String>)> = tx
                            .query_row(
                                "UPDATE consumers SET startup_failures = startup_failures + 1 \
                                 WHERE name = ?1 RETURNING startup_failures, unhealthy",
                                [&consumer],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        match row {
                            None => None,
                            Some((_, Some(_))) => Some(Counted::AlreadyUnhealthy),
                            Some((n, None)) if n >= UNHEALTHY_AFTER => {
                                tx.execute(
                                    "UPDATE consumers SET unhealthy = ?1 WHERE name = ?2",
                                    params![
                                        format!(
                                            "{n} Startup failures in a row, the last on #{issue}."
                                        ),
                                        consumer
                                    ],
                                )?;
                                Some(Counted::Unhealthy)
                            }
                            Some(_) => Some(Counted::Label),
                        }
                    }
                    _ if boxed => {
                        tx.execute(
                            "DELETE FROM declines WHERE consumer = ?1 AND issue = ?2",
                            params![consumer, issue],
                        )?;
                        tx.execute(
                            "UPDATE consumers SET startup_failures = 0 WHERE name = ?1",
                            [&consumer],
                        )?;
                        None
                    }
                    _ => None,
                };
                tx.commit()?;
                Ok(counted)
            })
            .await
    }

    /// Asks for the Run's issue to be labelled `agent-startup-failed`
    /// (ADR 0002): the swap goes out on [`Runs::label_swaps`].
    pub(super) async fn label_later(&self, run: &Run) {
        let prepared = match self.prepared(run).await {
            Ok(p) => p,
            Err(why) => {
                tracing::error!(run = %run.id, reason = %why, "cannot label a Startup failure");
                return;
            }
        };
        let remove = prepared.labels.queue_labels(run.kind);
        let swap = LabelSwap {
            consumer: run.consumer.clone(),
            run: run.id.clone(),
            issue: run.issue,
            remove,
        };
        let row = swap.clone();
        let kept = self
            .inner
            .store
            .call(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO label_swaps (run, consumer, issue, remove) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        row.run,
                        row.consumer,
                        row.issue as i64,
                        serde_json::to_string(&row.remove).expect("strings serialize")
                    ],
                )
            })
            .await;
        if let Err(err) = kept {
            tracing::error!(run = %run.id, %err, "could not record a label swap");
        }
        let _ = self.inner.label_swaps.send(swap);
    }

    /// The label swaps GitHub has not taken yet, oldest first.
    pub async fn pending_label_swaps(&self) -> Result<Vec<LabelSwap>, StoreError> {
        self.inner
            .store
            .call(|conn| {
                conn.prepare("SELECT run, consumer, issue, remove FROM label_swaps ORDER BY run")?
                    .query_map([], |r| {
                        let remove: String = r.get(3)?;
                        Ok(LabelSwap {
                            run: r.get(0)?,
                            consumer: r.get(1)?,
                            issue: r.get::<_, i64>(2)? as u64,
                            remove: serde_json::from_str(&remove).unwrap_or_default(),
                        })
                    })?
                    .collect()
            })
            .await
    }

    /// Forgets a label swap: GitHub took it, or it can no longer be done.
    pub async fn label_swap_done(&self, run: &str) -> Result<(), StoreError> {
        let run = run.to_owned();
        self.inner
            .store
            .call(move |conn| conn.execute("DELETE FROM label_swaps WHERE run = ?1", [run]))
            .await?;
        Ok(())
    }

    /// The automatic recovers (Actor gale) of the issue as an `agent-failed`
    /// one (not for the trigger label) since the count last
    /// reset (R-REC-1): since the Operator last acted on it (a Run of
    /// theirs, Retry, Recover or Run next) or a dispatch Run of it settled.
    /// Derived from `runs` and `actions`, so it survives restarts.
    pub async fn auto_recovers(&self, consumer: &str, issue: u64) -> Result<u32, StoreError> {
        let (consumer, issue) = (consumer.to_owned(), issue as i64);
        self.inner
            .store
            .call(move |conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM runs WHERE consumer = ?1 AND issue = ?2 \
                     AND kind = 'recover' AND actor = 'gale' AND failed_recover = 1 \
                     AND created_at > COALESCE(( \
                       SELECT MAX(at) FROM ( \
                         SELECT created_at AS at FROM runs WHERE consumer = ?1 AND issue = ?2 \
                           AND (actor = 'operator' OR (kind = 'dispatch' AND state = 'settled')) \
                         UNION ALL \
                         SELECT at FROM actions WHERE consumer = ?1 AND issue = ?2 \
                           AND actor = 'operator' AND what IN ('retry', 'recover', 'run_next') \
                       )), '')",
                    params![consumer, issue],
                    |r| r.get::<_, u32>(0),
                )
            })
            .await
    }

    /// Every label swap a Startup failure asks for, as it happens; each is
    /// also kept in [`Runs::pending_label_swaps`] until it is done.
    pub fn label_swaps(&self) -> broadcast::Receiver<LabelSwap> {
        self.inner.label_swaps.subscribe()
    }
}

/// What an ending did to the Startup-failure counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Counted {
    /// The Consumer's first Startup failure in a row: label the issue.
    Label,
    /// Its second: the Consumer is now Unhealthy, and no issue is labelled.
    Unhealthy,
    /// The Consumer was Unhealthy already (a Run launched before it was).
    AlreadyUnhealthy,
}

/// A Startup failure's label swap (ADR 0002): `agent-startup-failed` on,
/// the labels that put the issue in its Queue off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelSwap {
    pub consumer: String,
    pub run: String,
    pub issue: u64,
    pub remove: Vec<String>,
}
