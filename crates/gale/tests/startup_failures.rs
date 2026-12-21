//! Startup failures, Unhealthy and the host-tainted pause (AC 10; R-RUN-4,
//! R-RUN-5, ADR 0002): gale labels the one issue a Startup failure is
//! about `agent-startup-failed`, the only label it writes; a second one in a
//! row makes the Consumer Unhealthy instead; three declines in a row of one
//! issue are a Startup failure; spindrift's exit 5 pauses the Host.
//!
//! These gales do not admit on their own: each test runs its passes.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use gale::actions::{self, Scope};
use serde_json::{Value, json};
use support::nix::set_dispatch;
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";
const STARTUP_FAILED: &str = "agent-startup-failed";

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

async fn runs(gale: &TestGale) -> Vec<Value> {
    get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .clone()
}

/// Waits until `n` Runs exist and none is live; returns them, newest first.
async fn ended(gale: &TestGale, n: usize) -> Vec<Value> {
    let page = until(gale, "/api/runs", &format!("{n} ended Runs"), |p| {
        let runs = p["runs"].as_array().unwrap();
        runs.len() == n && runs.iter().all(|r| r["live"] == false)
    })
    .await;
    page["runs"].as_array().unwrap().clone()
}

async fn until_labels(
    gale: &TestGale,
    issue: u64,
    done: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    for _ in 0..400 {
        let labels = gale.github.labels_of("acme/api", issue);
        if done(&labels) {
            return labels;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "#{issue}'s labels never changed as expected: {:?}",
        gale.github.labels_of("acme/api", issue)
    );
}

fn codes(conditions: &Value) -> Vec<String> {
    conditions
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap().to_owned())
        .collect()
}

/// Waits for an Action `what` on issue `issue` of `api`.
async fn until_action(gale: &TestGale, issue: u64, what: &str) {
    for _ in 0..200 {
        let scope = Scope::Issue {
            consumer: "api".into(),
            issue,
        };
        if whats(gale, scope).await.iter().any(|w| w == what) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no {what} Action on #{issue}");
}

async fn whats(gale: &TestGale, scope: Scope) -> Vec<String> {
    actions::list(&gale.app.state().store, scope, 50)
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.what)
        .collect()
}

#[tokio::test]
async fn a_broken_flake_marks_its_issue_agent_startup_failed() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, BROKEN_FLAKE);
    eligible(&gale, "api", 4);

    poll_and_pass(&gale).await;

    let run = &ended(&gale, 1).await[0];
    assert_eq!(run["state"], "startup_failed");
    assert_eq!(run["status"], "startup_failed");
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("does not provide attribute"), "{reason}");
    assert!(reason.contains(STARTUP_FAILED), "{reason}");
    // The swap: gale creates the label, adds it, and takes the dispatch
    // label off so the issue is not picked again.
    let labels = until_labels(&gale, 4, |l| !l.iter().any(|l| l == DISPATCH)).await;
    assert_eq!(labels, vec![STARTUP_FAILED.to_owned()]);
    assert!(
        gale.github
            .repo_labels("acme/api")
            .contains(&STARTUP_FAILED.to_owned())
    );
    let writes = gale.github.writes();
    assert!(!writes.is_empty());
    assert!(
        writes
            .iter()
            .all(|w| w.starts_with("POST /repos/acme/api/labels ")
                || w.contains("/repos/acme/api/issues/4/labels")),
        "gale wrote nothing else: {writes:?}"
    );
    // A decision gale took on its own: an Action by gale, recorded once
    // GitHub took the swap (just after the labels changed).
    until_action(&gale, 4, "label").await;
    // One Startup failure is not yet Unhealthy.
    let c = get(&gale, "/api/consumers/api").await;
    assert_eq!(c["unhealthy"], false, "{c:#}");

    // The next poll no longer lists it: nothing launches again.
    poll_and_pass(&gale).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs(&gale).await.len(), 1);
}

