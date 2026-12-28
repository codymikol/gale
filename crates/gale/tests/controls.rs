//! Run controls (AC 3, AC 9; US-8, US-9; R-RUN-6, R-SUP-4, R-API-3,
//! R-ADM-5): Stop, Cancel, Force kill, Retry and Run next, each recorded
//! as an Action with the Operator as Actor.
//!
//! The fake spindrift traps SIGTERM the way spindrift's two-stage latch
//! does: the first is a drain, the second an abort, and both end in exit 7.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use gale::capacity::GIB;
use serde_json::{Value, json};
use support::nix::set_dispatch;
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

/// spindrift's signal latch: the first SIGTERM drains (the Box finishes and
/// settles, then exit 7), the second aborts (exit 7, nothing settled). Each
/// signal is logged to `<bin>/signals-<issue>`. `gate end` stands for the
/// Box's work.
const LATCH: &str = r#"
signals="$FAKE_BIN/signals-$FAKE_ISSUE"
terms=0
on_term() {
  terms=$((terms + 1))
  echo "TERM" >> "$signals"
  if [ "$terms" -ge 2 ]; then
    echo "Aborted on signal: reclaimed back to Dispatchable." >&2
    exit 7
  fi
}
trap on_term TERM
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-1"}'
while [ -e "$FAKE_BIN/gate-$FAKE_ISSUE-end" ] && [ "$terms" -eq 0 ]; do sleep 0.02; done
# Draining: the in-flight Box finishes and settles.
gate drain
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete","record_id":"rec-1"}'
if [ "$terms" -ge 1 ]; then exit 7; fi
exit 0
"#;

/// Ignores every SIGTERM (an abort that hangs), logging each.
const STUBBORN: &str = r#"
trap 'echo TERM >> "$FAKE_BIN/signals-$FAKE_ISSUE"' TERM
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-1"}'
while :; do sleep 0.02; done
"#;

async fn get(gale: &TestGale, path: &str) -> Value {
    body_json(gale.send_authed(request("GET", path)).await).await
}

