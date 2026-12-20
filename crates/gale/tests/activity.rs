//! Actions and `GET /api/activity` (R-AUTH-4, R-API-3).

mod support;

use axum::http::StatusCode;
use gale::actions::{self, NewAction};
use gale::actor::Actor;
use serde_json::Value;
use support::{TestGale, body_json, request};

async fn record(gale: &TestGale, action: NewAction) {
    actions::record(&gale.app.state().store, action)
        .await
        .unwrap();
}

fn on_issue(actor: Actor, consumer: &str, issue: u64, what: &str) -> NewAction {
    NewAction {
        actor,
        consumer: Some(consumer.into()),
        issue: Some(issue),
        run: None,
        what: what.into(),
        detail: format!("{what} on {consumer}#{issue}"),
    }
}

async fn activity(gale: &TestGale, query: &str) -> Vec<Value> {
    let res = gale
        .send_authed(request("GET", &format!("/api/activity?{query}")))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await["actions"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_recorded_action_appears_in_its_issues_activity_with_its_actor() {
    let gale = TestGale::start().await;

    record(&gale, on_issue(Actor::Operator, "api", 7, "stop")).await;

    let list = activity(&gale, "issue=api/7").await;
    assert_eq!(list.len(), 1);
    let a = &list[0];
    assert_eq!(a["actor"], "operator");
    assert_eq!(a["what"], "stop");
    assert_eq!(a["consumer"], "api");
    assert_eq!(a["issue"], 7);
    assert_eq!(a["detail"], "stop on api#7");
    assert!(a["at"].as_str().unwrap().ends_with('Z'), "{a}");
}

#[tokio::test]
async fn activity_is_newest_first_and_scoped() {
    let gale = TestGale::start().await;
    record(&gale, on_issue(Actor::Gale, "api", 7, "launch")).await;
    record(&gale, on_issue(Actor::Operator, "api", 8, "stop")).await;
    record(&gale, on_issue(Actor::Operator, "web", 7, "cancel")).await;
    record(&gale, on_issue(Actor::Gale, "api", 7, "recover")).await;
    record(
        &gale,
        NewAction {
            actor: Actor::Operator,
            consumer: Some("api".into()),
            issue: None,
            run: None,
            what: "pause".into(),
            detail: "paused api".into(),
        },
    )
    .await;

    let issue: Vec<_> = activity(&gale, "issue=api/7")
        .await
        .iter()
        .map(|a| (a["what"].clone(), a["actor"].clone()))
        .collect();
    assert_eq!(
        issue,
        [
            ("recover".into(), "gale".into()),
            ("launch".into(), "gale".into())
        ]
    );

    let consumer: Vec<_> = activity(&gale, "consumer=api")
        .await
        .iter()
        .map(|a| a["what"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(consumer, ["pause", "recover", "stop", "launch"]);
}

#[tokio::test]
async fn activity_takes_a_limit() {
    let gale = TestGale::start().await;
    for n in 0..5 {
        record(&gale, on_issue(Actor::Gale, "api", 1, &format!("a{n}"))).await;
    }

    let list = activity(&gale, "consumer=api&limit=2").await;

    let whats: Vec<_> = list.iter().map(|a| a["what"].clone()).collect();
    assert_eq!(whats, ["a4", "a3"]);
}

#[tokio::test]
async fn activity_needs_an_issue_or_a_consumer() {
    let gale = TestGale::start().await;

    for query in ["", "issue=api", "issue=api/x", "issue=api/1&consumer=api"] {
        let res = gale
            .send_authed(request("GET", &format!("/api/activity?{query}")))
            .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(
            body_json(res).await["error"]["code"],
            "bad_query",
            "{query}"
        );
    }
}
