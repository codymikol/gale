//! Full admission (US-6, US-10, US-11; R-ADM-2 to R-ADM-5, R-CON-6, G-2):
//! the order, the greedy walk's positions and verdicts, the hold, the
//! Consumer cap, Pause and the `status` split, against the fake `nix`.
//!
//! These gales do not admit on their own: each test runs its passes, so
//! what launches when is deterministic.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use gale::actions::{self, Scope};
use gale::capacity::GIB;
use serde_json::{Value, json};
use support::nix::{Spindrift, log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

async fn get(gale: &TestGale, path: &str) -> Value {
    body_json(gale.send_authed(request("GET", path)).await).await
}

async fn until(gale: &TestGale, path: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..400 {
        last = get(gale, path).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{path} never got {what}: {last:#}");
}

/// Adds `acme/<name>` (with `spindrift`'s revision) and waits for it to be
/// Prepared.
async fn ready_with(gale: &TestGale, name: &str, spindrift: &Spindrift) {
    let repo = format!("acme/{name}");
    gale.forge.spindrift_repo(&repo, spindrift);
    gale.github.repo(&repo);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await;
}

/// A Consumer whose Footprint is 7 GiB (6g plus the 1 GiB overhead).
async fn ready(gale: &TestGale, name: &str) {
    ready_with(gale, name, &Spindrift::default()).await;
}

/// A Consumer with a `limit` Box memory limit, such as "8g".
async fn ready_sized(gale: &TestGale, name: &str, limit: &str) {
    let mut s = Spindrift::default();
    s.run_input = Some(
        s.run_input
            .unwrap()
            .replace("\"6g\"", &format!("\"{limit}\"")),
    );
    ready_with(gale, name, &s).await;
}

fn issue(gale: &TestGale, name: &str, number: u64, labels: &[&str]) {
    let mut i = support::github::FakeIssue::new(number, &format!("Issue {number}"));
    for l in labels {
        i = i.label(l);
    }
    gale.github.issue(&format!("acme/{name}"), i);
}

async fn capacity(gale: &TestGale, gib: u64, hold_wait_seconds: u64) {
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/settings",
            json!({
                "capacity_bytes": gib * GIB,
                "overhead_bytes": GIB,
                "prepare_reservation_bytes": 2 * GIB,
                "hold_wait_seconds": hold_wait_seconds,
                "retention_days": 30
            }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}

/// Polls and then runs one admission pass.
async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    pass(gale).await;
}

async fn pass(gale: &TestGale) {
    gale.app.state().admission.pass().await;
}

async fn post(gale: &TestGale, path: &str) -> Value {
    let res = gale.send_authed(request("POST", path)).await;
    assert_eq!(res.status(), StatusCode::ACCEPTED, "{path}");
    body_json(res).await
}

/// Every Run keeps going until `gate-<issue>-end` is removed.
fn hold_runs_open(gale: &TestGale) {
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
}

fn gate(gale: &TestGale, issue: u64) -> PathBuf {
    let path = gale.bin.join(format!("gate-{issue}-end"));
    std::fs::write(&path, "").unwrap();
    path
}

/// The live Runs, as `(consumer, issue)`.
async fn live(gale: &TestGale) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["live"] == true)
        .map(|r| {
            (
                r["consumer"].as_str().unwrap().to_owned(),
                r["issue"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

fn host(status: &Value) -> &Value {
    &status["hosts"][0]
}

/// `(consumer#issue, verdict)` for each candidate in walk order.
fn verdicts(status: &Value) -> Vec<(String, String)> {
    host(status)["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                format!("{}#{}", c["consumer"].as_str().unwrap(), c["issue"]),
                c["verdict"]["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn two_seven_gib_consumers_under_fourteen_gib_run_two_at_once_and_the_rest_explain_themselves()
 {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    ready(&gale, "web").await;
    capacity(&gale, 14, 600).await;
    hold_runs_open(&gale);
    for n in [1, 2] {
        gate(&gale, n);
        issue(&gale, "api", n, &[DISPATCH]);
        issue(&gale, "web", n, &[DISPATCH]);
    }

    poll_and_pass(&gale).await;

    // The oldest issue first; then neither has launched before, so the
    // Consumer name settles it.
    assert_eq!(
        live(&gale).await,
        [("api".into(), 1), ("web".into(), 1)],
        "at most two live (AC 3)"
    );
    let status = get(&gale, "/api/status").await;
    let h = host(&status);
    assert_eq!(h["used_bytes"], 14 * GIB);
    let split: Vec<(&str, u64)> = h["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["consumer"].as_str().unwrap(),
                r["footprint_bytes"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(split.len(), 2);
    assert!(split.iter().all(|(_, f)| *f == 7 * GIB), "{split:?}");
    assert_eq!(
        verdicts(&status),
        [
            ("api#1".into(), "launch".into()),
            ("web#1".into(), "launch".into()),
            ("api#2".into(), "capacity".into()),
            ("web#2".into(), "capacity".into()),
        ]
    );
    let third = &h["candidates"][2];
    assert_eq!(third["position"], 3);
    assert_eq!(third["kind"], "dispatch");
    assert_eq!(third["tier"], "normal");
    assert_eq!(third["footprint_bytes"], 7 * GIB);
    assert_eq!(
        third["verdict"]["sentence"],
        "Waits for Capacity: needs 7 GiB, 0 GiB free."
    );

    // The waiting row says so in words, with its position (US-6).
    let q = until(&gale, "/api/consumers/api/queue", "a verdict", |q| {
        q["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["number"] == 2 && i["verdict"] == "capacity")
    })
    .await;
    let row = q["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == 2)
        .unwrap();
    assert_eq!(row["status"], "eligible");
    assert_eq!(row["position"], 3);
    assert_eq!(
        row["reason"],
        "Waits for Capacity: needs 7 GiB, 0 GiB free."
    );
}

#[tokio::test]
async fn recover_launches_before_research_and_research_before_dispatch_whatever_the_tier() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    // Room for one Run at a time.
    capacity(&gale, 7, 600).await;
    hold_runs_open(&gale);
    let ends: Vec<PathBuf> = [1, 2, 3].map(|n| gate(&gale, n)).to_vec();
    issue(&gale, "api", 1, &[DISPATCH, "agent-priority-critical"]);
    issue(&gale, "api", 2, &["agent-research", "agent-priority-low"]);
    issue(&gale, "api", 3, &["agent-recover-trigger"]);

    poll_and_pass(&gale).await;
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        verdicts(&status),
        [
            ("api#3".into(), "launch".into()),
            ("api#2".into(), "capacity".into()),
            ("api#1".into(), "capacity".into()),
        ]
    );
    let tiers: Vec<&str> = host(&status)["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["tier"].as_str().unwrap())
        .collect();
    assert_eq!(tiers, ["normal", "low", "critical"]);

    // Each ending frees the Capacity the next one needs.
    for (n, next) in [(3, Some(2)), (2, Some(1)), (1, None)] {
        assert_eq!(live(&gale).await, [("api".into(), n)], "one at a time");
        std::fs::remove_file(&ends[n as usize - 1]).unwrap();
        until(&gale, "/api/status", "no live Runs", |s| {
            host(s)["runs"].as_array().unwrap().is_empty()
        })
        .await;
        pass(&gale).await;
        if let Some(next) = next {
            assert_eq!(live(&gale).await, [("api".into(), next)]);
        }
    }
    let launches: Vec<String> = log(&gale.bin)
        .lines()
        .filter_map(|l| l.strip_prefix("launch "))
        .map(|l| {
            let args: Vec<&str> = l.split(" -- ").nth(1).unwrap().split(' ').collect();
            format!("{} {}", args[0], args[1])
        })
        .collect();
    assert_eq!(
        launches,
        ["recover 3", "research 2", "dispatch 1"],
        "(AC 4)"
    );
}

#[tokio::test]
async fn the_front_candidate_past_the_hold_wait_holds_capacity_and_blocks_launches_behind_it() {
    let gale = TestGale::start().await;
    ready(&gale, "small").await;
    // 8g plus the overhead: a 9 GiB Footprint.
    ready_sized(&gale, "big", "8g").await;
    // A hold wait of 0: the front candidate holds as soon as it waits.
    capacity(&gale, 15, 0).await;
    hold_runs_open(&gale);
    let first = gate(&gale, 1);
    gate(&gale, 2);
    gate(&gale, 5);
    issue(&gale, "small", 1, &[DISPATCH]);
    poll_and_pass(&gale).await;
    assert_eq!(live(&gale).await, [("small".into(), 1)]);

    // 8 GiB free: big needs 9 and is first (its Consumer never launched);
    // small#2 would fit, but big holds what is free.
    issue(&gale, "big", 5, &[DISPATCH]);
    issue(&gale, "small", 2, &[DISPATCH]);
    poll_and_pass(&gale).await;
    assert_eq!(
        live(&gale).await,
        [("small".into(), 1)],
        "nothing past the hold"
    );
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        verdicts(&status),
        [
            ("big#5".into(), "held".into()),
            ("small#2".into(), "behind_hold".into()),
        ]
    );
    assert_eq!(
        host(&status)["held"],
        json!({"consumer": "big", "issue": 5, "bytes": 8 * GIB})
    );
    assert_eq!(host(&status)["used_bytes"], 15 * GIB);
    assert_eq!(
        host(&status)["candidates"][1]["verdict"]["sentence"],
        "Waits behind big#5, which holds Capacity."
    );

    // Once small#1 ends, big fits.
    std::fs::remove_file(first).unwrap();
    until(&gale, "/api/status", "small#1 ended", |s| {
        host(s)["runs"].as_array().unwrap().is_empty()
    })
    .await;
    pass(&gale).await;
    assert_eq!(live(&gale).await, [("big".into(), 5)]);
}

#[tokio::test]
async fn the_consumer_cap_limits_its_runs_and_says_so() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    capacity(&gale, 30, 600).await;
    hold_runs_open(&gale);
    let res = gale
        .send_authed(request_json(
            "PATCH",
            "/api/consumers/api",
            json!({"cap": 1}),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    for n in [1, 2] {
        gate(&gale, n);
        issue(&gale, "api", n, &[DISPATCH]);
    }
    poll_and_pass(&gale).await;
    assert_eq!(live(&gale).await, [("api".into(), 1)]);
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        host(&status)["candidates"][1]["verdict"]["sentence"],
        "Consumer cap 1/1."
    );
}

#[tokio::test]
async fn pausing_a_consumer_stops_its_launches_until_resume() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    capacity(&gale, 30, 600).await;
    hold_runs_open(&gale);
    gate(&gale, 1);
    issue(&gale, "api", 1, &[DISPATCH]);

    let c = post(&gale, "/api/consumers/api/pause").await;
    assert_eq!(c["paused"], true);
    assert_eq!(c["conditions"][0]["code"], "paused");
    poll_and_pass(&gale).await;
    assert!(live(&gale).await.is_empty());
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        host(&status)["candidates"][0]["verdict"],
        json!({"code": "consumer_paused", "sentence": "Consumer Paused."})
    );

    let c = post(&gale, "/api/consumers/api/resume").await;
    assert_eq!(c["paused"], false);
    pass(&gale).await;
    assert_eq!(live(&gale).await, [("api".into(), 1)]);

    let activity = get(&gale, "/api/activity?consumer=api").await;
    let whats: Vec<(&str, &str)> = activity["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["what"] == "pause" || a["what"] == "resume")
        .map(|a| (a["what"].as_str().unwrap(), a["actor"].as_str().unwrap()))
        .collect();
    assert_eq!(whats, [("resume", "operator"), ("pause", "operator")]);
}

#[tokio::test]
async fn pausing_all_of_gale_stops_every_launch_until_resume() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    capacity(&gale, 30, 600).await;
    hold_runs_open(&gale);
    gate(&gale, 1);
    issue(&gale, "api", 1, &[DISPATCH]);

    let status = post(&gale, "/api/pause").await;
    assert_eq!(status["paused"], true);
    poll_and_pass(&gale).await;
    assert!(live(&gale).await.is_empty());
    let status = get(&gale, "/api/status").await;
    assert_eq!(status["paused"], true);
    assert_eq!(
        host(&status)["candidates"][0]["verdict"],
        json!({"code": "gale_paused", "sentence": "gale is Paused."})
    );
    assert_eq!(
        until(&gale, "/api/consumers/api/queue", "the verdict", |q| {
            q["items"][0]["verdict"] == "gale_paused"
        })
        .await["items"][0]["reason"],
        "gale is Paused."
    );

    let status = post(&gale, "/api/resume").await;
    assert_eq!(status["paused"], false);
    pass(&gale).await;
    assert_eq!(live(&gale).await, [("api".into(), 1)]);

    let store = &gale.app.state().store;
    let whats: Vec<String> = actions::list(store, Scope::GaleWide, 50)
        .await
        .unwrap()
        .into_iter()
        .filter(|a| a.what == "pause" || a.what == "resume")
        .map(|a| a.what)
        .collect();
    assert_eq!(whats, ["resume", "pause"]);
}

/// A recover launch probes the Box image with the Host's runtime first
/// (R-SUP-6). Every TestGale puts a `podman` that answers every call in
/// its bin (searched before the machine's), so no test depends on the
/// podman, or the images, of the machine running it.
#[tokio::test]
async fn every_test_gale_answers_podman_itself() {
    let gale = TestGale::start().await;
    let out = std::process::Command::new(gale.bin.join("podman"))
        .args(["image", "exists", "localhost/agent:none"])
        .output()
        .expect("a podman in the test's bin");
    assert!(out.status.success());
}