async fn post(gale: &TestGale, path: &str) -> (StatusCode, Value) {
    let res = gale.send_authed(request("POST", path)).await;
    let status = res.status();
    (status, body_json(res).await)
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

async fn ready(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
    gale.git.consumer_repo(&repo);
    added(gale, name).await;
}

/// Adds the Consumer whose repo already exists on the git host and waits for Prepare.
async fn added(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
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

fn issue(gale: &TestGale, number: u64, labels: &[&str]) {
    let mut i = support::github::FakeIssue::new(number, &format!("Issue {number}"));
    for l in labels {
        i = i.label(l);
    }
    gale.github.issue("acme/api", i);
}

async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
}

/// Waits for the Run of `issue` to satisfy `done`.
async fn until_run(
    gale: &TestGale,
    issue: u64,
    what: &str,
    done: impl Fn(&Value) -> bool,
) -> Value {
    let page = until(gale, "/api/runs", what, |page| {
        page["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == issue && done(r))
    })
    .await;
    page["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["issue"] == issue && done(r))
        .unwrap()
        .clone()
}

fn gate(gale: &TestGale, issue: u64, name: &str) -> PathBuf {
    let path = gale.bin.join(format!("gate-{issue}-{name}"));
    std::fs::write(&path, "").unwrap();
    path
}

fn signals(bin: &Path, issue: u64) -> usize {
    std::fs::read_to_string(bin.join(format!("signals-{issue}")))
        .unwrap_or_default()
        .lines()
        .count()
}

async fn until_signals(bin: &Path, issue: u64, n: usize) {
    for _ in 0..400 {
        if signals(bin, issue) >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("#{issue} never got {n} signals: {}", signals(bin, issue));
}

fn controls(run: &Value) -> Vec<String> {
    run["controls"]
        .as_array()
        .unwrap_or_else(|| panic!("no controls: {run:#}"))
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect()
}

/// The issue's Actions, `(what, actor)`, oldest first.
async fn timeline(gale: &TestGale, issue: u64) -> Vec<(String, String)> {
    let acts = get(gale, &format!("/api/activity?issue=api/{issue}")).await;
    let mut out: Vec<(String, String)> = acts["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["what"].as_str().unwrap().to_owned(),
                a["actor"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.reverse();
    out
}

/// A gale with a running Run of #`n` under `script`.
async fn running(script: &str, n: u64) -> (TestGale, String) {
    running_tuned(script, n, |_, _| {}).await
}

async fn running_tuned(
    script: &str,
    n: u64,
    tune: impl FnOnce(&Path, &mut gale::app::Options),
) -> (TestGale, String) {
    let gale = TestGale::start_tuned(tune).await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, script);
    gate(&gale, n, "end");
    issue(&gale, n, &[DISPATCH]);
    poll_and_pass(&gale).await;
    let run = until_run(&gale, n, "running", |r| r["state"] == "running").await;
    assert_eq!(controls(&run), ["stop", "cancel"]);
    (gale, run["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn stop_sends_one_sigterm_and_the_run_drains_and_settles() {
    let (gale, id) = running(LATCH, 7).await;
    let drain = gate(&gale, 7, "drain");

    let (status, run) = post(&gale, &format!("/api/runs/{id}/stop")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{run:#}");
    assert_eq!(run["id"], id.as_str());
    assert_eq!(run["state"], "running");
    assert_eq!(run["overlay"], "stopping");
    assert_eq!(run["status"], "stopping");
    assert_eq!(run["live"], true);
    assert_eq!(controls(&run), ["cancel"]);
    until_signals(&gale.bin, 7, 1).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(q["items"][0]["status"], "stopping");

    // Stopping twice would be an abort: refused.
    let (status, err) = post(&gale, &format!("/api/runs/{id}/stop")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "already_signalled");

    std::fs::remove_file(drain).unwrap();
    let run = until_run(&gale, 7, "settled", |r| r["live"] == false).await;
    assert_eq!(run["state"], "settled");
    assert_eq!(run["outcome"], "complete");
    assert_eq!(run["exit_code"], 7);
    assert!(run["overlay"].is_null(), "{run:#}");
    assert_eq!(signals(&gale.bin, 7), 1);
    assert_eq!(
        timeline(&gale, 7).await,
        [
            ("launch".to_owned(), "gale".to_owned()),
            ("stop".to_owned(), "operator".to_owned())
        ]
    );

    // An ended Run takes no signal.
    let (status, err) = post(&gale, &format!("/api/runs/{id}/stop")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_running");
    let (status, _) = post(&gale, "/api/runs/01NOSUCHRUN0000000000000000/stop").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cancel_sends_two_sigterms_and_the_issue_returns_to_the_queue() {
    let (gale, id) = running(LATCH, 8).await;
    // Draining would take a long time.
    gate(&gale, 8, "drain");

    let (status, run) = post(&gale, &format!("/api/runs/{id}/cancel")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{run:#}");
    assert_eq!(run["overlay"], "cancelling");
    assert_eq!(run["status"], "cancelling");
    // Force kill waits for the Cancel timeout.
    assert!(controls(&run).is_empty(), "{run:#}");
    let run = until_run(&gale, 8, "cancelled", |r| r["live"] == false).await;
    assert_eq!(run["state"], "cancelled", "{run:#}");
    assert_eq!(run["status"], "cancelled");
    assert_eq!(run["exit_code"], 7);
    assert!(run["outcome"].is_null());
    assert_eq!(signals(&gale.bin, 8), 2);
    assert_eq!(
        timeline(&gale, 8).await,
        [
            ("launch".to_owned(), "gale".to_owned()),
            ("cancel".to_owned(), "operator".to_owned())
        ]
    );
    // spindrift released it back to the dispatch label.
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(q["items"][0]["number"], 8);
    assert_eq!(q["items"][0]["status"], "eligible");
    assert!(q["items"][0]["run"].is_null());
}

#[tokio::test]
async fn cancel_after_stop_sends_the_second_sigterm() {
    let (gale, id) = running(LATCH, 6).await;
    gate(&gale, 6, "drain");
    let (status, _) = post(&gale, &format!("/api/runs/{id}/stop")).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    until_signals(&gale.bin, 6, 1).await;

    let (status, run) = post(&gale, &format!("/api/runs/{id}/cancel")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{run:#}");
    let run = until_run(&gale, 6, "cancelled", |r| r["live"] == false).await;
    assert_eq!(run["state"], "cancelled", "{run:#}");
    assert_eq!(signals(&gale.bin, 6), 2);
    let (status, err) = post(&gale, &format!("/api/runs/{id}/cancel")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_running");
}

#[tokio::test]
async fn force_kill_appears_only_after_the_cancel_timeout_and_removes_the_box() {
    let (gale, id) = running_tuned(STUBBORN, 9, |bin, o| {
        fake_container_cli(bin, "podman");
        o.controls.cancel_timeout = Duration::from_millis(800);
        o.controls.signal_gap = Duration::from_millis(50);
    })
    .await;
    let (status, err) = post(&gale, &format!("/api/runs/{id}/force-kill")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_cancelling");

    let (status, run) = post(&gale, &format!("/api/runs/{id}/cancel")).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(controls(&run).is_empty(), "{run:#}");
    let (status, err) = post(&gale, &format!("/api/runs/{id}/force-kill")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "too_soon");
    assert_eq!(container_log(&gale.bin), "");

    let run = until_run(&gale, 9, "Force kill offered", |r| {
        r["controls"] == json!(["force_kill"])
    })
    .await;
    assert_eq!(run["status"], "cancelling");
    let (status, run) = post(&gale, &format!("/api/runs/{id}/force-kill")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run:#}");

    let run = until_run(&gale, 9, "ended", |r| r["live"] == false).await;
    // spindrift had claimed it and never released it.
    assert_eq!(run["state"], "lost", "{run:#}");
    assert!(
        run["reason"].as_str().unwrap().contains("force-killed"),
        "{run:#}"
    );
    let clone = gale.app.data_dir().repos_dir().join("api");
    let removal = format!("podman rm -f {}", box_name(&clone, 9));
    let containers = container_log(&gale.bin);
    assert!(containers.contains(&removal), "{containers}");
    assert_eq!(
        timeline(&gale, 9).await,
        [
            ("launch".to_owned(), "gale".to_owned()),
            ("cancel".to_owned(), "operator".to_owned()),
            ("force_kill".to_owned(), "operator".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_pid_that_is_not_the_runs_own_is_never_signalled() {
    let (gale, id) = running(LATCH, 10).await;
    let rid = id.clone();
    let gale = gale
        .restart_after(async move |root| {
            let db = rusqlite::Connection::open(root.join("gale.db")).unwrap();
            db.execute(
                "UPDATE runs SET pid_start = 'another process' WHERE id = ?1",
                [rid],
            )
            .unwrap();
        })
        .await;

    let (status, err) = post(&gale, &format!("/api/runs/{id}/stop")).await;

    assert_eq!(status, StatusCode::CONFLICT, "{err:#}");
    assert_eq!(err["error"]["code"], "pid_mismatch");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(signals(&gale.bin, 10), 0);
    let run = get(&gale, &format!("/api/runs/{id}")).await;
    assert_eq!(run["status"], "running");
    assert!(timeline(&gale, 10).await.iter().all(|(w, _)| w != "stop"));
    std::fs::remove_file(gale.bin.join("gate-10-end")).unwrap();
}

#[tokio::test]
async fn an_overlay_survives_a_restart() {
    let (gale, id) = running(LATCH, 11).await;
    let drain = gate(&gale, 11, "drain");
    let (status, _) = post(&gale, &format!("/api/runs/{id}/stop")).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let gale = gale.restart().await;

    let run = get(&gale, &format!("/api/runs/{id}")).await;
    assert_eq!(run["status"], "stopping", "{run:#}");
    assert_eq!(controls(&run), ["cancel"]);
    // A second Stop would be spindrift's abort.
    let (status, _) = post(&gale, &format!("/api/runs/{id}/stop")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    std::fs::remove_file(drain).unwrap();
    let run = until_run(&gale, 11, "settled", |r| r["live"] == false).await;
    assert_eq!(run["outcome"], "complete");
    assert_eq!(signals(&gale.bin, 11), 1);
}

/// Fails #`n`'s Box and waits for its Run to settle; the Run's id.
async fn ended_with(gale: &TestGale, n: u64, script: &str) -> Value {
    set_dispatch(&gale.bin, script);
    issue(gale, n, &[DISPATCH]);
    poll_and_pass(gale).await;
    until_run(gale, n, "ended", |r| r["live"] == false).await
}

/// Waits for `count` Runs of issue `n` to have ended.
async fn until_ended_runs(gale: &TestGale, n: u64, count: usize) {
    until(gale, "/api/runs", "the Runs ended", |page| {
        page["runs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["issue"] == n && r["live"] == false)
            .count()
            == count
    })
    .await;
}

async fn until_labels(gale: &TestGale, n: u64, want: &[&str]) {
    for _ in 0..400 {
        let mut labels = gale.github.labels_of("acme/api", n);
        labels.sort();
        if labels == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "#{n}'s labels never became {want:?}: {:?}",
        gale.github.labels_of("acme/api", n)
    );
}

const FAILS: &str = r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-1"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"tests failed","record_id":"rec-1"}'
exit 0
"#;

#[tokio::test]
async fn retry_relabels_a_failed_issue_to_the_queues_eligible_label() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    let run = ended_with(&gale, 14, FAILS).await;
    assert_eq!(run["status"], "failed");
    assert_eq!(controls(&run), ["retry"]);
    // spindrift labelled it failed.
    issue(&gale, 14, &["agent-failed", "bug"]);
    let id = run["id"].as_str().unwrap();

    let (status, body) = post(&gale, &format!("/api/runs/{id}/retry")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    assert_eq!(body["id"], id);
    until_labels(&gale, 14, &[DISPATCH, "bug"]).await;
    assert_eq!(
        timeline(&gale, 14).await,
        [
            ("launch".to_owned(), "gale".to_owned()),
            ("retry".to_owned(), "operator".to_owned())
        ]
    );
    // The next poll queues it.
    let q = until(&gale, "/api/consumers/api/queue", "#14 queued", |q| {
        q["items"][0]["status"] == "eligible"
    })
    .await;
    assert_eq!(q["items"][0]["number"], 14);
}

#[tokio::test]
async fn retry_relabels_a_startup_failed_issue() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    let broken = "echo \"error: flake does not provide attribute 'apps.x86_64-linux.default'\" >&2\nexit 1\n";
    let run = ended_with(&gale, 15, broken).await;
    assert_eq!(run["status"], "startup_failed");
    until_labels(&gale, 15, &["agent-startup-failed"]).await;
    let id = run["id"].as_str().unwrap();

    let (status, body) = post(&gale, &format!("/api/runs/{id}/retry")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    until_labels(&gale, 15, &[DISPATCH]).await;
}

#[tokio::test]
async fn only_a_failed_ambiguous_or_startup_failed_run_can_be_retried() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    let done = "report '{\"event\":\"box\",\"issue\":\"'$FAKE_ISSUE'\",\"phase\":\"initial\"}'\nreport '{\"event\":\"settled\",\"issue\":\"'$FAKE_ISSUE'\",\"state\":\"complete\"}'\nexit 0\n";
    let run = ended_with(&gale, 16, done).await;
    assert_eq!(run["status"], "complete");
    assert!(controls(&run).is_empty());
    let id = run["id"].as_str().unwrap();

    let (status, err) = post(&gale, &format!("/api/runs/{id}/retry")).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_retryable");
    assert_eq!(gale.github.labels_of("acme/api", 16), [DISPATCH]);
}

async fn capacity(gale: &TestGale, gib: u64) {
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/settings",
            json!({
                "capacity_bytes": gib * GIB,
                "overhead_bytes": GIB,
                "prepare_reservation_bytes": 2 * GIB,
                "hold_wait_seconds": 600,
                "retention_days": 30
            }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}

async fn run_next(gale: &TestGale, consumer: &str, n: u64) -> (StatusCode, Value) {
    let res = gale
        .send_authed(request_json(
            "POST",
            &format!("/api/consumers/{consumer}/run-next"),
            json!({ "issue": n }),
        ))
        .await;
    let status = res.status();
    (status, body_json(res).await)
}

fn item(queue: &Value, n: u64) -> Value {
    queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == n)
        .unwrap_or_else(|| panic!("no #{n}: {queue:#}"))
        .clone()
}

const HOLD_OPEN: &str = r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#;

#[tokio::test]
async fn run_next_moves_an_item_to_the_front_and_holds_capacity_for_it() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    // One 7 GiB Run fits.
    capacity(&gale, 10).await;
    set_dispatch(&gale.bin, HOLD_OPEN);
    let first = gate(&gale, 20, "end");
    gate(&gale, 22, "end");
    issue(&gale, 20, &[DISPATCH]);
    poll_and_pass(&gale).await;
    until_run(&gale, 20, "running", |r| r["state"] == "running").await;
    issue(&gale, 21, &[DISPATCH]);
    issue(&gale, 22, &[DISPATCH]);
    poll_and_pass(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 21)["position"], 1);
    assert_eq!(item(&q, 22)["position"], 2);

    let (status, body) = run_next(&gale, "api", 22).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    gale.app.state().admission.pass().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 22)["position"], 1);
    assert_eq!(item(&q, 22)["verdict"], "held");
    assert_eq!(item(&q, 21)["verdict"], "behind_hold");
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        status["hosts"][0]["held"],
        json!({"consumer": "api", "issue": 22, "bytes": 3 * GIB})
    );

    // Once #20 ends, #22 goes first, launched for the Operator.
    std::fs::remove_file(first).unwrap();
    until_run(&gale, 20, "ended", |r| r["live"] == false).await;
    gale.app.state().admission.pass().await;
    let run = until_run(&gale, 22, "launched", |r| r["live"] == true).await;
    assert_eq!(run["actor"], "operator");
    let live: Vec<Value> = get(&gale, "/api/runs?state=running").await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(live.iter().all(|r| r["issue"] != 21), "{live:#?}");
    let whats: Vec<(String, String)> = timeline(&gale, 22).await;
    assert_eq!(
        whats,
        [
            ("run_next".to_owned(), "operator".to_owned()),
            ("launch".to_owned(), "operator".to_owned())
        ]
    );
    std::fs::remove_file(gale.bin.join("gate-22-end")).unwrap();
}

#[tokio::test]
async fn run_next_overrides_a_consumer_pause() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, HOLD_OPEN);
    gate(&gale, 30, "end");
    issue(&gale, 30, &[DISPATCH]);
    issue(&gale, 31, &[DISPATCH]);
    let (status, _) = post(&gale, "/api/consumers/api/pause").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    poll_and_pass(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 30)["verdict"], "consumer_paused");

    let (status, _) = run_next(&gale, "api", 30).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    gale.app.state().admission.pass().await;

    let run = until_run(&gale, 30, "launched", |r| r["live"] == true).await;
    assert_eq!(run["actor"], "operator");
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["verdict"], "consumer_paused");
    std::fs::remove_file(gale.bin.join("gate-30-end")).unwrap();
}

#[tokio::test]
async fn run_next_is_only_for_an_eligible_item() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, HOLD_OPEN);
    gate(&gale, 40, "end");
    issue(&gale, 40, &[DISPATCH]);
    poll_and_pass(&gale).await;
    until_run(&gale, 40, "running", |r| r["state"] == "running").await;

    let (status, err) = run_next(&gale, "api", 40).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_eligible");
    let (status, err) = run_next(&gale, "api", 41).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_eligible");
    let (status, _) = run_next(&gale, "nope", 40).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers/api/run-next",
            json!({ "issue": "x" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    std::fs::remove_file(gale.bin.join("gate-40-end")).unwrap();
}

/// R-API-3's body is `{issue, kind}`; Run next on a Touch-gated item is
/// taken (it goes first once the gate clears, R-RUN-6: Run next never
/// overrides the touch gate, but the item is still an eligible one).
#[tokio::test]
async fn run_next_takes_a_kind_and_a_touch_gated_item() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, HOLD_OPEN);
    gate(&gale, 50, "end");
    let touching = |n: u64| {
        support::github::FakeIssue::new(n, &format!("Issue {n}"))
            .label(DISPATCH)
            .body("## Touches\n- src/**\n")
    };
    gale.github.issue("acme/api", touching(50));
    poll_and_pass(&gale).await;
    until_run(&gale, 50, "running", |r| r["state"] == "running").await;
    gale.github.issue("acme/api", touching(51));
    issue(&gale, 52, &[DISPATCH]);
    poll_and_pass(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 51)["status"], "touch_gated", "{q:#}");

    let post_next = async |body: Value| {
        let res = gale
            .send_authed(request_json("POST", "/api/consumers/api/run-next", body))
            .await;
        let status = res.status();
        (status, body_json(res).await)
    };
    let (status, body) = post_next(json!({ "issue": 51, "kind": "dispatch" })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    gale.app.state().admission.pass().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 51)["position"], 1, "{q:#}");
    assert_eq!(item(&q, 51)["verdict"], "touch_gated", "{q:#}");

    // A kind the item is not in is refused; an unknown one is a bad body.
    let (status, err) = post_next(json!({ "issue": 52, "kind": "research" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err:#}");
    assert_eq!(err["error"]["code"], "not_eligible");
    let (status, _) = post_next(json!({ "issue": 52, "kind": "sideways" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    std::fs::remove_file(gale.bin.join("gate-50-end")).unwrap();
}

/// A fake container CLI that logs `<name> <args>` to `<bin>/containers.log`.
fn fake_container_cli(bin: &Path, name: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> \"$(dirname \"$0\")/containers.log\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn container_log(bin: &Path) -> String {
    std::fs::read_to_string(bin.join("containers.log")).unwrap_or_default()
}

/// spindrift's Box name for issue `n` of a launcher started in `cwd`.
fn box_name(cwd: &Path, n: u64) -> String {
    use sha2::{Digest, Sha256};
    let real = std::fs::canonicalize(cwd).unwrap();
    let hash = hex::encode(Sha256::digest(real.as_os_str().as_encoded_bytes()));
    format!("agent-{}-issue-{n}", &hash[..12])
}

#[tokio::test]
async fn an_ended_runs_issue_closed_on_the_forge_is_flagged_closed() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    ended_with(&gale, 31, FAILS).await;

    // Open and unlisted: the ended Run's row shows, not closed.
    issue(&gale, 31, &[]);
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_ne!(item(&q, 31)["closed"], true, "{q:#}");

    gale.github.issue(
        "acme/api",
        support::github::FakeIssue::new(31, "Issue 31").closed(),
    );
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["closed"], true, "{q:#}");
}

#[tokio::test]
async fn a_reopened_issue_is_no_longer_flagged_closed() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    ended_with(&gale, 31, FAILS).await;
    gale.github.issue(
        "acme/api",
        support::github::FakeIssue::new(31, "Issue 31").closed(),
    );
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["closed"], true, "{q:#}");

    // Reopened and listed again: the poll's unlisted set is empty. The
    // polled row is never flagged, so end another Run to show the Run's row
    // before the next poll.
    issue(&gale, 31, &[DISPATCH]);
    poll_and_pass(&gale).await;
    until_ended_runs(&gale, 31, 2).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["status"], "failed", "{q:#}");
    assert_ne!(item(&q, 31)["closed"], true, "{q:#}");
}

#[tokio::test]
async fn a_listed_issue_is_unflagged_even_when_resolving_fails() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    for n in [31, 40] {
        ended_with(&gale, n, FAILS).await;
        gale.github.issue(
            "acme/api",
            support::github::FakeIssue::new(n, &format!("Issue {n}")).closed(),
        );
    }
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["closed"], true, "{q:#}");

    issue(&gale, 31, &[DISPATCH]);
    gale.github.fail_refs(true);
    poll_and_pass(&gale).await;
    until_ended_runs(&gale, 31, 2).await;

    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["status"], "failed", "{q:#}");
    assert_ne!(item(&q, 31)["closed"], true, "{q:#}");
    assert_eq!(item(&q, 40)["closed"], true, "{q:#}");
}

#[tokio::test]
async fn an_open_issue_without_a_queue_row_is_unflagged_even_when_resolving_fails() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    for n in [31, 40] {
        ended_with(&gale, n, FAILS).await;
        gale.github.issue(
            "acme/api",
            support::github::FakeIssue::new(n, &format!("Issue {n}")).closed(),
        );
    }
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["closed"], true, "{q:#}");

    // No trace says why it failed, so the poll reads it but queues nothing.
    issue(&gale, 31, &["agent-failed"]);
    gale.github.fail_refs(true);
    gale.app.state().poller.poll_now().await;

    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_ne!(item(&q, 31)["closed"], true, "{q:#}");
    assert_eq!(item(&q, 40)["closed"], true, "{q:#}");
}

#[tokio::test]
async fn an_off_route_issue_is_unflagged_even_when_resolving_fails() {
    let gale = TestGale::start().await;
    let mut doc: Value =
        serde_json::from_str(&support::nix::Spindrift::default().run_input.unwrap()).unwrap();
    doc["settings"]["ISSUE_ROUTE"] = "label=team-b".into();
    let spindrift = support::nix::Spindrift {
        run_input: Some(doc.to_string()),
        ..support::nix::Spindrift::default()
    };
    gale.git.spindrift_repo("acme/api", &spindrift);
    added(&gale, "api").await;
    set_dispatch(&gale.bin, FAILS);
    for n in [31, 40] {
        issue(&gale, n, &[DISPATCH, "team-b"]);
        poll_and_pass(&gale).await;
        until_run(&gale, n, "ended", |r| r["live"] == false).await;
        gale.github.issue(
            "acme/api",
            support::github::FakeIssue::new(n, &format!("Issue {n}")).closed(),
        );
    }
    gale.app.state().poller.poll_now().await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(item(&q, 31)["closed"], true, "{q:#}");

    // Reopened off the route, so the poll reads it but queues nothing.
    issue(&gale, 31, &[DISPATCH]);
    gale.github.fail_refs(true);
    gale.app.state().poller.poll_now().await;

    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_ne!(item(&q, 31)["closed"], true, "{q:#}");
    assert_eq!(item(&q, 40)["closed"], true, "{q:#}");
}
