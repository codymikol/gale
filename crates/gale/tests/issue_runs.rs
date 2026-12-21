//! An issue's Runs, for its panel (R-WEB-4): `GET /api/runs?issue=`.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::FakeIssue;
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
async fn runs_can_be_listed_for_one_issue() {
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
    for n in [1, 2] {
        gale.github.issue(
            "acme/api",
            FakeIssue::new(n, &format!("Issue {n}")).label("agent-ready"),
        );
    }
    gale.app.state().poller.poll_now().await;
    until(&gale, "/api/runs?state=complete", "two settled Runs", |p| {
        p["runs"].as_array().unwrap().len() == 2
    })
    .await;

    let page = get(&gale, "/api/runs?consumer=api&issue=2").await;
    let runs = page["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1, "{page:#}");
    assert_eq!(runs[0]["issue"], 2);

    let res = gale
        .send_authed(request("GET", "/api/runs?issue=two"))
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}
