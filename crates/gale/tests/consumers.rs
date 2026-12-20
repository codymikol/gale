//! Adding and removing Consumers (US-4, US-16; R-CON-1, R-CON-2, R-CON-5,
//! R-CON-7, R-HOST-1).

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::{TestGale, body_json, request, request_json};

async fn add(gale: &TestGale, repo: &str) -> (StatusCode, Value) {
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    let status = res.status();
    (status, body_json(res).await)
}

async fn get(gale: &TestGale, name: &str) -> (StatusCode, Value) {
    let res = gale
        .send_authed(request("GET", &format!("/api/consumers/{name}")))
        .await;
    let status = res.status();
    (status, body_json(res).await)
}

/// Waits until the Consumer's Clone is no longer being cloned.
async fn settled(gale: &TestGale, name: &str) -> Value {
    for _ in 0..200 {
        let (_, consumer) = get(gale, name).await;
        if consumer["clone"]["state"] != "cloning" {
            return consumer;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{name} is still cloning");
}

fn clone_dir(gale: &TestGale, name: &str) -> std::path::PathBuf {
    gale.app.data_dir().root().join("repos").join(name)
}

async fn activity(gale: &TestGale, consumer: &str) -> Vec<Value> {
    let res = gale
        .send_authed(request(
            "GET",
            &format!("/api/activity?consumer={consumer}"),
        ))
        .await;
    body_json(res).await["actions"].as_array().unwrap().clone()
}

#[tokio::test]
async fn adding_a_repo_with_a_root_consumer_flake_clones_it() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");

    let (status, consumer) = add(&gale, "acme/api").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{consumer}");
    assert_eq!(consumer["name"], "api");
    assert_eq!(consumer["repo"], "acme/api");

    let consumer = settled(&gale, "api").await;
    assert_eq!(consumer["clone"]["state"], "cloned", "{consumer}");
    assert_eq!(consumer["clone"]["host"], "local");
    assert_eq!(consumer["clone"]["default_branch"], "main");
    // Then it Prepares: see tests/prepare.rs.
    assert_ne!(
        consumer["conditions"][0]["code"], "add_failed",
        "{consumer}"
    );
    let dir = clone_dir(&gale, "api");
    assert!(dir.join("flake.nix").is_file(), "a full, non-bare Clone");
    assert!(dir.join(".git").is_dir());
}

#[tokio::test]
async fn the_forge_credential_authenticates_the_clone_but_is_never_written_down() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");

    add(&gale, "acme/api").await;
    let consumer = settled(&gale, "api").await;
    assert_eq!(consumer["clone"]["state"], "cloned", "{consumer}");

    assert!(
        gale.forge
            .seen()
            .iter()
            .any(|p| p == support::github::TOKEN),
        "git sent the gale-wide GH_TOKEN"
    );
    let dir = clone_dir(&gale, "api");
    let config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
    assert!(!config.contains(support::github::TOKEN), "{config}");
    assert!(
        config.contains(&format!("url = {}/acme/api.git", gale.forge.url)),
        "{config}"
    );
    gale.assert_never_leaked(&[support::github::TOKEN]).await;
}

#[tokio::test]
async fn a_clone_the_forge_refuses_fails_the_add_and_leaves_no_clone() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    gale.forge.reject(support::github::TOKEN);

    add(&gale, "acme/api").await;
    let consumer = settled(&gale, "api").await;
    assert_eq!(consumer["clone"]["state"], "failed", "{consumer}");
    assert_eq!(consumer["conditions"][0]["code"], "add_failed");
    assert!(!clone_dir(&gale, "api").exists());
}

#[tokio::test]
async fn adding_a_repo_with_no_root_flake_fails_with_that_reason_and_leaves_no_clone() {
    let gale = TestGale::start().await;
    gale.forge.repo(
        "acme/web",
        &[("nix/flake.nix", support::forge::CONSUMER_FLAKE)],
    );

    let (status, _) = add(&gale, "acme/web").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let consumer = settled(&gale, "web").await;
    assert_eq!(consumer["clone"]["state"], "failed", "{consumer}");
    let reason = consumer["clone"]["reason"].as_str().unwrap();
    assert!(reason.contains("no flake.nix at its root"), "{reason}");
    assert_eq!(consumer["conditions"][0]["code"], "add_failed");
    let sentence = consumer["conditions"][0]["sentence"].as_str().unwrap();
    assert!(sentence.contains("no flake.nix at its root"), "{sentence}");
    assert!(!clone_dir(&gale, "web").exists(), "the Clone is removed");
}

#[tokio::test]
async fn a_root_flake_that_does_not_use_spindrift_fails_the_add() {
    let gale = TestGale::start().await;
    gale.forge
        .repo("acme/lib", &[("flake.nix", "{ outputs = _: { }; }\n")]);

    add(&gale, "acme/lib").await;
    let consumer = settled(&gale, "lib").await;
    assert_eq!(consumer["clone"]["state"], "failed", "{consumer}");
    assert!(!clone_dir(&gale, "lib").exists());
}

