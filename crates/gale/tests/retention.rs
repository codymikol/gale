//! Retention (R-PKG-4, R-CON-7, AC 16, AC 18): ended Run directories older
//! than the retention age are pruned, keeping each Consumer's newest 20 and
//! every live Run; a pruned Run's row says logs pruned.

mod support;

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use support::{TestGale, body_json, request};

/// Seeds a Run row `id` of `consumer` in `state`, ended `age_days` ago
/// (live states have no end), with a Run directory holding a log.
async fn seed(gale: &TestGale, id: &str, consumer: &str, state: &str, age_days: u32) -> PathBuf {
    let (id_, consumer_, state_) = (id.to_owned(), consumer.to_owned(), state.to_owned());
    gale.app
        .state()
        .store
        .call(move |conn| {
            conn.execute(
                "INSERT INTO runs (id, consumer, host, kind, issue, sha, actor, footprint_bytes, \
                 state, ended_at) VALUES (?1, ?2, 'local', 'dispatch', 1, 'abc', 'gale', 1, ?3, \
                 CASE WHEN ?3 IN ('starting', 'running', 'gating') THEN NULL \
                 ELSE strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-' || ?4 || ' days') END)",
                rusqlite::params![id_, consumer_, state_, age_days],
            )
        })
        .await
        .unwrap();
    let dir = gale.app.data_dir().runs_dir().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("stdout.log"), "hello\n").unwrap();
    dir
}

/// A Run id that sorts by `n` (older first), as ULIDs do.
fn id(n: u32) -> String {
    format!("01J000000000000000000{n:05}")
}

async fn prune(gale: &TestGale) {
    gale.app.state().retention.prune().await.unwrap();
}

async fn run(gale: &TestGale, id: &str) -> Value {
    let res = gale
        .send_authed(request("GET", &format!("/api/runs/{id}")))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await
}

#[tokio::test]
async fn an_old_ended_run_is_pruned_unless_among_its_consumers_newest_20() {
    let gale = TestGale::start().await;
    // 22 old ended Runs of `api`: the two oldest are beyond the newest 20.
    let mut dirs = Vec::new();
    for n in 1..=22 {
        dirs.push(seed(&gale, &id(n), "api", "settled", 40).await);
    }

    prune(&gale).await;

    for (n, dir) in (1..=22).zip(&dirs) {
        let pruned = n <= 2;
        assert_eq!(!dir.exists(), pruned, "Run {n}'s directory");
        assert_eq!(run(&gale, &id(n)).await["logs_pruned"], pruned, "Run {n}");
    }
}

#[tokio::test]
async fn a_young_ended_run_and_a_live_run_are_kept() {
    let gale = TestGale::start().await;
    for n in 1..=20 {
        seed(&gale, &id(100 + n), "api", "declined", 40).await;
    }
    let young = seed(&gale, &id(1), "api", "lost", 10).await;
    let live = seed(&gale, &id(2), "api", "running", 0).await;

    prune(&gale).await;

    assert!(young.exists());
    assert!(live.exists());
    assert_eq!(run(&gale, &id(1)).await["logs_pruned"], false);
    assert_eq!(run(&gale, &id(2)).await["logs_pruned"], false);
}

#[tokio::test]
async fn a_removed_consumers_run_directories_age_out_the_same_way() {
    let gale = TestGale::start().await;
    // No Consumer `gone` exists: its Runs outlived it (R-CON-7).
    for n in 1..=21 {
        seed(&gale, &id(n), "gone", "cancelled", 31).await;
    }
    // Another Consumer's newest 20 don't shield `gone`'s.
    for n in 1..=5 {
        seed(&gale, &id(100 + n), "api", "settled", 40).await;
    }

    prune(&gale).await;

    assert_eq!(run(&gale, &id(1)).await["logs_pruned"], true);
    assert_eq!(run(&gale, &id(2)).await["logs_pruned"], false);
    assert_eq!(run(&gale, &id(101)).await["logs_pruned"], false);
}

#[tokio::test]
async fn a_retention_change_applies_on_the_next_prune() {
    let gale = TestGale::start().await;
    for n in 1..=21 {
        seed(&gale, &id(n), "api", "settled", 10).await;
    }
    prune(&gale).await;
    assert_eq!(run(&gale, &id(1)).await["logs_pruned"], false);

    let mut req = request("PUT", "/api/settings");
    *req.body_mut() = Body::from(
        json!({
            "capacity_bytes": null,
            "overhead_bytes": gale::capacity::GIB,
            "prepare_reservation_bytes": 2 * gale::capacity::GIB,
            "hold_wait_seconds": 600,
            "retention_days": 7,
        })
        .to_string(),
    );
    req.headers_mut()
        .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    assert_eq!(gale.send_authed(req).await.status(), StatusCode::OK);
    prune(&gale).await;

    assert_eq!(run(&gale, &id(1)).await["logs_pruned"], true);
}

#[tokio::test]
async fn a_pruned_run_is_published_with_logs_pruned() {
    let gale = TestGale::start().await;
    for n in 1..=21 {
        seed(&gale, &id(n), "api", "settled", 40).await;
    }
    let (_, mut changes) = gale.app.state().events.subscribe(None);

    prune(&gale).await;

    let mut seen = false;
    while let Ok(event) = changes.try_recv() {
        let data: Value = serde_json::from_str(&event.data).unwrap();
        if event.kind == gale::events::Kind::Run
            && event.key == id(1)
            && data["logs_pruned"] == true
        {
            seen = true;
        }
    }
    assert!(seen, "a run snapshot with logs_pruned");
}
