//! The Runs repository: the SQL behind label swaps and process ids, run
//! against a real SQLite store.

use gale::runs::LabelSwap;
use gale::runs::repo::RunsRepo;
use gale::store::Store;

async fn repo() -> (RunsRepo, Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("gale.db")).await.unwrap();
    (RunsRepo::new(store.clone()), store, dir)
}

fn swap(run: &str, remove: &[&str]) -> LabelSwap {
    LabelSwap {
        consumer: "acme".into(),
        run: run.into(),
        issue: 7,
        remove: remove.iter().map(|s| s.to_string()).collect(),
    }
}

#[tokio::test]
async fn a_label_swap_stays_pending_until_it_is_done() {
    let (repo, _store, _dir) = repo().await;
    repo.add_label_swap(&swap("02", &["agent-ready"]))
        .await
        .unwrap();
    repo.add_label_swap(&swap("01", &["a", "b"])).await.unwrap();

    let pending = repo.label_swaps().await.unwrap();
    assert_eq!(
        pending,
        vec![swap("01", &["a", "b"]), swap("02", &["agent-ready"])]
    );

    repo.delete_label_swap("01").await.unwrap();
    assert_eq!(
        repo.label_swaps().await.unwrap(),
        vec![swap("02", &["agent-ready"])]
    );
}

#[tokio::test]
async fn recording_a_label_swap_twice_keeps_the_first() {
    let (repo, _store, _dir) = repo().await;
    repo.add_label_swap(&swap("01", &["a"])).await.unwrap();
    repo.add_label_swap(&swap("01", &["b"])).await.unwrap();

    assert_eq!(repo.label_swaps().await.unwrap(), vec![swap("01", &["a"])]);
}

#[tokio::test]
async fn clearing_pids_forgets_only_that_runs_processes() {
    let (repo, store, _dir) = repo().await;
    store
        .call(|c| {
            for id in ["r1", "r2"] {
                c.execute(
                    "INSERT INTO runs (id, consumer, host, kind, issue, sha, actor, \
                     footprint_bytes, state, pid, pid_start, wrapper_pid, wrapper_start) \
                     VALUES (?1, 'acme', 'h', 'dispatch', 1, 's', 'gale', 0, 'running', \
                     10, 'a', 11, 'b')",
                    [id],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();

    repo.clear_pids("r1").await.unwrap();

    let rows: Vec<(
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<String>,
    )> = store
        .call(|c| {
            c.prepare(
                "SELECT id, pid, pid_start, wrapper_pid, wrapper_start FROM runs ORDER BY id",
            )?
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect()
        })
        .await
        .unwrap();
    assert_eq!(rows[0], ("r1".into(), None, None, None, None));
    assert_eq!(
        rows[1],
        (
            "r2".into(),
            Some(10),
            Some("a".into()),
            Some(11),
            Some("b".into())
        )
    );
}
