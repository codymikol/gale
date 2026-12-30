//! The GitHub App as the gale credential (US-3, R-SEC-5, R-SEC-6, R-POL-1,
//! R-SUP-1, ADR 0010, AC 14).

mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::{APP_KEY_PEM, FakeIssue};
use support::nix::{log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

const APP_ID: u64 = 42;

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
    (status, body_json(res).await)
}

async fn get(gale: &TestGale, uri: &str) -> Value {
    let (status, body) = call(gale, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn ok(gale: &TestGale, method: &str, uri: &str, body: Option<Value>) -> Value {
    let (status, res) = call(gale, method, uri, body).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    res
}

/// Sets the gale credential to the fixture App, given its key as a Value.
async fn use_app(gale: &TestGale) -> Value {
    ok(
        gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "app", "app_id": APP_ID, "value": APP_KEY_PEM })),
    )
    .await
}

/// A gale whose credential is the App `gale-bot`, installed for `acme`.
async fn app_gale(tune: impl FnOnce(&std::path::Path, &mut gale::app::Options)) -> (TestGale, u64) {
    let gale = TestGale::start_tuned(tune).await;
    gale.github.app(APP_ID, "gale-bot");
    let installation = gale.github.install("acme");
    use_app(&gale).await;
    ok(&gale, "POST", "/api/forges/github/credential/refresh", None).await;
    (gale, installation)
}

#[tokio::test]
async fn an_app_lists_its_installations_on_refresh() {
    let gale = TestGale::start().await;
    gale.github.app(APP_ID, "gale-bot");
    let id = gale.github.install("acme");

    let set = use_app(&gale).await;
    assert_eq!(set["kind"], "app");
    assert_eq!(set["app_id"], APP_ID);
    assert_eq!(set["from"], "value");
    assert_eq!(set["status"], "untested");
    assert!(set["value_set_at"].is_string());

    let view = ok(&gale, "POST", "/api/forges/github/credential/refresh", None).await;
    assert_eq!(view["status"], "ok", "{view}");
    assert_eq!(view["bot"], "gale-bot[bot]");
    assert_eq!(
        view["installations"],
        json!([{ "id": id, "owner": "acme", "token": "ok", "requests_left": 4990 }])
    );
    assert_eq!(gale.forge("github").await["credential"], view);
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

/// Adds `repo` as a Consumer and waits for its Prepared revision.
async fn add(gale: &TestGale, repo: &str) {
    gale.git.consumer_repo(repo);
    gale.github.repo(repo);
    let (status, body) = call(
        gale,
        "POST",
        "/api/consumers",
        Some(json!({ "repo": repo })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let name = repo.split('/').nth(1).unwrap();
    until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await;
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
async fn polling_uses_each_installation_and_an_owner_with_none_is_unreachable() {
    let (gale, _) = app_gale(|_, _| {}).await;
    gale.git.accept_installation_tokens();
    add(&gale, "acme/api").await;
    add(&gale, "other/web").await;
    // The acme Clone came with the installation's token; other has none,
    // so its Clone used the GitHub Forge's GH_TOKEN.
    assert!(
        gale.git.seen().iter().any(|p| p.starts_with("ghs_fake-")),
        "{:?}",
        gale.git.seen()
    );

    gale.github.clear_queries();
    gale.app.state().poller.poll_now().await;

    let polled: Vec<String> = gale
        .github
        .queries()
        .iter()
        .filter(|q| q.op == "Poll")
        .flat_map(|q| q.repos())
        .collect();
    assert_eq!(polled, vec!["acme/api".to_owned()]);
    let api = get(&gale, "/api/consumers/api").await;
    assert!(!codes(&api).contains(&"unreachable".to_owned()), "{api}");
    let web = get(&gale, "/api/consumers/web").await;
    assert_eq!(codes(&web)[0], "unreachable", "{web}");
    let sentence = web["conditions"][0]["sentence"].as_str().unwrap();
    assert!(sentence.contains("no installation for other"), "{sentence}");
    assert!(sentence.ends_with("in Settings → Forges."), "{sentence}");
}

#[tokio::test]
async fn neither_the_private_key_nor_an_installation_token_leaks() {
    let (gale, installation) = app_gale(|_, _| {}).await;
    gale.git.accept_installation_tokens();
    add(&gale, "acme/api").await;
    gale.app.state().poller.poll_now().await;
    // The key again, from a Command this time.
    let key_file = gale.bin.join("app-key.pem");
    std::fs::write(&key_file, APP_KEY_PEM).unwrap();
    ok(
        &gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "app", "app_id": APP_ID, "command": format!("cat {}", key_file.display()) })),
    )
    .await;
    let view = ok(&gale, "POST", "/api/forges/github/credential/test", None).await;
    assert_eq!(view["status"], "ok", "{view}");
    assert_eq!(view["from"], "command");
    gale.app.state().poller.poll_now().await;

    let token = std::fs::read_to_string(
        gale.app
            .data_dir()
            .root()
            .join("tokens")
            .join(installation.to_string()),
    )
    .unwrap();
    let key_lines: Vec<&str> = APP_KEY_PEM
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    gale.assert_never_leaked(&[key_lines[1], key_lines[10], &token])
        .await;
}

#[tokio::test]
async fn an_app_needs_its_id_and_a_key_and_keeps_the_key_on_an_id_change() {
    let gale = TestGale::start().await;
    for body in [
        json!({ "kind": "app", "value": "-----BEGIN RSA PRIVATE KEY-----" }),
        json!({ "kind": "app", "app_id": 0, "value": "k" }),
        json!({ "kind": "app", "app_id": APP_ID }),
        json!({ "kind": "token", "app_id": APP_ID, "value": "ghp-x" }),
    ] {
        let (status, res) = call(
            &gale,
            "PUT",
            "/api/forges/github/credential",
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(res["error"]["code"], "bad_body");
        assert!(!res.to_string().contains("PRIVATE"), "{res}");
    }

    gale.github.app(7, "other-bot");
    use_app(&gale).await;
    let view = ok(
        &gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "app", "app_id": 7 })),
    )
    .await;
    assert_eq!(view["app_id"], 7);
    assert_eq!(view["from"], "value");
    let view = ok(&gale, "POST", "/api/forges/github/credential/test", None).await;
    assert_eq!(view["status"], "ok", "{view}");
    assert_eq!(view["bot"], "other-bot[bot]");
    assert_eq!(view["installations"], json!([]));
}

