//! Launching and supervising dispatch Runs (US-7; R-SUP-1 to R-SUP-3,
//! R-RUN-3, R-ADM-1, R-ADM-6, R-CON-7), against a fake `nix` whose
//! `dispatch` writes to the real fd-3 pipe the wrapper sets up.
//!
//! The fake's report lines have spindrift `v0.39.1`'s shape
//! (`tests/report.rs` pins them), and a failure's reason is read from a
//! Dispatch Record store with spindrift's `records` table (R-SPN-2).
mod support;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use gale::capacity::GIB;
use serde_json::{Value, json};
use support::github::{FakeIssue, TOKEN};
use support::nix::{log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

/// The dispatch label the fake Consumer flake configures.
const DISPATCH: &str = "agent-ready";

/// A gale that admits on its own after polls and Run endings.
async fn launching() -> TestGale {
    TestGale::start_tuned(|_, options| options.admit = true).await
}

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

/// Adds `acme/<name>` and waits for its Prepared revision; returns its sha.
async fn ready(gale: &TestGale, name: &str) -> String {
    let repo = format!("acme/{name}");
    gale.forge.consumer_repo(&repo);
    gale.github.repo(&repo);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let c = until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await;
    c["prepared"]["sha"].as_str().unwrap().to_owned()
}

fn eligible(gale: &TestGale, name: &str, number: u64) {
    gale.github.issue(
        &format!("acme/{name}"),
        FakeIssue::new(number, &format!("Issue {number}")).label(DISPATCH),
    );
}

async fn poll(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
}

async fn runs(gale: &TestGale) -> Vec<Value> {
    get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .clone()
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

fn open(path: &PathBuf) {
    std::fs::remove_file(path).unwrap();
}

fn run_dir(gale: &TestGale, id: &str) -> PathBuf {
    gale.app.data_dir().runs_dir().join(id)
}

fn clone_dir(gale: &TestGale, name: &str) -> PathBuf {
    gale.app.data_dir().repos_dir().join(name)
}

/// Reports a Box, CI and a settle, each behind a gate.
const STEPS: &str = r#"
gate box
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'.log","record_id":"rec-1"}'
gate ci
report '{"event":"ci_wait","issue":"'$FAKE_ISSUE'","pr_url":"https://github.com/acme/api/pull/40"}'
gate settle
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete","record_id":"rec-1","pr_url":"https://github.com/acme/api/pull/40"}'
echo "all done"
exit 0
"#;

#[tokio::test]
async fn an_eligible_issue_launches_and_its_run_moves_from_starting_to_settled() {
    let gale = launching().await;
    let sha = ready(&gale, "api").await;
    set_dispatch(&gale.bin, STEPS);
    let gates = ["box", "ci", "settle"].map(|g| gate(&gale, 12, g));
    eligible(&gale, "api", 12);

    poll(&gale).await;

    let run = until_run(&gale, 12, "a starting Run", |r| r["state"] == "starting").await;
    let id = run["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 26, "a ULID: {id}");
    assert_eq!(run["consumer"], "api");
    assert_eq!(run["kind"], "dispatch");
    assert_eq!(run["title"], "Issue 12");
    assert_eq!(run["sha"], sha.as_str());
    assert_eq!(run["host"], "local");
    assert_eq!(run["actor"], "gale");
    assert_eq!(run["live"], true);
    // The fake flake's 6g limit plus the 1 GiB per-Run overhead.
    assert_eq!(run["footprint_bytes"], 7 * GIB);
    // The row shows the live Run (R-WEB-3).
    let q = get(&gale, "/api/consumers/api/queue").await;
    let item = &q["items"][0];
    assert_eq!(item["number"], 12);
    assert_eq!(item["status"], "starting");
    assert_eq!(item["run"], id.as_str());

    open(&gates[0]);
    let run = until_run(&gale, 12, "running", |r| r["state"] == "running").await;
    assert_eq!(run["phase"], "initial");
    assert_eq!(run["record_id"], "rec-1");
    open(&gates[1]);
    let run = until_run(&gale, 12, "gating", |r| r["state"] == "gating").await;
    assert_eq!(run["pr_url"], "https://github.com/acme/api/pull/40");
    assert_eq!(
        get(&gale, "/api/consumers/api/queue").await["items"][0]["status"],
        "gating"
    );
    open(&gates[2]);
    let run = until_run(&gale, 12, "settled", |r| r["state"] == "settled").await;
    assert_eq!(run["outcome"], "complete");
    assert_eq!(run["status"], "complete");
    assert_eq!(run["live"], false);
    assert_eq!(run["exit_code"], 0);
    assert!(run["ended_at"].is_string());
    assert_eq!(get(&gale, &format!("/api/runs/{id}")).await, run);

    // The Run directory (R-STO-2).
    let dir = run_dir(&gale, &id);
    for file in ["report.jsonl", "exit_code", "stdout.log", "stderr.log"] {
        assert!(dir.join(file).is_file(), "no {file} in {dir:?}");
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("exit_code"))
            .unwrap()
            .trim(),
        "0"
    );
    assert!(
        std::fs::read_to_string(dir.join("stdout.log"))
            .unwrap()
            .contains("all done")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("report.jsonl"))
            .unwrap()
            .lines()
            .count(),
        3
    );

    // The launch (R-SUP-1, R-PRE-2): pinned to the Prepared revision, from
    // the Clone root, fd 3 a real pipe, the Forge credential in the env, no
    // knob and no `_CMD`.
    let clone = clone_dir(&gale, "api");
    let nix = log(&gale.bin);
    let expected = format!(
        "run git+file://{}?rev={sha}&allRefs=1# -- dispatch 12 --max-jobs 1 --max-parallel 1 \
         --no-build --yes --memory-limit 6g",
        clone.display()
    );
    assert!(nix.contains(&expected), "{nix}");
    let env = format!(
        "launch-env 12 cwd={} fd3=pipe report_fd=3 gh_token=set max_parallel=unset gh_token_cmd=unset",
        clone.display()
    );
    assert!(nix.contains(&env), "{nix}");

    // Launching is gale's Action.
    let acts = get(&gale, "/api/activity?issue=api/12").await;
    let launch = acts["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["what"] == "launch")
        .expect("a launch Action");
    assert_eq!(launch["actor"], "gale");
    assert_eq!(launch["run"], id.as_str());

    // The snapshots went out on the state stream.
    let (backlog, _rx) = gale.app.state().events.subscribe(None);
    let streamed = backlog
        .iter()
        .filter_map(|i| match i {
            gale::events::Item::Event(e) => Some(e),
            gale::events::Item::Reset => None,
        })
        .find(|e| e.kind.as_str() == "run" && e.key == id)
        .expect("a run snapshot");
    let streamed: Value = serde_json::from_str(&streamed.data).unwrap();
    assert_eq!(streamed, run);

    gale.assert_never_leaked(&[TOKEN]).await;
}

#[tokio::test]
async fn at_most_the_runs_capacity_holds_are_live_at_once() {
    let gale = launching().await;
    ready(&gale, "api").await;
    // Room for two 7 GiB Footprints (AC 3).
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/settings",
            json!({
                "capacity_bytes": 14 * GIB,
                "overhead_bytes": GIB,
                "prepare_reservation_bytes": 2 * GIB,
                "hold_wait_seconds": 600,
                "retention_days": 30
            }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    let ends: Vec<PathBuf> = (1..=3).map(|n| gate(&gale, n, "end")).collect();
    for n in 1..=3 {
        eligible(&gale, "api", n);
    }

    poll(&gale).await;

    until(&gale, "/api/runs", "two live Runs", |p| {
        p["runs"].as_array().unwrap().len() == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let live = runs(&gale).await;
    assert_eq!(live.len(), 2, "never a third: {live:#?}");
    let mut issues: Vec<u64> = live.iter().map(|r| r["issue"].as_u64().unwrap()).collect();
    issues.sort();
    assert_eq!(issues, [1, 2], "a stable order");
    let status = get(&gale, "/api/status").await;
    let host = &status["hosts"][0];
    assert_eq!(host["used_bytes"], 14 * GIB);
    assert_eq!(host["runs"].as_array().unwrap().len(), 2);
    assert_eq!(host["runs"][0]["footprint_bytes"], 7 * GIB);

    // A Run ending frees its Footprint, and that pass launches the third.
    open(&ends[0]);
    until_run(&gale, 1, "settled", |r| r["status"] == "complete").await;
    until_run(&gale, 3, "a launch", |r| r["live"] == true).await;
    let live = get(&gale, "/api/status").await["hosts"][0]["runs"].clone();
    assert_eq!(live.as_array().unwrap().len(), 2, "{live:#}");
    for gate in &ends[1..] {
        open(gate);
    }
    until(&gale, "/api/status", "no live Runs", |s| {
        s["hosts"][0]["runs"].as_array().unwrap().is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_issue_spindrift_will_not_take_is_declined_and_waits_for_the_next_poll() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        "echo \"no issues to dispatch after eviction\"\nexit 0\n",
    );
    eligible(&gale, "api", 5);

    poll(&gale).await;

    let run = until_run(&gale, 5, "declined", |r| r["state"] == "declined").await;
    assert_eq!(run["status"], "declined");
    assert_eq!(run["live"], false);
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("#5"), "{reason}");
    assert!(reason.contains("after eviction"), "{reason}");
    // The ending's pass does not launch it again off the same poll.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&gale).await.len(), 1);
    // A new poll that still lists it may.
    poll(&gale).await;
    until(&gale, "/api/runs", "a second Run", |p| {
        p["runs"].as_array().unwrap().len() == 2
    })
    .await;
}

#[tokio::test]
async fn a_failed_outcome_takes_its_reason_from_the_dispatch_record() {
    let gale = launching().await;
    ready(&gale, "api").await;
    // spindrift's Dispatch Record store (`internal/dispatchrecord`), with
    // the column gale reads.
    let spindrift_dir = clone_dir(&gale, "api").join(".spindrift");
    std::fs::create_dir_all(&spindrift_dir).unwrap();
    let db = rusqlite::Connection::open(spindrift_dir.join("dispatch-records.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE records (record_id TEXT PRIMARY KEY, claim_time INTEGER, \
         reason TEXT NOT NULL DEFAULT ''); \
         INSERT INTO records (record_id, reason) VALUES ('rec-9', 'ci-red-after-fixes');",
    )
    .unwrap();
    drop(db);
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-'$FAKE_ISSUE'"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"CI stayed red","record_id":"rec-'$FAKE_ISSUE'"}'
exit 0
"#,
    );
    eligible(&gale, "api", 9);
    eligible(&gale, "api", 10);

    poll(&gale).await;

    let nine = until_run(&gale, 9, "settled", |r| r["state"] == "settled").await;
    assert_eq!(nine["outcome"], "failed");
    assert_eq!(nine["status"], "failed");
    assert_eq!(nine["reason"], "ci-red-after-fixes");
    // No Dispatch Record for it: the settled note stands.
    let ten = until_run(&gale, 10, "settled", |r| r["state"] == "settled").await;
    assert_eq!(ten["reason"], "CI stayed red");
}

/// Rows are issues (R-WEB-3): an issue whose latest Run ended and that no
/// Queue list holds any more shows that Run's status, so failed and lost
/// issues are under Needs attention (with their controls) and complete
/// ones under Done, also after a restart. An issue the poll lists again
/// shows as polled: labels win.
#[tokio::test]
async fn an_issue_whose_run_ended_is_a_row_with_the_runs_status() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
if [ "$FAKE_ISSUE" = 7 ]; then
  report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"CI stayed red"}'
else
  report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
fi
exit 0
"#,
    );
    eligible(&gale, "api", 7);
    eligible(&gale, "api", 8);
    poll(&gale).await;
    let failed = until_run(&gale, 7, "settled", |r| r["live"] == false).await;
    until_run(&gale, 8, "settled", |r| r["live"] == false).await;
    // spindrift moved them off the dispatch label.
    gale.github.issue(
        "acme/api",
        FakeIssue::new(7, "Issue 7").label("agent-failed"),
    );
    gale.github
        .issue("acme/api", FakeIssue::new(8, "Issue 8").closed());
    poll(&gale).await;

    let rows = |q: &Value| -> Vec<(u64, String)> {
        q["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["number"].as_u64().unwrap(),
                    i["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(
        rows(&q),
        [(7, "failed".to_owned()), (8, "complete".to_owned())],
        "{q:#}"
    );
    let seven = &q["items"][0];
    assert_eq!(seven["run"], failed["id"]);
    assert_eq!(seven["reason"], "CI stayed red");
    assert_eq!(seven["controls"], json!(["retry"]));

    let gale = gale.restart().await;
    poll(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(
        rows(&q),
        [(7, "failed".to_owned()), (8, "complete".to_owned())],
        "{q:#}"
    );

    // Back on the dispatch label: the poll's status wins.
    eligible(&gale, "api", 7);
    poll(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(q["items"][0]["status"], "eligible", "{q:#}");
    assert!(q["items"][0]["run"].is_null(), "{q:#}");
}

#[tokio::test]
async fn a_run_that_fails_before_its_box_is_a_startup_failure() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        "echo \"error: flake 'git+file:///x' does not provide attribute\" >&2\nexit 1\n",
    );
    eligible(&gale, "api", 4);

    poll(&gale).await;

    let run = until_run(&gale, 4, "ended", |r| r["live"] == false).await;
    assert_eq!(run["state"], "startup_failed");
    assert_eq!(run["exit_code"], 1);
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("exited 1"), "{reason}");
    assert!(reason.contains("does not provide attribute"), "{reason}");
}

/// Lost is only "no exit_code and the pid is gone" (R-SUP-4). A spindrift
/// that exits after its Box without settling did end, so its outcome is
/// one gale cannot tell: ambiguous. spindrift tore its own Box down, so
/// gale removes nothing.
#[tokio::test]
async fn a_run_that_exits_after_its_box_without_settling_is_ambiguous_not_lost() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
echo "panic: runtime error" >&2
exit 1
"#,
    );
    eligible(&gale, "api", 6);

    poll(&gale).await;

    let run = until_run(&gale, 6, "ended", |r| r["live"] == false).await;
    assert_eq!(run["state"], "settled", "{run:#}");
    assert_eq!(run["outcome"], "ambiguous", "{run:#}");
    assert_eq!(run["status"], "ambiguous", "{run:#}");
    assert_eq!(run["exit_code"], 1);
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("without settling"), "{reason}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let containers = std::fs::read_to_string(gale.bin.join("containers.log")).unwrap_or_default();
    assert!(
        !containers.contains(" rm "),
        "gale removed a Box: {containers}"
    );
}

#[tokio::test]
async fn a_run_whose_processes_vanish_without_an_exit_code_is_lost() {
    let gale = launching().await;
    ready(&gale, "api").await;
    // Kills its whole session: spindrift, the relay and the wrapper.
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
sleep 0.2
kill -KILL 0
"#,
    );
    eligible(&gale, "api", 6);

    poll(&gale).await;

    let run = until_run(&gale, 6, "lost", |r| r["live"] == false).await;
    assert_eq!(run["state"], "lost", "{run:#}");
    assert!(run["exit_code"].is_null());
    assert!(
        !run_dir(&gale, run["id"].as_str().unwrap())
            .join("exit_code")
            .exists()
    );
}