#[tokio::test]
async fn a_bad_repo_is_refused() {
    let gale = TestGale::start().await;
    for repo in ["api", "acme/", "/api", "a/b/c", "ac me/api", "acme/.."] {
        let (status, body) = add(&gale, repo).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{repo}");
        assert_eq!(body["error"]["code"], "bad_repo", "{repo}");
    }
    let res = gale
        .send_authed(request_json("POST", "/api/consumers", json!({ "nope": 1 })))
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn adding_the_same_repo_twice_conflicts_and_a_name_clash_takes_the_owner() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    gale.forge.consumer_repo("other/api");

    add(&gale, "acme/api").await;
    let (status, body) = add(&gale, "acme/api").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "consumer_exists");

    let (status, body) = add(&gale, "other/api").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["name"], "other-api");
    settled(&gale, "api").await;
    settled(&gale, "other-api").await;

    let res = gale.send_authed(request("GET", "/api/consumers")).await;
    let names: Vec<_> = body_json(res).await["consumers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["api", "other-api"]);
}

#[tokio::test]
async fn removing_deletes_the_clone_and_keeps_the_actions() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    settled(&gale, "api").await;
    assert!(clone_dir(&gale, "api").exists());

    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    assert!(!clone_dir(&gale, "api").exists(), "the Clone is gone");
    let (status, _) = get(&gale, "api").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let whats: Vec<_> = activity(&gale, "api")
        .await
        .iter()
        .map(|a| (a["what"].as_str().unwrap().to_owned(), a["actor"].clone()))
        .collect();
    assert_eq!(
        whats,
        [
            ("consumer_remove".to_owned(), json!("operator")),
            ("consumer_add".to_owned(), json!("operator")),
        ]
    );

    // Re-adding the same repo makes a new Consumer.
    let (status, again) = add(&gale, "acme/api").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(again["name"], "api");
    assert_eq!(settled(&gale, "api").await["clone"]["state"], "cloned");
}

#[tokio::test]
async fn removing_a_consumer_mid_clone_leaves_nothing_behind() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!clone_dir(&gale, "api").exists());
    assert_eq!(get(&gale, "api").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn removing_an_unknown_consumer_is_not_found() {
    let gale = TestGale::start().await;
    let res = gale
        .send_authed(request("DELETE", "/api/consumers/nope"))
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_cap_can_be_set_and_cleared() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let patch = |body: Value| request_json("PATCH", "/api/consumers/api", body);

    let res = gale.send_authed(patch(json!({ "cap": 2 }))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["cap"], 2);
    let res = gale.send_authed(patch(json!({ "cap": null }))).await;
    assert_eq!(body_json(res).await["cap"], Value::Null);
    for bad in [json!({ "cap": 0 }), json!({}), json!({ "cap": "x" })] {
        let res = gale.send_authed(patch(bad.clone())).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let whats: Vec<_> = activity(&gale, "api")
        .await
        .iter()
        .map(|a| a["what"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(whats, ["consumer_cap", "consumer_cap", "consumer_add"]);
    settled(&gale, "api").await;
}

#[tokio::test]
async fn a_clone_cut_short_by_a_restart_starts_again() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    settled(&gale, "api").await;
    // As a crash mid-clone leaves it: still cloning, with a partial Clone.
    gale.app
        .state()
        .store
        .call(|conn| conn.execute("UPDATE clones SET state = 'cloning', tip = NULL", []))
        .await
        .unwrap();
    std::fs::remove_file(clone_dir(&gale, "api").join("flake.nix")).unwrap();
    let gale = gale.restart().await;
    let consumer = settled(&gale, "api").await;
    assert_eq!(consumer["clone"]["state"], "cloned", "{consumer}");
}

#[tokio::test]
async fn the_state_stream_carries_consumers_and_forgets_removed_ones() {
    use gale::events::Item;

    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    settled(&gale, "api").await;
    let events = gale.app.state().events.clone();
    let has_api = |items: &[Item]| {
        items
            .iter()
            .any(|i| matches!(i, Item::Event(e) if e.kind.as_str() == "consumer" && e.key == "api"))
    };
    assert!(has_api(&events.subscribe(None).0));

    gale.send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    let last = events
        .subscribe(Some(0))
        .0
        .iter()
        .rev()
        .filter_map(|i| match i {
            Item::Event(e) if e.kind.as_str() == "consumer" => Some(e.data.clone()),
            _ => None,
        })
        .next()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&last).unwrap(),
        json!({ "name": "api", "removed": true })
    );
    assert!(
        !has_api(&events.subscribe(None).0),
        "a fresh stream never hears of it"
    );
}