/// The label swap (R-RUN-4) is gale's to finish: when GitHub refuses it,
/// gale keeps it and tries again, also after a restart, and the Run's
/// reason does not claim a label gale has not written yet.
#[tokio::test]
async fn a_label_swap_github_refused_is_retried_even_across_a_restart() {
    let gale = TestGale::start_tuned(|_, o| o.label_retry = Duration::from_millis(50)).await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, BROKEN_FLAKE);
    eligible(&gale, "api", 4);
    gale.github.fail_writes(true);

    poll_and_pass(&gale).await;

    let run = &ended(&gale, 1).await[0];
    assert_eq!(run["state"], "startup_failed");
    let reason = run["reason"].as_str().unwrap();
    assert!(!reason.contains("gale labelled"), "{reason}");
    assert!(reason.contains("labelling #4"), "{reason}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        gale.github.labels_of("acme/api", 4),
        vec![DISPATCH.to_owned()]
    );

    let gale = gale
        .restart_tuned(|_, o| o.label_retry = Duration::from_millis(50))
        .await;
    gale.github.fail_writes(false);

    let labels = until_labels(&gale, 4, |l| !l.iter().any(|l| l == DISPATCH)).await;
    assert_eq!(labels, vec![STARTUP_FAILED.to_owned()]);
    until_action(&gale, 4, "label").await;
}

/// R-RUN-4 names the Startup failures: three declines in a row, spindrift
/// missing, the flake broken, the Footprint eval failing. Any other exit
/// before a Box (a config-invalid 6, a transient fetch error) is a
/// decline: nothing is labelled, and only a third in a row counts.
#[tokio::test]
async fn an_unexplained_exit_before_a_box_is_a_decline_not_a_startup_failure() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        "echo \"error: unable to download 'https://cache.nixos.org/x.narinfo': Couldn't resolve host name\" >&2\nexit 1\n",
    );
    eligible(&gale, "api", 4);
    poll_and_pass(&gale).await;
    let run = &ended(&gale, 1).await[0];
    assert_eq!(run["state"], "declined", "{run:#}");
    assert!(
        run["reason"].as_str().unwrap().contains("(exit 1)"),
        "{run:#}"
    );

    set_dispatch(
        &gale.bin,
        "echo 'config-invalid: MAX_PARALLEL is set' >&2\nexit 6\n",
    );
    poll_and_pass(&gale).await;
    let run = &ended(&gale, 2).await[0];
    assert_eq!(run["state"], "declined", "{run:#}");

    // Neither labelled the issue nor counted towards Unhealthy.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        gale.github.labels_of("acme/api", 4),
        vec![DISPATCH.to_owned()]
    );
    assert!(
        gale.github.writes().is_empty(),
        "{:?}",
        gale.github.writes()
    );
    let c = get(&gale, "/api/consumers/api").await;
    assert_eq!(c["unhealthy"], false, "{c:#}");

    // The third in a row is the Startup failure.
    poll_and_pass(&gale).await;
    let run = &ended(&gale, 3).await[0];
    assert_eq!(run["state"], "startup_failed", "{run:#}");
}

#[tokio::test]
async fn a_second_startup_failure_makes_the_consumer_unhealthy_until_resume() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, BROKEN_FLAKE);
    eligible(&gale, "api", 4);
    poll_and_pass(&gale).await;
    ended(&gale, 1).await;
    until_labels(&gale, 4, |l| l.contains(&STARTUP_FAILED.to_owned())).await;

    eligible(&gale, "api", 5);
    poll_and_pass(&gale).await;
    let second = &ended(&gale, 2).await[0];
    assert_eq!(second["issue"], 5);
    assert_eq!(second["state"], "startup_failed");
    let reason = second["reason"].as_str().unwrap();
    assert!(reason.contains("Unhealthy"), "{reason}");

    // Unhealthy instead of labelling more issues (ADR 0002).
    let c = until(&gale, "/api/consumers/api", "Unhealthy", |c| {
        c["unhealthy"] == true
    })
    .await;
    assert!(
        codes(&c["conditions"]).contains(&"unhealthy".to_owned()),
        "{c:#}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        gale.github.labels_of("acme/api", 5),
        vec![DISPATCH.to_owned()]
    );

    // Nothing launches for it, and the Queue says why (#4, labelled, is the
    // row of its ended Run, not a candidate).
    set_dispatch(&gale.bin, "exit 0\n");
    eligible(&gale, "api", 6);
    poll_and_pass(&gale).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs(&gale).await.len(), 2);
    let q = get(&gale, "/api/consumers/api/queue").await;
    let verdicts: Vec<&str> = q["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["verdict"].as_str())
        .collect();
    assert!(!verdicts.is_empty());
    assert!(verdicts.iter().all(|v| *v == "unhealthy"), "{q:#}");

    // Resume clears it.
    let res = gale
        .send_authed(request("POST", "/api/consumers/api/resume"))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let c = body_json(res).await;
    assert_eq!(c["unhealthy"], false);
    assert!(!codes(&c["conditions"]).contains(&"unhealthy".to_owned()));
    assert!(
        whats(&gale, Scope::Consumer("api".into()))
            .await
            .contains(&"resume".to_owned())
    );
    gale.app.state().admission.pass().await;
    until(&gale, "/api/runs", "a launch after Resume", |p| {
        p["runs"].as_array().unwrap().len() > 2
    })
    .await;
}