#[tokio::test]
async fn a_consumer_with_live_runs_cannot_be_removed_and_its_runs_outlive_it() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    let end = gate(&gale, 12, "end");
    eligible(&gale, "api", 12);
    poll(&gale).await;
    let run = until_run(&gale, 12, "running", |r| r["state"] == "running").await;
    let id = run["id"].as_str().unwrap();

    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    let err = body_json(res).await;
    assert_eq!(err["error"]["code"], "has_live_runs");
    let message = err["error"]["message"].as_str().unwrap();
    assert!(message.contains("#12"), "{message}");
    assert!(message.contains(id), "{message}");

    // The issue's label leaves the list once spindrift claims it; its row
    // stays while the Run is live.
    gale.github.issue(
        "acme/api",
        FakeIssue::new(12, "Issue 12").label("agent-in-progress"),
    );
    poll(&gale).await;
    let q = get(&gale, "/api/consumers/api/queue").await;
    assert_eq!(q["items"][0]["number"], 12, "{q:#}");
    assert_eq!(q["items"][0]["status"], "running");

    open(&end);
    until_run(&gale, 12, "settled", |r| r["state"] == "settled").await;
    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let kept = get(&gale, "/api/runs?consumer=api").await;
    assert_eq!(kept["runs"][0]["id"], id, "{kept:#}");
}

