//! Notices (AC 15; R-NOT-1): gale records one when a Run ends and when
//! something comes to need the Operator, again only after it clears and
//! returns, and keeps the ~50 most recent on the state stream.
//!
//! These gales do not admit on their own: each test runs its passes.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::nix::set_dispatch;
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

/// What spindrift prints when the Consumer flake's eval is broken.
const BROKEN_FLAKE: &str = "echo \"error: flake 'git+file:///x' does not provide attribute 'apps.x86_64-linux.default'\" >&2\nexit 1\n";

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

async fn ready(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
    gale.git.consumer_repo(&repo);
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

fn eligible(gale: &TestGale, name: &str, number: u64) {
    gale.github.issue(
        &format!("acme/{name}"),
        support::github::FakeIssue::new(number, &format!("Issue {number}")).label(DISPATCH),
    );
}

async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
}

/// Waits until `n` Runs exist and none is live.
async fn ended(gale: &TestGale, n: usize) -> Vec<Value> {
    let page = until(gale, "/api/runs", &format!("{n} ended Runs"), |p| {
        let runs = p["runs"].as_array().unwrap();
        runs.len() == n && runs.iter().all(|r| r["live"] == false)
    })
    .await;
    page["runs"].as_array().unwrap().clone()
}

async fn notices(gale: &TestGale) -> Vec<Value> {
    get(gale, "/api/notices").await["notices"]
        .as_array()
        .unwrap()
        .clone()
}

/// Waits for `n` Notices; returns them newest first.
async fn until_notices(gale: &TestGale, n: usize) -> Vec<Value> {
    until(gale, "/api/notices", &format!("{n} Notices"), |v| {
        v["notices"].as_array().is_some_and(|a| a.len() >= n)
    })
    .await["notices"]
        .as_array()
        .unwrap()
        .clone()
}

/// Gives gale's Notices watcher time to see whatever is pending.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn a_run_ending_raises_one_ending_notice() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    eligible(&gale, "api", 4);

    poll_and_pass(&gale).await;
    let run = ended(&gale, 1).await.remove(0);

    let all = until_notices(&gale, 1).await;
    settle().await;
    let all_after = notices(&gale).await;
    assert_eq!(all_after.len(), 1, "{all_after:#?}");
    let n = &all[0];
    assert_eq!(n["level"], "ending");
    assert_eq!(
        n["subject"],
        format!("issue=api/4&run={}", run["id"].as_str().unwrap())
    );
    let text = n["text"].as_str().unwrap();
    assert!(text.contains("api #4"), "{text}");
    assert!(text.contains("complete"), "{text}");
    assert!(n["id"].as_u64().unwrap() > 0);
    assert!(n["at"].as_str().unwrap().ends_with('Z'));
}

/// One Notice per Run ending (R-NOT-1), even if the watcher fell behind
/// the Run changes: catching up raises the endings it missed, once, and
/// none for an ending the Operator caused.
#[tokio::test]
async fn catching_up_raises_the_ending_notices_a_lagged_watcher_missed() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    eligible(&gale, "api", 4);
    poll_and_pass(&gale).await;
    ended(&gale, 1).await;
    until_notices(&gale, 1).await;
    // As if the watcher had missed it.
    let db = rusqlite::Connection::open(gale.app.data_dir().db_path()).unwrap();
    db.execute("DELETE FROM notices", []).unwrap();
    drop(db);

    let notices_ = &gale.app.state().notices;
    notices_.catch_up(&gale.app.state().runs).await.unwrap();
    notices_.catch_up(&gale.app.state().runs).await.unwrap();

    let all = notices(&gale).await;
    assert_eq!(all.len(), 1, "{all:#?}");
    assert_eq!(all[0]["level"], "ending");
    assert!(
        all[0]["subject"]
            .as_str()
            .unwrap()
            .starts_with("issue=api/4&run=")
    );
}

/// Boxes, then exits 7 on the second SIGTERM (Cancel's two).
const CANCELLABLE: &str = r#"
terms=0
on_term() {
  terms=$((terms + 1))
  if [ "$terms" -ge 2 ]; then exit 7; fi
}
trap on_term TERM
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-1"}'
while :; do sleep 0.02; done
"#;

#[tokio::test]
async fn neither_a_declined_run_nor_one_the_operator_cancelled_raises_a_notice() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, "exit 0\n");
    eligible(&gale, "api", 4);
    poll_and_pass(&gale).await;
    let declined = ended(&gale, 1).await.remove(0);
    assert_eq!(declined["state"], "declined");

    set_dispatch(&gale.bin, CANCELLABLE);
    eligible(&gale, "api", 5);
    poll_and_pass(&gale).await;
    let run = until(&gale, "/api/runs?issue=5", "a running Run", |p| {
        p["runs"][0]["state"] == "running"
    })
    .await;
    let id = run["runs"][0]["id"].as_str().unwrap().to_owned();
    let res = gale
        .send_authed(request("POST", &format!("/api/runs/{id}/cancel")))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let cancelled = until(&gale, "/api/runs?issue=5", "an ended Run", |p| {
        p["runs"][0]["live"] == false
    })
    .await;
    assert_eq!(cancelled["runs"][0]["state"], "cancelled");

    settle().await;
    assert_eq!(notices(&gale).await, Vec::<Value>::new());
}

