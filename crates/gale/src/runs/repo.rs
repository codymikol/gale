//! The SQL behind [`Runs`](super::Runs), kept apart from its logic: every
//! read or write of the `runs` and `label_swaps` tables goes through here.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use super::{COLUMNS, Filter, LabelSwap, Launch, Overlay, Run, from_row};
use crate::host::RunProcess;
use crate::report::SettledState;
use crate::store::{Store, StoreError};

#[derive(Clone)]
pub struct RunsRepo {
    store: Store,
}

impl RunsRepo {
    pub fn new(store: Store) -> RunsRepo {
        RunsRepo { store }
    }

    /// Records a label swap; one already recorded for the Run is kept.
    pub async fn add_label_swap(&self, swap: &LabelSwap) -> Result<(), StoreError> {
        let swap = swap.clone();
        self.store
            .call(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO label_swaps (run, consumer, issue, remove) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        swap.run,
                        swap.consumer,
                        swap.issue as i64,
                        serde_json::to_string(&swap.remove).expect("strings serialize")
                    ],
                )
            })
            .await?;
        Ok(())
    }

    /// The label swaps not yet done, oldest Run first.
    pub async fn label_swaps(&self) -> Result<Vec<LabelSwap>, StoreError> {
        self.store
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

    /// Forgets a label swap, done or no longer possible.
    pub async fn delete_label_swap(&self, run: &str) -> Result<(), StoreError> {
        let run = run.to_owned();
        self.store
            .call(move |conn| conn.execute("DELETE FROM label_swaps WHERE run = ?1", [run]))
            .await?;
        Ok(())
    }

    /// Each issue's latest Run, where that Run ended, oldest first.
    pub async fn latest_ended(&self) -> Result<Vec<Run>, StoreError> {
        self.store
            .call(|conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs r WHERE state NOT IN ('starting', 'running', \
                     'gating') AND id = (SELECT MAX(id) FROM runs r2 \
                     WHERE r2.consumer = r.consumer AND r2.issue = r.issue) ORDER BY id"
                ))?
                .query_map([], from_row)?
                .collect()
            })
            .await
    }

    /// When each Consumer last launched a Run.
    pub async fn last_launched(&self) -> Result<HashMap<String, String>, StoreError> {
        self.store
            .call(|conn| {
                conn.prepare_cached("SELECT consumer, MAX(created_at) FROM runs GROUP BY consumer")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await
    }

    /// Ids of the ended Runs whose directories are due to be pruned: not
    /// among their Consumer's newest `keep`, ended more than `days` ago, and
    /// not pruned yet. Whether the scheduler still supervises one is for the
    /// caller to check.
    pub async fn prune_candidates(&self, keep: u32, days: u64) -> Result<Vec<String>, StoreError> {
        self.store
            .call(move |conn| {
                conn.prepare(
                    "SELECT id FROM ( \
                       SELECT id, state, ended_at, logs_pruned, \
                         ROW_NUMBER() OVER (PARTITION BY consumer ORDER BY id DESC) AS newest \
                       FROM runs) \
                     WHERE newest > ?1 AND logs_pruned = 0 \
                       AND state NOT IN ('starting', 'running', 'gating') \
                       AND ended_at IS NOT NULL \
                       AND ended_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?2) \
                     ORDER BY id",
                )?
                .query_map(params![keep, format!("-{days} days")], |r| r.get(0))?
                .collect()
            })
            .await
    }

    /// Forgets the process ids of a Run's spindrift and wrapper.
    pub async fn clear_pids(&self, run: &str) -> Result<(), StoreError> {
        let run = run.to_owned();
        self.store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET pid = NULL, pid_start = NULL, wrapper_pid = NULL, \
                     wrapper_start = NULL WHERE id = ?1",
                    [run],
                )
            })
            .await?;
        Ok(())
    }

    /// The Runs not yet ended (`starting`, `running`, `gating`), oldest first.
    pub async fn live(&self) -> Result<Vec<Run>, StoreError> {
        self.store
            .call(|conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs WHERE state IN ('starting', 'running', 'gating') \
                     ORDER BY id"
                ))?
                .query_map([], from_row)?
                .collect()
            })
            .await
    }

    /// One Run by id.
    pub async fn get(&self, id: &str) -> Result<Option<Run>, StoreError> {
        let id = id.to_owned();
        self.store
            .call(move |conn| {
                conn.query_row(
                    &format!("SELECT {COLUMNS} FROM runs WHERE id = ?1"),
                    [id],
                    from_row,
                )
                .optional()
            })
            .await
    }

    /// Runs matching `filter`, newest first, at most `limit`.
    pub async fn list(&self, filter: Filter, limit: u32) -> Result<Vec<Run>, StoreError> {
        self.store
            .call(move |conn| {
                let mut sql = format!("SELECT {COLUMNS} FROM runs WHERE 1 = 1");
                let mut args: Vec<String> = Vec::new();
                if let Some(c) = filter.consumer {
                    args.push(c);
                    sql.push_str(&format!(" AND consumer = ?{}", args.len()));
                }
                if let Some(n) = filter.issue {
                    args.push(n.to_string());
                    sql.push_str(&format!(" AND issue = CAST(?{} AS INTEGER)", args.len()));
                }
                if let Some(s) = filter.state {
                    args.push(s);
                    sql.push_str(&format!(
                        " AND (state = ?{n} OR (state = 'settled' AND outcome = ?{n}))",
                        n = args.len()
                    ));
                }
                if let Some(k) = filter.kind {
                    args.push(k);
                    sql.push_str(&format!(" AND kind = ?{}", args.len()));
                }
                if let Some(b) = filter.before {
                    args.push(b);
                    sql.push_str(&format!(" AND id < ?{}", args.len()));
                }
                sql.push_str(&format!(" ORDER BY id DESC LIMIT {limit}"));
                conn.prepare(&sql)?
                    .query_map(rusqlite::params_from_iter(args), from_row)?
                    .collect::<rusqlite::Result<Vec<Run>>>()
            })
            .await
    }

    /// Every Run that ended at or after `at` (RFC 3339), oldest first.
    pub async fn ended_since(&self, at: &str) -> Result<Vec<Run>, StoreError> {
        let at = at.to_owned();
        self.store
            .call(move |conn| {
                conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM runs WHERE ended_at IS NOT NULL \
                     AND julianday(ended_at) >= julianday(?1) ORDER BY id"
                ))?
                .query_map([at], from_row)?
                .collect()
            })
            .await
    }

    /// Marks a Run's logs pruned.
    pub async fn mark_logs_pruned(&self, id: &str) -> Result<(), StoreError> {
        let rid = id.to_owned();
        self.store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET logs_pruned = 1, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
                    [rid],
                )
            })
            .await?;
        Ok(())
    }

    /// Records a new `starting` Run of `launch` on `host` under `id`, and
    /// returns its row.
    pub async fn insert(
        &self,
        id: &str,
        host: &'static str,
        launch: &Launch,
    ) -> Result<Run, StoreError> {
        let (id, l) = (id.to_owned(), launch.clone());
        self.store
            .call(move |conn| {
                conn.query_row(
                    &format!(
                        "INSERT INTO runs (id, consumer, host, kind, issue, title, sha, actor, \
                         footprint_bytes, state, failed_recover) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'starting', ?10) \
                         RETURNING {COLUMNS}"
                    ),
                    params![
                        id,
                        l.consumer,
                        host,
                        l.kind.as_str(),
                        l.issue as i64,
                        l.title,
                        l.prepared.sha,
                        l.actor.as_str(),
                        l.footprint_bytes as i64,
                        l.failed_recover
                    ],
                    from_row,
                )
            })
            .await
    }

    /// Records the processes a Run's spindrift and wrapper run as.
    pub async fn set_process(&self, id: &str, p: &RunProcess) -> Result<(), StoreError> {
        let (id, p) = (id.to_owned(), p.clone());
        self.store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET pid = ?1, pid_start = ?2, wrapper_pid = ?3, \
                     wrapper_start = ?4, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                     WHERE id = ?5",
                    params![p.pid, p.pid_start, p.wrapper_pid, p.wrapper_start, id],
                )
            })
            .await?;
        Ok(())
    }

    /// Stamps a Run's end time and returns it.
    pub async fn mark_ended(&self, id: &str) -> Result<String, StoreError> {
        let rid = id.to_owned();
        self.store
            .call(move |conn| {
                conn.query_row(
                    "UPDATE runs SET ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                     WHERE id = ?1 RETURNING ended_at",
                    [rid],
                    |r| r.get::<_, String>(0),
                )
            })
            .await
    }

    /// Saves a Run's state and the fields its supervision changes.
    pub async fn save(&self, run: &Run) -> Result<(), StoreError> {
        let r = run.clone();
        self.store
            .call(move |conn| {
                conn.execute(
                    "UPDATE runs SET state = ?1, phase = ?2, outcome = ?3, reason = ?4, \
                     pr_url = ?5, record_id = ?6, boxed = ?7, report_offset = ?8, exit_code = ?9, \
                     overlay = ?11, overlay_ms = ?12, force_killed = ?13, salvage = ?14, reprepared = ?15, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?10",
                    params![
                        r.state.as_str(),
                        r.phase,
                        r.outcome.map(SettledState::as_str),
                        r.reason,
                        r.pr_url,
                        r.record_id,
                        r.boxed,
                        r.report_offset as i64,
                        r.exit_code,
                        r.id,
                        r.overlay.map(Overlay::as_str),
                        r.overlay_ms,
                        r.force_killed,
                        r.salvage,
                        r.reprepared
                    ],
                )
            })
            .await?;
        Ok(())
    }

    /// The automatic recovers (Actor gale) of the issue as an `agent-failed`
    /// one (not for the trigger label) since the count last reset (R-REC-1):
    /// since the Operator last acted on it (a Run of theirs, Retry, Recover
    /// or Run next) or a dispatch Run of it settled. Joins `actions`.
    pub async fn auto_recovers(&self, consumer: &str, issue: u64) -> Result<u32, StoreError> {
        let (consumer, issue) = (consumer.to_owned(), issue as i64);
        self.store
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
}