#[tokio::test]
async fn the_startup_failure_counter_survives_a_restart() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, BROKEN_FLAKE);
    eligible(&gale, "api", 4);
    poll_and_pass(&gale).await;
    ended(&gale, 1).await;
    until_labels(&gale, 4, |l| l.contains(&STARTUP_FAILED.to_owned())).await;

    let gale = gale.restart().await;
    eligible(&gale, "api", 5);
    poll_and_pass(&gale).await;
    ended(&gale, 2).await;
    let c = until(&gale, "/api/consumers/api", "Unhealthy", |c| {
        c["unhealthy"] == true
    })
    .await;
    assert!(codes(&c["conditions"]).contains(&"unhealthy".to_owned()));

    // And Unhealthy survives one too.
    let gale = gale.restart().await;
    assert_eq!(get(&gale, "/api/consumers/api").await["unhealthy"], true);
}

#[tokio::test]
async fn three_declines_in_a_row_of_one_issue_are_a_startup_failure() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        "echo \"no issues to dispatch after eviction\"\nexit 3\n",
    );
    eligible(&gale, "api", 7);

    for n in 1..=2 {
        poll_and_pass(&gale).await;
        let run = &ended(&gale, n).await[0];
        assert_eq!(run["state"], "declined", "{run:#}");
    }
    assert_eq!(
        gale.github.labels_of("acme/api", 7),
        vec![DISPATCH.to_owned()]
    );

    poll_and_pass(&gale).await;
    let third = &ended(&gale, 3).await[0];
    assert_eq!(third["state"], "startup_failed", "{third:#}");
    let reason = third["reason"].as_str().unwrap();
    assert!(reason.contains("three times"), "{reason}");
    until_labels(&gale, 7, |l| l == [STARTUP_FAILED.to_owned()]).await;
}

#[tokio::test]
async fn a_run_that_gets_its_box_resets_the_declines() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    eligible(&gale, "api", 7);
    set_dispatch(&gale.bin, "exit 3\n");
    for n in 1..=2 {
        poll_and_pass(&gale).await;
        ended(&gale, n).await;
    }
    // The default fake reports a Box and settles complete.
    std::fs::remove_file(gale.bin.join("dispatch")).unwrap();
    poll_and_pass(&gale).await;
    assert_eq!(ended(&gale, 3).await[0]["status"], "complete");

    set_dispatch(&gale.bin, "exit 3\n");
    poll_and_pass(&gale).await;
    assert_eq!(ended(&gale, 4).await[0]["state"], "declined");
}

#[tokio::test]
async fn a_run_exiting_five_pauses_launches_host_wide_until_resume() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    set_dispatch(
        &gale.bin,
        "echo \"host tainted: the image can never converge\" >&2\nexit 5\n",
    );
    eligible(&gale, "api", 8);
    poll_and_pass(&gale).await;
    let run = &ended(&gale, 1).await[0];
    assert_eq!(run["exit_code"], 5);
    // Not the issue's fault: no label, and not a Startup failure.
    assert_ne!(run["state"], "startup_failed");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        gale.github.labels_of("acme/api", 8),
        vec![DISPATCH.to_owned()]
    );

    let status = until(&gale, "/api/status", "host-tainted", |s| {
        codes(&s["hosts"][0]["conditions"]).contains(&"host_tainted".to_owned())
    })
    .await;
    assert!(status["hosts"][0]["tainted"].is_string(), "{status:#}");

    // Nothing launches on the Host, whatever the Consumer.
    set_dispatch(&gale.bin, "exit 0\n");
    poll_and_pass(&gale).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs(&gale).await.len(), 1);
    let status = get(&gale, "/api/status").await;
    assert_eq!(
        status["hosts"][0]["candidates"][0]["verdict"]["code"], "host_tainted",
        "{status:#}"
    );

    // gale-wide Resume clears it.
    let res = gale.send_authed(request("POST", "/api/resume")).await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let status = body_json(res).await;
    assert!(status["hosts"][0]["tainted"].is_null(), "{status:#}");
    gale.app.state().admission.pass().await;
    until(&gale, "/api/runs", "a launch after Resume", |p| {
        p["runs"].as_array().unwrap().len() == 2
    })
    .await;
}