#[tokio::test]
async fn nothing_launches_while_the_host_has_no_linux_builder() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    eligible(&gale, "api", 3);
    poll(&gale).await;
    std::fs::write(gale.bin.join("no-linux-builder"), "").unwrap();
    assert!(!gale.app.state().linux_builder.check().await);

    gale.app.state().admission.pass().await;
    assert!(runs(&gale).await.is_empty());

    std::fs::remove_file(gale.bin.join("no-linux-builder")).unwrap();
    assert!(gale.app.state().linux_builder.check().await);
    gale.app.state().admission.pass().await;
    assert_eq!(runs(&gale).await.len(), 1);
}

#[tokio::test]
async fn runs_page_newest_first_and_filter() {
    let gale = launching().await;
    ready(&gale, "api").await;
    for n in 1..=3 {
        eligible(&gale, "api", n);
    }
    poll(&gale).await;
    until(
        &gale,
        "/api/runs?state=complete",
        "three complete Runs",
        |p| p["runs"].as_array().unwrap().len() == 3,
    )
    .await;

    let first = get(&gale, "/api/runs?limit=2").await;
    let page: Vec<&Value> = first["runs"].as_array().unwrap().iter().collect();
    assert_eq!(page.len(), 2);
    assert!(
        page[0]["id"].as_str() > page[1]["id"].as_str(),
        "newest first"
    );
    let next = first["next"].as_str().unwrap();
    let second = get(&gale, &format!("/api/runs?limit=2&before={next}")).await;
    assert_eq!(second["runs"].as_array().unwrap().len(), 1);
    assert!(second["next"].is_null());
    assert_eq!(
        get(&gale, "/api/runs?state=running").await["runs"],
        json!([])
    );
    assert_eq!(
        get(&gale, "/api/runs?kind=dispatch&consumer=api").await["runs"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let res = gale
        .send_authed(request("GET", "/api/runs/01NOSUCHRUN0000000000000000"))
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
