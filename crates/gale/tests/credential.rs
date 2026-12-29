//! The gale credential (R-SEC-5, R-SEC-7, G-3, ADR 0010).

mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use gale::actions::{self, Scope as ActionScope};
use gale::actor::Actor;
use gale::secrets::Secret;
use serde_json::{Value, json};
use support::github::{self, TOKEN};
use support::{TestGale, body_json, request, request_json};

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

async fn put(gale: &TestGale, body: Value) -> Value {
    let (status, view) = call(gale, "PUT", "/api/forges/github/credential", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

async fn post(gale: &TestGale, what: &str) -> Value {
    let (status, view) = call(
        gale,
        "POST",
        &format!("/api/forges/github/credential/{what}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

async fn gale_wide_actions(gale: &TestGale) -> Vec<actions::Action> {
    let mut acts = actions::list(&gale.app.state().store, ActionScope::GaleWide, 100)
        .await
        .unwrap();
    acts.reverse();
    acts
}

#[tokio::test]
async fn a_fresh_start_with_gh_logged_in_has_a_working_token_and_gh_token() {
    let gale = TestGale::start().await;

    let credential = get(&gale, "/api/forges/github/credential").await;
    assert_eq!(
        credential,
        json!({ "kind": "token", "from": "command", "command": "gh auth token", "status": "ok" })
    );
    let secrets = get(&gale, "/api/forges/github/secrets").await;
    assert_eq!(
        secrets["entries"],
        json!([{ "name": "GH_TOKEN", "kind": "command", "command": "gh auth token", "status": "ok" }])
    );
    let status = get(&gale, "/api/status").await;
    assert_eq!(status["credential"], credential);
    // gale asked GitHub with the token `gh auth token` printed.
    assert_eq!(gale.github.seen(), vec![TOKEN.to_owned()]);

    let whats: Vec<_> = gale_wide_actions(&gale)
        .await
        .into_iter()
        .map(|a| (a.actor, a.what))
        .collect();
    assert_eq!(
        whats,
        [
            (Actor::Gale, "credential_set".to_owned()),
            (Actor::Gale, "secret_set".to_owned()),
            (Actor::Gale, "credential_test".to_owned()),
            (Actor::Gale, "secret_test".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_fresh_start_without_gh_shows_why_the_credential_fails() {
    let gale = TestGale::start_with_gh(None).await;

    let credential = get(&gale, "/api/forges/github/credential").await;
    assert_eq!(credential["status"], "failed");
    assert_eq!(credential["reason"], "exit 1");
    assert_eq!(
        get(&gale, "/api/status").await["credential"]["status"],
        "failed"
    );
    assert!(gale.github.seen().is_empty());
}

#[tokio::test]
async fn the_first_start_fills_in_only_once() {
    let gale = TestGale::start().await;
    put(&gale, json!({ "kind": "token", "command": "printf pat" })).await;
    let res = gale
        .send_authed(request("DELETE", "/api/forges/github/secrets/GH_TOKEN"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let gale = gale.restart().await;

    assert_eq!(
        get(&gale, "/api/forges/github/credential").await["command"],
        "printf pat"
    );
    assert_eq!(
        get(&gale, "/api/forges/github/secrets").await["entries"],
        json!([])
    );
}

#[tokio::test]
async fn the_operator_can_set_a_command_or_a_value_and_test_it() {
    let gale = TestGale::start().await;
    gale.github.accept("ghp_from-a-command");
    gale.github.accept("ghp_pasted-value");

    let view = put(
        &gale,
        json!({ "kind": "token", "command": "printf %s ghp_from-a-command" }),
    )
    .await;
    assert_eq!(view["from"], "command");
    assert_eq!(view["status"], "untested");
    assert_eq!(post(&gale, "test").await["status"], "ok");

    let view = put(
        &gale,
        json!({ "kind": "token", "value": "ghp_pasted-value" }),
    )
    .await;
    assert_eq!(view["from"], "value");
    assert!(view.get("command").is_none(), "{view}");
    assert!(view["value_set_at"].is_string(), "{view}");
    assert_eq!(post(&gale, "refresh").await["status"], "ok");
    assert_eq!(
        gale.github.seen()[1..],
        ["ghp_from-a-command", "ghp_pasted-value"]
    );

    let operator: Vec<_> = gale_wide_actions(&gale)
        .await
        .into_iter()
        .filter(|a| a.actor == Actor::Operator)
        .map(|a| (a.what, a.detail))
        .collect();
    assert_eq!(
        operator,
        [
            (
                "credential_set".to_owned(),
                "Set the gale credential to a Token from the Command `printf %s ghp_from-a-command`."
                    .to_owned()
            ),
            (
                "credential_test".to_owned(),
                "Tested the gale credential: ok.".to_owned()
            ),
            (
                "credential_set".to_owned(),
                "Set the gale credential to a Token given as a new Value.".to_owned()
            ),
            (
                "credential_refresh".to_owned(),
                "Refreshed the gale credential: ok.".to_owned()
            ),
        ]
    );
}

#[tokio::test]
async fn a_token_github_rejects_fails_its_test() {
    let gale = TestGale::start().await;
    gale.github.reject(TOKEN);

    let view = post(&gale, "test").await;

    assert_eq!(view["status"], "failed");
    assert_eq!(view["reason"], "GitHub rejected the token (401)");
    assert_eq!(get(&gale, "/api/status").await["credential"], view);
}

#[tokio::test]
async fn bad_bodies_are_400s_that_do_not_quote_the_body() {
    let gale = TestGale::start().await;
    for body in [
        json!({}),
        json!({ "kind": "token" }),
        json!({ "kind": "app", "value": "ghp-secret-1" }),
        json!({ "kind": "token", "command": "x", "value": "ghp-secret-2" }),
        json!({ "kind": "token", "value": "" }),
        json!({ "kind": "token", "valu": "ghp-secret-3" }),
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
        assert!(!res.to_string().contains("ghp-secret"), "{res}");
    }
    assert_eq!(
        get(&gale, "/api/forges/github/credential").await["command"],
        "gh auth token"
    );
}

#[tokio::test]
async fn callers_get_the_same_token_for_every_owner() {
    let gale = TestGale::start().await;
    let credential = &gale.app.state().credential;

    let a = credential.token_for("codymikol").await.unwrap().unwrap();
    let b = credential.token_for("someone-else").await.unwrap().unwrap();

    assert_eq!(a.expose(), TOKEN);
    assert_eq!(a, b);
}

#[tokio::test]
async fn a_401_drops_the_token_and_re_resolves_it_once() {
    let gale = TestGale::start().await;
    let credential = &gale.app.state().credential;
    let old = credential.token_for("o").await.unwrap().unwrap();

    // The Operator rotated it: `gh auth token` now prints another.
    github::set_gh_token(&gale.bin, Some("gho_rotated"));
    // Held, so not re-resolved until GitHub says no.
    assert_eq!(credential.token_for("o").await.unwrap().unwrap(), old);

    let new = credential.rejected(&old).await.unwrap().unwrap();
    assert_eq!(new.expose(), "gho_rotated");
    assert_eq!(credential.token_for("o").await.unwrap().unwrap(), new);
    // A second caller reporting the old token gets the new one.
    assert_eq!(credential.rejected(&old).await.unwrap().unwrap(), new);
}

#[tokio::test]
async fn when_re_resolving_does_not_help_gale_stops_and_says_why() {
    let gale = TestGale::start().await;
    let credential = &gale.app.state().credential;
    let token = credential.token_for("o").await.unwrap().unwrap();

    // `gh auth token` still prints the token GitHub refused.
    let failure = credential.rejected(&token).await.unwrap().unwrap_err();

    assert_eq!(failure.reason(), "GitHub rejected the token (401)");
    let view = get(&gale, "/api/status").await["credential"].clone();
    assert_eq!(view["status"], "failed");
    assert_eq!(view["reason"], "GitHub rejected the token (401)");
    // No more resolving until the Operator acts…
    github::set_gh_token(&gale.bin, Some("gho_fixed"));
    assert!(credential.token_for("o").await.unwrap().is_err());
    // …such as a Test.
    gale.github.accept("gho_fixed");
    assert_eq!(post(&gale, "test").await["status"], "ok");
    assert_eq!(
        credential.token_for("o").await.unwrap().unwrap(),
        Secret::new("gho_fixed")
    );
}

#[tokio::test]
async fn an_edit_drops_the_held_token() {
    let gale = TestGale::start().await;
    let credential = &gale.app.state().credential;
    credential.token_for("o").await.unwrap().unwrap();

    put(&gale, json!({ "kind": "token", "command": "printf other" })).await;

    assert_eq!(
        credential.token_for("o").await.unwrap().unwrap().expose(),
        "other"
    );
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn a_token_expiring_within_a_week_raises_a_warning_in_status() {
    let gale = TestGale::start().await;
    let in_30_days = unix_now() + 30 * 86400;
    gale.github
        .expiration(&gale::github::format_expiration(in_30_days));

    let view = post(&gale, "test").await;
    assert_eq!(view["expires_at"], gale::github::rfc3339(in_30_days));
    assert!(view.get("warning").is_none(), "{view}");

    let in_3_days = unix_now() + 3 * 86400;
    gale.github
        .expiration(&gale::github::format_expiration(in_3_days));
    post(&gale, "test").await;

    let warning = get(&gale, "/api/status").await["credential"]["warning"].clone();
    let day = &gale::github::rfc3339(in_3_days)[..10];
    assert_eq!(
        warning,
        format!("The Token expires on {day}. Give gale a new one before then.")
    );
}

#[tokio::test]
async fn no_token_leaks_anywhere() {
    const PASTED: &str = "ghp_nf4-pasted-credential-5e1a";
    const PRINTED: &str = "gho_nf4-printed-credential-a07c";
    let gale = TestGale::start_with_gh(Some(PRINTED)).await;
    gale.github.accept(PRINTED);
    gale.github.accept(PASTED);
    let credential = &gale.app.state().credential;

    post(&gale, "test").await;
    post(&gale, "refresh").await;
    let t = credential.token_for("o").await.unwrap().unwrap();
    let _ = credential.rejected(&t).await.unwrap();
    put(&gale, json!({ "kind": "token", "value": PASTED })).await;
    post(&gale, "test").await;
    gale.github.reject(PASTED);
    post(&gale, "test").await;
    let bad = json!({ "kind": "token", "value": PASTED, "command": "x" });
    call(&gale, "PUT", "/api/forges/github/credential", Some(bad)).await;

    gale.assert_never_leaked(&[PASTED, PRINTED]).await;
}

#[tokio::test]
async fn a_credential_value_is_kept_with_the_forges_other_files() {
    let gale = TestGale::start().await;

    put(&gale, json!({ "kind": "token", "value": "ghp_pasted" })).await;

    let dir = gale
        .data_dir
        .path()
        .join(".gale/secrets/forges/github/credential");
    let mode = |p: &std::path::Path| p.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.join("token")), 0o600);
    assert_eq!(mode(&dir), 0o700);
}

#[tokio::test]
async fn setting_the_credential_fails_when_its_forge_row_is_missing() {
    let gale = TestGale::start().await;
    gale.app
        .state()
        .store
        .call(|conn| conn.execute("DELETE FROM forges WHERE name = 'github'", []))
        .await
        .unwrap();

    let (status, body) = call(
        &gale,
        "PUT",
        "/api/forges/github/credential",
        Some(json!({ "kind": "token", "command": "echo ghp_lost" })),
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
}