#[tokio::test]
async fn a_wrong_key_fails_the_test_with_words_gale_wrote() {
    let gale = TestGale::start().await;
    gale.github.app(APP_ID, "gale-bot");
    ok(
        &gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "app", "app_id": APP_ID, "value": "not a key" })),
    )
    .await;
    let view = ok(&gale, "POST", "/api/forges/github/credential/test", None).await;
    assert_eq!(view["status"], "failed");
    assert_eq!(
        view["reason"],
        "the private key is not an RSA key in PEM form"
    );

    // The right key for another App: GitHub refuses the JWT.
    ok(
        &gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "app", "app_id": 99, "value": APP_KEY_PEM })),
    )
    .await;
    let view = ok(&gale, "POST", "/api/forges/github/credential/test", None).await;
    assert_eq!(view["status"], "failed");
    assert_eq!(
        view["reason"],
        "GitHub rejected the App's ID or private key (401)"
    );
    // Polling stops for all of gale until it works.
    let forge = gale.forge("github").await;
    assert_eq!(forge["credential"]["status"], "failed");
}

#[tokio::test]
async fn refresh_finds_a_new_installation_and_clears_unreachable() {
    let gale = TestGale::start().await;
    gale.github.app(APP_ID, "gale-bot");
    gale.github.install("acme");
    use_app(&gale).await;
    ok(&gale, "POST", "/api/forges/github/credential/refresh", None).await;
    gale.git.accept_installation_tokens();
    add(&gale, "other/web").await;
    gale.app.state().poller.poll_now().await;
    assert_eq!(
        codes(&get(&gale, "/api/consumers/web").await)[0],
        "unreachable"
    );

    gale.github.install("other");
    let view = ok(&gale, "POST", "/api/forges/github/credential/refresh", None).await;
    assert_eq!(view["installations"].as_array().unwrap().len(), 2, "{view}");
    gale.app.state().poller.poll_now().await;

    let web = get(&gale, "/api/consumers/web").await;
    assert!(!codes(&web).contains(&"unreachable".to_owned()), "{web}");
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

#[tokio::test]
async fn an_app_backed_run_pushes_with_the_installation_token_and_a_re_minted_refresh_file() {
    let (gale, installation) = app_gale(|_, o| {
        o.admit = true;
        o.remint_after = Duration::ZERO;
    })
    .await;
    gale.git.accept_installation_tokens();
    add(&gale, "acme/api").await;
    set_dispatch(
        &gale.bin,
        r#"
printf '%s' "$GH_TOKEN" > "$FAKE_BIN/gh-token-seen"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    let end = gale.bin.join("gate-7-end");
    std::fs::write(&end, "").unwrap();
    gale.github.issue(
        "acme/api",
        FakeIssue::new(7, "Issue 7").label("agent-ready"),
    );

    gale.app.state().poller.poll_now().await;
    until_run(&gale, 7, "a running Run", |r| r["state"] == "running").await;

    let file = gale
        .app
        .data_dir()
        .root()
        .join("tokens")
        .join(installation.to_string());
    let launched = log(&gale.bin);
    assert!(
        launched.contains(&format!("--gh-token-refresh-file {}", file.display())),
        "{launched}"
    );
    let seen = std::fs::read_to_string(gale.bin.join("gh-token-seen")).unwrap();
    assert!(
        seen.starts_with(&format!("ghs_fake-{installation}-")),
        "{seen}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), seen);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // gale re-mints while the Run lives: the refresh file follows.
    gale.app.state().credential.maintain().await.unwrap();
    let now = std::fs::read_to_string(&file).unwrap();
    assert!(
        now.starts_with(&format!("ghs_fake-{installation}-")),
        "{now}"
    );
    assert_ne!(now, seen);

    // A failed mint keeps the last good token.
    gale.github.fail_mints(true);
    gale.app.state().credential.maintain().await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), now);
    let view = get(&gale, "/api/forges/github/credential").await;
    assert_eq!(view["installations"][0]["token"], "failed", "{view}");

    std::fs::remove_file(&end).unwrap();
    until_run(&gale, 7, "a settled Run", |r| r["state"] == "settled").await;
}
