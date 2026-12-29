//! Per-Consumer Secrets and the Forge credential (US-12; R-SEC-1, R-SEC-3,
//! R-SEC-6, ADR 0005): a Consumer's own entry wins over the gale-wide one,
//! and a broken one takes out only that Consumer.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::{log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

async fn call(
    gale: &TestGale,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = match body {
        Some(b) => request_json(method, uri, b),
        None => request(method, uri),
    };
    let res = gale.send_authed(req).await;
    let status = res.status();
    let bytes = support::body_bytes(res).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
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

/// Adds `acme/<name>` and waits for its Prepared revision.
async fn ready(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
    gale.git.consumer_repo(&repo);
    gale.github.repo(&repo);
    let (status, body) = call(
        gale,
        "POST",
        "/api/consumers",
        Some(json!({ "repo": repo })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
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
        FakeIssue::new(number, &format!("Issue {number}")).label(DISPATCH),
    );
}

async fn put(gale: &TestGale, consumer: &str, name: &str, body: Value) -> Value {
    let uri = format!("/api/consumers/{consumer}/secrets/{name}");
    let (status, entry) = call(gale, "PUT", &uri, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    entry
}

fn codes(consumer: &Value) -> Vec<String> {
    consumer["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_consumer_has_its_own_secrets_apart_from_the_gale_wide_ones() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    // The names its Runs use, for the Consumer panel's Secrets section.
    let api = get(&gale, "/api/consumers/api").await;
    assert_eq!(
        api["secret_names"],
        json!(["GH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"])
    );

    let entry = put(
        &gale,
        "api",
        "ANTHROPIC_API_KEY",
        json!({ "command": "echo k" }),
    )
    .await;
    assert_eq!(entry["name"], "ANTHROPIC_API_KEY");
    assert_eq!(entry["kind"], "command");

    let (status, snap) = call(&gale, "GET", "/api/consumers/api/secrets", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snap["scope"], "consumer:api");
    assert_eq!(snap["entries"].as_array().unwrap().len(), 1);
    // The gale-wide list is untouched.
    let gale_wide = get(&gale, "/api/secrets").await;
    assert!(
        !gale_wide.to_string().contains("ANTHROPIC_API_KEY"),
        "{gale_wide}"
    );

    let (status, tested) = call(
        &gale,
        "POST",
        "/api/consumers/api/secrets/ANTHROPIC_API_KEY/test",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tested["status"], "ok");
    let (status, _) = call(
        &gale,
        "POST",
        "/api/consumers/api/secrets/ANTHROPIC_API_KEY/refresh",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The Actions belong to the Consumer.
    let activity = get(&gale, "/api/activity?consumer=api").await;
    let whats: Vec<&str> = activity["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["what"].as_str().unwrap())
        .collect();
    assert!(whats.contains(&"secret_set"), "{whats:?}");
    assert!(whats.contains(&"secret_test"), "{whats:?}");

    let (status, _) = call(
        &gale,
        "DELETE",
        "/api/consumers/api/secrets/ANTHROPIC_API_KEY",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let snap = get(&gale, "/api/consumers/api/secrets").await;
    assert_eq!(snap["entries"], json!([]));
}

#[tokio::test]
async fn an_unknown_consumer_has_no_secrets() {
    let gale = TestGale::start().await;
    for (method, uri, body) in [
        ("GET", "/api/consumers/nope/secrets", None),
        (
            "PUT",
            "/api/consumers/nope/secrets/GH_TOKEN",
            Some(json!({ "command": "echo x" })),
        ),
        ("DELETE", "/api/consumers/nope/secrets/GH_TOKEN", None),
        ("POST", "/api/consumers/nope/secrets/GH_TOKEN/test", None),
    ] {
        let (status, body) = call(&gale, method, uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        assert_eq!(body["error"]["code"], "not_found");
    }
}

#[tokio::test]
async fn a_failing_consumer_command_makes_only_that_consumer_secrets_unavailable() {
    let gale = TestGale::start_tuned(|_, o| o.admit = true).await;
    ready(&gale, "api").await;
    ready(&gale, "web").await;
    eligible(&gale, "api", 3);
    eligible(&gale, "web", 4);
    put(
        &gale,
        "api",
        "ANTHROPIC_API_KEY",
        json!({ "command": "exit 1" }),
    )
    .await;

    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;

    let api = get(&gale, "/api/consumers/api").await;
    assert_eq!(
        codes(&api).first().map(String::as_str),
        Some("secrets_unavailable"),
        "{api}"
    );
    let sentence = api["conditions"][0]["sentence"].as_str().unwrap();
    assert!(sentence.contains("ANTHROPIC_API_KEY"), "{sentence}");
    assert!(sentence.contains("exit 1"), "{sentence}");
    let web = get(&gale, "/api/consumers/web").await;
    assert!(
        !codes(&web).contains(&"secrets_unavailable".to_owned()),
        "{web}"
    );
    // web's issue launched; api's issue was not touched.
    until(&gale, "/api/runs", "web's Run", |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["consumer"] == "web")
    })
    .await;
    let runs = get(&gale, "/api/runs?consumer=api").await;
    assert_eq!(runs["runs"], json!([]), "{runs}");
    assert!(!log(&gale.bin).contains("-- dispatch 3"));

    // Fixing it clears the condition on the next pass, and api launches.
    put(
        &gale,
        "api",
        "ANTHROPIC_API_KEY",
        json!({ "command": "echo fixed" }),
    )
    .await;
    gale.app.state().admission.pass().await;
    let api = get(&gale, "/api/consumers/api").await;
    assert!(
        !codes(&api).contains(&"secrets_unavailable".to_owned()),
        "{api}"
    );
    until(&gale, "/api/runs?consumer=api", "api's Run", |p| {
        !p["runs"].as_array().unwrap().is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_consumer_with_nothing_to_launch_still_shows_and_clears_the_condition() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    put(&gale, "api", "GH_TOKEN", json!({ "command": "exit 4" })).await;

    gale.app.state().admission.pass().await;
    let api = get(&gale, "/api/consumers/api").await;
    assert_eq!(codes(&api)[0], "secrets_unavailable", "{api}");

    let (status, _) = call(&gale, "DELETE", "/api/consumers/api/secrets/GH_TOKEN", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    gale.app.state().admission.pass().await;
    let api = get(&gale, "/api/consumers/api").await;
    assert!(
        !codes(&api).contains(&"secrets_unavailable".to_owned()),
        "{api}"
    );
}

#[tokio::test]
async fn a_consumer_gh_token_is_used_for_its_runs_and_fetches() {
    let gale = TestGale::start_tuned(|_, o| o.admit = true).await;
    ready(&gale, "api").await;
    let own = "gho_consumer-own-token";
    gale.git.accept(own);
    put(&gale, "api", "GH_TOKEN", json!({ "value": own })).await;
    set_dispatch(
        &gale.bin,
        "printf '%s' \"$GH_TOKEN\" > \"$FAKE_BIN/gh-token-$FAKE_ISSUE\"\n\
         report '{\"event\":\"box\",\"issue\":\"'$FAKE_ISSUE'\",\"phase\":\"initial\"}'\n\
         report '{\"event\":\"settled\",\"issue\":\"'$FAKE_ISSUE'\",\"state\":\"complete\"}'\n\
         exit 0\n",
    );

    // A fetch: the default branch moves.
    let tip = gale.git.push("acme/api", "README.md", "moved");
    gale.github.set_oid("acme/api", &tip);
    eligible(&gale, "api", 8);
    let seen_before = gale.git.seen().len();
    gale.app.state().poller.poll_now().await;
    let seen: Vec<String> = gale.git.seen()[seen_before..].to_vec();
    assert!(!seen.is_empty(), "no fetch happened");
    assert!(seen.iter().all(|p| p == own), "{seen:?}");

    gale.app.state().admission.pass().await;
    let file = gale.bin.join("gh-token-8");
    for _ in 0..400 {
        if file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), own);
}

/// NF-4 (AC 13, third bullet) for per-Consumer Secrets: a Value, a working
/// Command and a failing one, set, tested, resolved for a Run and shown on
/// the Consumer, never appear in a response, event, log line or file.
#[tokio::test]
async fn no_consumer_secret_value_or_output_leaks_anywhere() {
    const VALUE: &str = "nf4-consumer-value-5b7a";
    const STDOUT: &str = "nf4-consumer-stdout-e21d";
    const FAILING: &str = "nf4-consumer-failing-0c94";
    // Commands that print a marker without containing it.
    let printing = |marker: &str, then: &str| {
        let (a, b) = marker.split_at(4);
        json!({ "command": format!("printf '%s%s' '{a}' '{b}'; printf '%s%s' '{a}' '{b}' >&2; {then}") })
    };
    let gale = TestGale::start_tuned(|_, o| o.admit = true).await;
    ready(&gale, "api").await;
    ready(&gale, "web").await;
    eligible(&gale, "api", 5);
    gale.git.accept(STDOUT);
    put(&gale, "api", "GH_TOKEN", printing(STDOUT, "true")).await;
    put(&gale, "api", "ANTHROPIC_API_KEY", json!({ "value": VALUE })).await;
    put(&gale, "web", "GH_TOKEN", printing(FAILING, "exit 1")).await;
    for (consumer, name) in [
        ("api", "GH_TOKEN"),
        ("api", "ANTHROPIC_API_KEY"),
        ("web", "GH_TOKEN"),
    ] {
        for what in ["test", "refresh"] {
            let uri = format!("/api/consumers/{consumer}/secrets/{name}/{what}");
            let (status, _) = call(&gale, "POST", &uri, None).await;
            assert_eq!(status, StatusCode::OK);
        }
    }
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
    until(&gale, "/api/runs?consumer=api", "api's Run", |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["live"] == false)
    })
    .await;
    let bad = json!({ "value": format!("{VALUE}-bad"), "command": "x" });
    let (status, _) = call(
        &gale,
        "PUT",
        "/api/consumers/api/secrets/ANTHROPIC_API_KEY",
        Some(bad),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for path in [
        "/api/consumers/api/secrets",
        "/api/consumers/web/secrets",
        "/api/consumers/api",
        "/api/consumers/web",
    ] {
        get(&gale, path).await;
    }
    let web = get(&gale, "/api/consumers/web").await;
    assert_eq!(codes(&web)[0], "secrets_unavailable", "{web}");

    gale.assert_never_leaked(&[VALUE, STDOUT, FAILING]).await;
}

#[tokio::test]
async fn a_consumer_scope_is_on_the_stream_after_a_restart() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    put(
        &gale,
        "api",
        "ANTHROPIC_API_KEY",
        json!({ "command": "echo k" }),
    )
    .await;

    let gale = gale.restart().await;

    let (backlog, _rx) = gale.app.state().events.subscribe(None);
    let found = backlog.iter().any(|i| {
        matches!(i, gale::events::Item::Event(e)
            if e.kind.as_str() == "secrets" && e.key == "consumer:api")
    });
    assert!(found, "no consumer:api secrets snapshot after a restart");
}

#[tokio::test]
async fn a_failing_own_gh_token_stops_fetches_and_says_so() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    put(&gale, "api", "GH_TOKEN", json!({ "command": "exit 3" })).await;
    let tip = gale.git.push("acme/api", "README.md", "moved");
    gale.github.set_oid("acme/api", &tip);
    let seen_before = gale.git.seen().len();

    gale.app.state().poller.poll_now().await;

    assert_eq!(gale.git.seen().len(), seen_before, "it fetched");
    let api = get(&gale, "/api/consumers/api").await;
    assert_eq!(codes(&api)[0], "secrets_unavailable", "{api}");
    let sentence = api["conditions"][0]["sentence"].as_str().unwrap();
    assert!(sentence.contains("api's own GH_TOKEN"), "{sentence}");
    assert_ne!(api["clone"]["tip"], tip.as_str());

    // Fixed, the next pass clears it and the next poll fetches.
    put(
        &gale,
        "api",
        "GH_TOKEN",
        json!({ "value": support::github::TOKEN }),
    )
    .await;
    gale.app.state().admission.pass().await;
    gale.app.state().poller.poll_now().await;
    until(&gale, "/api/consumers/api", "the new tip", |c| {
        c["clone"]["tip"] == tip.as_str()
    })
    .await;
}

#[tokio::test]
async fn a_failing_forge_gh_token_is_named_as_the_github_forges() {
    let gale = TestGale::start().await;
    ready(&gale, "api").await;
    let (status, entry) = call(
        &gale,
        "PUT",
        "/api/forges/github/secrets/GH_TOKEN",
        Some(json!({ "command": "exit 3" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");

    let tip = gale.git.push("acme/api", "README.md", "moved");
    gale.github.set_oid("acme/api", &tip);

    gale.app.state().poller.poll_now().await;

    let api = get(&gale, "/api/consumers/api").await;
    let sentence = api["conditions"][0]["sentence"].as_str().unwrap();
    assert!(
        sentence.contains("the GitHub Forge's GH_TOKEN"),
        "{sentence}"
    );
}
