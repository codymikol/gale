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

    #[allow(clippy::type_complexity)]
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

async fn seed(store: &Store, id: &str, consumer: &str, issue: u32, state: &str) {
    let (id, consumer, state) = (id.to_owned(), consumer.to_owned(), state.to_owned());
    store
        .call(move |conn| {
            conn.execute(
                "INSERT INTO runs (id, consumer, host, kind, issue, sha, actor, footprint_bytes, \
                 state) VALUES (?1, ?2, 'local', 'dispatch', ?3, 'abc', 'gale', 1, ?4)",
                rusqlite::params![id, consumer, issue, state],
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_ended_runs_are_each_issues_latest_when_it_is_not_live() {
    let (repo, store, _dir) = repo().await;
    seed(&store, "01", "acme", 1, "failed").await;
    seed(&store, "02", "acme", 1, "succeeded").await;
    seed(&store, "03", "acme", 2, "failed").await;
    seed(&store, "04", "acme", 2, "running").await;
    seed(&store, "05", "other", 1, "failed").await;

    let ids: Vec<String> = repo
        .latest_ended()
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();

    assert_eq!(ids, vec!["02", "05"]);
}

#[tokio::test]
async fn each_consumers_last_launch_is_its_newest_created_at() {
    let (repo, store, _dir) = repo().await;
    seed(&store, "01", "acme", 1, "failed").await;
    seed(&store, "02", "acme", 2, "failed").await;
    seed(&store, "03", "other", 1, "failed").await;
    store
        .call(|conn| {
            conn.execute_batch(
                "UPDATE runs SET created_at = '2026-01-01T00:00:00.000Z' WHERE id = '01'; \
                 UPDATE runs SET created_at = '2026-01-03T00:00:00.000Z' WHERE id = '02'; \
                 UPDATE runs SET created_at = '2026-01-02T00:00:00.000Z' WHERE id = '03';",
            )
        })
        .await
        .unwrap();

    let last = repo.last_launched().await.unwrap();

    assert_eq!(last.len(), 2);
    assert_eq!(last["acme"], "2026-01-03T00:00:00.000Z");
    assert_eq!(last["other"], "2026-01-02T00:00:00.000Z");
}

#[tokio::test]
async fn prune_candidates_are_old_ended_runs_beyond_each_consumers_newest() {
    let (repo, store, _dir) = repo().await;
    for (id, consumer, state) in [
        ("01", "acme", "failed"),
        ("02", "acme", "failed"),
        ("03", "acme", "failed"),
        ("04", "acme", "failed"),
        ("05", "acme", "running"),
        ("06", "other", "failed"),
    ] {
        seed(&store, id, consumer, 1, state).await;
    }
    store
        .call(|conn| {
            conn.execute_batch(
                "UPDATE runs SET ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-10 days') \
                   WHERE id IN ('01', '02', '04', '06'); \
                 UPDATE runs SET ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                   WHERE id = '03'; \
                 UPDATE runs SET logs_pruned = 1 WHERE id = '02';",
            )
        })
        .await
        .unwrap();

    // Keeping the newest 2 of acme's five (05, 04): 03 is too recent, 02
    // is already pruned, 06 is its Consumer's only Run.
    let due = repo.prune_candidates(2, 7).await.unwrap();

    assert_eq!(due, vec!["01"]);
}

#[tokio::test]
async fn reads_and_stamps_a_run_by_id() {
    let (repo, store, _dir) = repo().await;
    store
        .call(|c| {
            c.execute_batch(
                "INSERT INTO runs (id, consumer, host, kind, issue, sha, actor, \
                 footprint_bytes, state) VALUES \
                 ('r1', 'acme', 'h', 'dispatch', 1, 's', 'gale', 0, 'running'), \
                 ('r2', 'acme', 'h', 'recover', 1, 's', 'gale', 0, 'settled'); \
                 UPDATE runs SET failed_recover = 1 WHERE id = 'r2';",
            )
        })
        .await
        .unwrap();

    assert!(repo.get("nope").await.unwrap().is_none());
    assert_eq!(
        repo.get("r1").await.unwrap().unwrap().state.as_str(),
        "running"
    );
    let live: Vec<String> = repo
        .live()
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(live, vec!["r1"]);

    assert!(!repo.mark_ended("r2").await.unwrap().is_empty());
    repo.mark_logs_pruned("r2").await.unwrap();
    assert!(repo.get("r2").await.unwrap().unwrap().logs_pruned);

    assert_eq!(repo.auto_recovers("acme", 1).await.unwrap(), 1);
    assert_eq!(repo.auto_recovers("acme", 2).await.unwrap(), 0);
}
