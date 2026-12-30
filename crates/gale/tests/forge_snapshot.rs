//! The `forge` snapshot on the state stream (R-API-1, R-FRG-3).

mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use gale::events::Item;
use gale::forge::memory::MemoryForge;
use gale::forge::{Forge, Health};
use serde_json::{Value, json};
use support::nix::Spindrift;
use support::{TestGale, body_json, request, request_json};

/// The latest `forge` snapshot a stream connecting now would get.
fn latest(gale: &TestGale, name: &str) -> Option<Value> {
    let (items, _) = gale.app.state().events.subscribe(None);
    items.iter().find_map(|item| match item {
        Item::Event(e) if e.kind.as_str() == "forge" && e.key == name => {
            Some(serde_json::from_str(&e.data).unwrap())
        }
        _ => None,
    })
}

async fn until(gale: &TestGale, name: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = None;
    for _ in 0..400 {
        last = latest(gale, name);
        if last.as_ref().is_some_and(&done) {
            return last.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("forge {name} never got {what}: {last:#?}");
}

#[tokio::test]
async fn a_stored_forge_is_on_the_stream_from_boot() {
    let gale = TestGale::start().await;

    let forge = latest(&gale, "github").expect("a forge snapshot");

    assert_eq!(forge["name"], "github");
    assert_eq!(forge["base_url"], "https://github.com");
    assert_eq!(forge["health"], "no_consumers");
    assert_eq!(forge["interval_seconds"], 60);
    assert_eq!(forge["stretched"], json!(false));
    assert_eq!(forge["consumers"], 0);
    assert_eq!(forge["credential"]["status"], "ok", "{forge:#}");
    assert_eq!(forge["poll"]["state"], "idle");
    // A fresh install sets both to `gh auth token`.
    assert_eq!(forge["shared_token"], json!(true), "{forge:#}");
}

async fn add(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
    gale.git.spindrift_repo(&repo, &Spindrift::default());
    gale.github.repo(&repo);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn adding_and_removing_a_consumer_changes_the_forges_count_and_health() {
    let gale = TestGale::start().await;

    add(&gale, "api").await;

    let forge = until(&gale, "github", "a Consumer", |f| f["consumers"] == 1).await;
    assert_eq!(forge["health"], "polling");

    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let forge = until(&gale, "github", "no Consumers", |f| f["consumers"] == 0).await;
    assert_eq!(forge["health"], "no_consumers");
}

async fn break_credential(gale: &TestGale) {
    for (method, path, body) in [
        (
            "PUT",
            "",
            Some(json!({ "kind": "token", "command": "false" })),
        ),
        ("POST", "/test", None),
    ] {
        let path = format!("/api/forges/github/credential{path}");
        let req = match body {
            Some(body) => request_json(method, &path, body),
            None => request(method, &path),
        };
        assert_eq!(gale.send_authed(req).await.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn a_forge_with_no_consumers_has_no_consumers_whatever_its_credential() {
    let gale = TestGale::start().await;

    break_credential(&gale).await;

    let forge = until(&gale, "github", "a failed credential", |f| {
        f["credential"]["status"] == "failed"
    })
    .await;
    assert_eq!(forge["health"], "no_consumers");
}

#[tokio::test]
async fn a_failing_credential_fails_the_health_of_a_forge_with_consumers() {
    let gale = TestGale::start().await;
    add(&gale, "api").await;

    break_credential(&gale).await;

    let forge = until(&gale, "github", "a failed credential", |f| {
        f["credential"]["status"] == "failed" && f["consumers"] == 1
    })
    .await;
    assert_eq!(forge["health"], "credential_failing");
}

/// gale with a Consumer on each of two in-memory Forges, `a` and `b`.
async fn gale_on_two(a: &MemoryForge, b: &MemoryForge) -> TestGale {
    let gale = TestGale::start().await;
    for (consumer, forge) in [("api", "a"), ("web", "b")] {
        add(&gale, consumer).await;
        // Only cloned Consumers are polled.
        for _ in 0..400 {
            let uri = format!("/api/consumers/{consumer}");
            let got = body_json(gale.send_authed(request("GET", &uri)).await).await;
            if got["clone"]["state"] == "cloned" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        gale.app
            .state()
            .store
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO forges (name, kind, base_url) VALUES (?1, 'forgejo', 'https://' || ?1 || '.invalid')",
                    [forge],
                )?;
                conn.execute(
                    "UPDATE consumers SET forge = ?1 WHERE name = ?2",
                    [forge, consumer],
                )
            })
            .await
            .unwrap();
    }
    let adapters: Vec<Arc<dyn Forge>> = vec![Arc::new(a.clone()), Arc::new(b.clone())];
    gale.restart_tuned(|_, options| options.forges = adapters)
        .await
}

#[tokio::test]
async fn a_forge_whose_polling_stops_fails_alone_and_recovers() {
    let (a, b) = (MemoryForge::new("a"), MemoryForge::new("b"));
    a.add_repo("acme/api");
    b.add_repo("acme/web");
    let gale = gale_on_two(&a, &b).await;

    a.set_health(Health::Stopped("rejected (401)".into()));
    gale.app.state().poller.poll_now().await;

    let forge = until(&gale, "a", "a stopped poll", |f| {
        f["poll"]["state"] == "stopped"
    })
    .await;
    assert_eq!(forge["health"], "credential_failing");
    let other = until(&gale, "b", "a poll", |f| f["poll"]["state"] == "ok").await;
    assert_eq!(other["health"], "polling");

    a.set_health(Health::Ok);
    gale.app.state().poller.poll_now().await;

    let forge = until(&gale, "a", "a good poll", |f| f["poll"]["state"] == "ok").await;
    assert_eq!(forge["health"], "polling");
}

#[tokio::test]
async fn status_leaves_credential_and_poll_to_the_forges() {
    let gale = TestGale::start().await;

    let status = body_json(gale.send_authed(request("GET", "/api/status")).await).await;

    assert!(status.get("credential").is_none(), "{status:#}");
    assert!(status.get("poll").is_none(), "{status:#}");
}

#[tokio::test]
async fn fixing_the_credential_polls_again_at_once() {
    let gale = TestGale::start().await;
    add(&gale, "api").await;
    // Only cloned Consumers are polled.
    for _ in 0..400 {
        let req = request("GET", "/api/consumers/api");
        if body_json(gale.send_authed(req).await).await["clone"]["state"] == "cloned" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    break_credential(&gale).await;
    gale.app.state().poller.poll_now().await;
    until(&gale, "github", "a stopped poll", |f| {
        f["poll"]["state"] == "stopped"
    })
    .await;

    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/forges/github/credential",
            json!({ "kind": "token", "value": support::github::TOKEN }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    until(&gale, "github", "a good poll", |f| {
        f["poll"]["state"] == "ok"
    })
    .await;
}

async fn gh_token(gale: &TestGale, method: &str, body: Option<Value>) {
    let path = "/api/forges/github/secrets/GH_TOKEN";
    let req = match body {
        Some(body) => request_json(method, path, body),
        None => request(method, path),
    };
    let status = gale.send_authed(req).await.status();
    assert!(status.is_success(), "{method} {path}: {status}");
}

async fn until_shared(gale: &TestGale, shared: bool) -> Value {
    let what = format!("shared_token {shared}");
    until(gale, "github", &what, |f| f["shared_token"] == shared).await
}

#[tokio::test]
async fn changing_the_forges_gh_token_republishes_whether_it_is_shared() {
    let gale = TestGale::start().await;
    until_shared(&gale, true).await;

    gh_token(&gale, "PUT", Some(json!({ "command": "echo other" }))).await;
    until_shared(&gale, false).await;

    gh_token(&gale, "PUT", Some(json!({ "command": "gh auth token" }))).await;
    until_shared(&gale, true).await;

    gh_token(&gale, "DELETE", None).await;
    until_shared(&gale, false).await;
}

async fn posted(gale: &TestGale, path: &str) {
    let res = gale.send_authed(request("POST", path)).await;
    assert_eq!(res.status(), StatusCode::OK, "{path}");
}

#[tokio::test]
async fn a_value_is_shared_once_both_are_known_to_be_equal() {
    let gale = TestGale::start().await;
    let token = support::github::TOKEN;
    let credential = "/api/forges/github/credential";
    let res = gale
        .send_authed(request_json(
            "PUT",
            credential,
            json!({ "kind": "token", "value": token }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    posted(&gale, &format!("{credential}/test")).await;

    gh_token(&gale, "PUT", Some(json!({ "value": "ghp-other" }))).await;
    posted(&gale, "/api/forges/github/secrets/GH_TOKEN/test").await;
    until_shared(&gale, false).await;

    gh_token(&gale, "PUT", Some(json!({ "value": token }))).await;
    posted(&gale, "/api/forges/github/secrets/GH_TOKEN/test").await;
    let forge = until_shared(&gale, true).await;
    assert!(!forge.to_string().contains(token), "{forge:#}");
}

#[tokio::test]
async fn an_app_credential_is_never_a_shared_token() {
    let gale = TestGale::start().await;
    // The key comes from the very Command GH_TOKEN runs.
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/forges/github/credential",
            json!({ "kind": "app", "app_id": 7, "command": "gh auth token" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    let forge = until(&gale, "github", "an App", |f| {
        f["credential"]["kind"] == "app"
    })
    .await;

    assert_eq!(forge["shared_token"], json!(false), "{forge:#}");
}
