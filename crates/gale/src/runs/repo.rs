//! The SQL behind [`Runs`](super::Runs), kept apart from its logic.

use rusqlite::params;

use super::LabelSwap;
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

    pub async fn delete_label_swap(&self, run: &str) -> Result<(), StoreError> {
        let run = run.to_owned();
        self.store
            .call(move |conn| conn.execute("DELETE FROM label_swaps WHERE run = ?1", [run]))
            .await?;
        Ok(())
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
}