fn builder_missing(bin: &std::path::Path, missing: bool) {
    let flag = bin.join("no-linux-builder");
    match missing {
        true => std::fs::write(flag, "").unwrap(),
        false => std::fs::remove_file(flag).unwrap(),
    }
}

#[tokio::test]
async fn no_linux_builder_is_a_problem_once_until_it_returns_even_across_a_restart() {
    let gale = TestGale::start_tuned(|bin, _| builder_missing(bin, true)).await;
    let all = until_notices(&gale, 1).await;
    assert_eq!(all[0]["level"], "problem");
    assert_eq!(all[0]["subject"], "capacity");
    assert!(
        all[0]["text"].as_str().unwrap().contains("Linux builder"),
        "{all:#?}"
    );

    // Held: checking again raises nothing new.
    gale.app.state().linux_builder.check().await;
    settle().await;
    assert_eq!(notices(&gale).await.len(), 1);

    // Clears, then returns: a second Notice.
    builder_missing(&gale.bin, false);
    gale.app.state().linux_builder.check().await;
    settle().await;
    builder_missing(&gale.bin, true);
    gale.app.state().linux_builder.check().await;
    let all = until_notices(&gale, 2).await;
    assert_eq!(about(&all, "capacity").len(), 2, "{all:#?}");

    // Held across a restart, though the new gale does not know at first.
    let gale = gale.restart().await;
    gale.app.state().linux_builder.check().await;
    settle().await;
    assert_eq!(notices(&gale).await.len(), 2);
}

fn about<'a>(all: &'a [Value], subject: &str) -> Vec<&'a Value> {
    all.iter().filter(|n| n["subject"] == subject).collect()
}

/// Startup failures until `api` turns Unhealthy (two in a row).
async fn make_unhealthy(gale: &TestGale, first: u64) {
    set_dispatch(&gale.bin, BROKEN_FLAKE);
    eligible(gale, "api", first);
    eligible(gale, "api", first + 1);
    for _ in 0..100 {
        if get(gale, "/api/consumers/api").await["unhealthy"] == true {
            return;
        }
        poll_and_pass(gale).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("api never turned Unhealthy");
}

#[tokio::test]
async fn a_consumer_turning_unhealthy_raises_one_problem_until_it_clears_and_returns() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    make_unhealthy(&gale, 4).await;

    until(&gale, "/api/notices", "the Unhealthy Notice", |v| {
        !about(v["notices"].as_array().unwrap(), "consumer=api").is_empty()
    })
    .await;
    let all = notices(&gale).await;
    let unhealthy = about(&all, "consumer=api");
    assert_eq!(unhealthy.len(), 1, "{all:#?}");
    assert_eq!(unhealthy[0]["level"], "problem");
    let text = unhealthy[0]["text"].as_str().unwrap();
    assert!(text.contains("Unhealthy"), "{text}");
    // Each Startup failure is a Run ending. #4, labelled agent-startup-failed
    // and so off the Queue, enters Needs attention: a problem too (R-NOT-1).
    // #5 is left as it is, in the Queue: the Consumer is the problem.
    let all = until(&gale, "/api/notices", "a problem about #4", |v| {
        v["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["level"] == "problem" && n["subject"] == "issue=api/4")
    })
    .await["notices"]
        .as_array()
        .unwrap()
        .clone();
    let levels = |prefix: &str| -> Vec<String> {
        let mut out: Vec<String> = all
            .iter()
            .filter(|n| n["subject"].as_str().unwrap().starts_with(prefix))
            .map(|n| n["level"].as_str().unwrap().to_owned())
            .collect();
        out.sort();
        out
    };
    assert_eq!(levels("issue=api/4"), ["ending", "problem"], "{all:#?}");
    assert!(
        levels("issue=api/5").contains(&"ending".to_owned()),
        "{all:#?}"
    );

    // Held: the Consumer changing again raises nothing more.
    let res = gale
        .send_authed(request_json(
            "PATCH",
            "/api/consumers/api",
            json!({ "cap": 2 }),
        ))
        .await;
    assert!(res.status().is_success(), "{}", res.status());
    settle().await;
    assert_eq!(about(&notices(&gale).await, "consumer=api").len(), 1);

    // Resume clears it; it returns: a second Notice.
    let res = gale
        .send_authed(request("POST", "/api/consumers/api/resume"))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    settle().await;
    make_unhealthy(&gale, 10).await;
    until(&gale, "/api/notices", "a second Unhealthy Notice", |v| {
        about(v["notices"].as_array().unwrap(), "consumer=api").len() == 2
    })
    .await;
}

/// R-NOT-1: the credential is on the `forge` snapshot, and is a problem only
/// while that Forge has a Consumer.
#[tokio::test]
async fn a_rejected_credential_raises_a_notice_once_the_forge_has_a_consumer() {
    let gale = TestGale::start().await;
    gale.github.reject(support::github::TOKEN);
    let res = gale
        .send_authed(request("POST", "/api/forges/github/credential/test"))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    settle().await;
    assert_eq!(notices(&gale).await, Vec::<Value>::new());

    gale.git.consumer_repo("acme/api");
    gale.github.repo("acme/api");
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": "acme/api" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);

    let all = until_notices(&gale, 1).await;
    assert_eq!(all[0]["subject"], "settings=forges&forge=github");
    let text = all[0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("The gale credential stopped working"),
        "{text}"
    );
}
