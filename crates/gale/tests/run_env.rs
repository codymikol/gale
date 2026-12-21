//! A knob or a `_CMD` in gale's own environment never reaches spindrift
//! (R-SEC-2, R-PRE-2). The only test in its binary, because it changes
//! the process environment.
#![allow(unsafe_code)] // std::env::set_var; safe here as the only test in its binary.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::log;
use support::{TestGale, body_json, request, request_json};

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

#[tokio::test]
async fn knobs_and_cmd_names_in_gales_environment_are_unset_for_spindrift() {
    // A knob in gale's own environment must not reach spindrift (exit 6),
    // nor may spindrift's `_CMD` mechanism.
    unsafe {
        std::env::set_var("MAX_PARALLEL", "9");
        std::env::set_var("GH_TOKEN_CMD", "echo nope");
    }
    let gale = TestGale::start_tuned(|_, options| options.admit = true).await;
    gale.forge.consumer_repo("acme/api");
    gale.github.repo("acme/api");
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": "acme/api" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    until(&gale, "/api/consumers/api", "a Prepared revision", |c| {
        !c["prepared"].is_null() && c["prepare"].is_null()
    })
    .await;
    gale.github.issue(
        "acme/api",
        FakeIssue::new(12, "Issue 12").label("agent-ready"),
    );

    gale.app.state().poller.poll_now().await;

    until(&gale, "/api/runs", "a settled Run", |page| {
        page["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == 12 && r["state"] == "settled")
    })
    .await;
    let nix = log(&gale.bin);
    assert!(
        nix.contains("launch-env 12 ") && nix.contains("max_parallel=unset gh_token_cmd=unset"),
        "{nix}"
    );
}
