//! Gale-wide Secrets (R-SEC-1, R-SEC-2, R-SEC-4, ADR 0005).

mod support;

use axum::http::StatusCode;
use gale::events::{Item, Kind};
use gale::secrets::{Name, Scope, SecretsError};
use serde_json::{Value, json};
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

async fn entries(gale: &TestGale) -> Vec<Value> {
    let (status, body) = call(gale, "GET", "/api/secrets", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["scope"], "gale");
    body["entries"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_command_secret_can_be_added_and_listed() {
    let gale = TestGale::start().await;

    let (status, entry) = call(
        &gale,
        "PUT",
        "/api/secrets/API_KEY",
        Some(json!({ "command": "gh auth token" })),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["name"], "API_KEY");
    assert_eq!(entry["kind"], "command");
    assert_eq!(entry["command"], "gh auth token");
    assert_eq!(entry["status"], "untested");
    assert_eq!(entries(&gale).await, vec![entry]);
}

async fn put(gale: &TestGale, name: &str, body: Value) -> Value {
    let (status, entry) = call(gale, "PUT", &format!("/api/secrets/{name}"), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    entry
}

async fn post(gale: &TestGale, name: &str, what: &str) -> Value {
    let (status, entry) = call(gale, "POST", &format!("/api/secrets/{name}/{what}"), None).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    entry
}

#[tokio::test]
async fn testing_a_working_command_reports_ok_without_its_output() {
    let gale = TestGale::start().await;
    put(
        &gale,
        "API_KEY",
        json!({ "command": "printf 'sk-%s' working-output" }),
    )
    .await;

    let entry = post(&gale, "API_KEY", "test").await;

    assert_eq!(entry["status"], "ok");
    assert!(entry.get("reason").is_none(), "{entry}");
    assert!(!entry.to_string().contains("sk-working-output"), "{entry}");
}

#[tokio::test]
async fn testing_a_failing_command_reports_a_reason_gale_wrote() {
    let gale = TestGale::start().await;
    for (command, reason) in [
        (
            "printf 'leaked-%s' stdout; printf 'leaked-%s' stderr >&2; exit 1",
            "exit 1",
        ),
        ("exit 3", "exit 3"),
        ("printf '\\n'", "empty output"),
        ("true", "empty output"),
    ] {
        put(&gale, "API_KEY", json!({ "command": command })).await;

        let entry = post(&gale, "API_KEY", "test").await;

        assert_eq!(entry["status"], "failed", "{command}");
        assert_eq!(entry["reason"], reason, "{command}");
        assert!(!entry.to_string().contains("leaked-std"), "{entry}");
    }
}

#[tokio::test]
async fn refresh_reresolves_like_test() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "command": "exit 1" })).await;

    let entry = post(&gale, "API_KEY", "refresh").await;

    assert_eq!(entry["status"], "failed");
    assert_eq!(entry["reason"], "exit 1");
}

#[tokio::test]
async fn editing_a_command_replaces_it_and_resets_its_status() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "command": "exit 1" })).await;
    post(&gale, "API_KEY", "test").await;

    let entry = put(&gale, "API_KEY", json!({ "command": "echo fixed" })).await;

    assert_eq!(entry["command"], "echo fixed");
    assert_eq!(entry["status"], "untested");
    assert_eq!(post(&gale, "API_KEY", "test").await["status"], "ok");
}

#[tokio::test]
async fn a_value_can_be_set_and_replaced_but_never_read_back() {
    let gale = TestGale::start().await;

    let entry = put(&gale, "API_KEY", json!({ "value": "sk-first-value" })).await;
    assert_eq!(entry["kind"], "value");
    assert!(
        entry["value_set_at"].as_str().unwrap().ends_with('Z'),
        "{entry}"
    );
    assert!(entry.get("command").is_none(), "{entry}");
    let replaced = put(&gale, "API_KEY", json!({ "value": "sk-second-value" })).await;
    let tested = post(&gale, "API_KEY", "test").await;

    assert_eq!(tested["status"], "ok");
    let all = format!("{entry}{replaced}{tested}{:?}", entries(&gale).await);
    assert!(!all.contains("sk-first-value"), "{all}");
    assert!(!all.contains("sk-second-value"), "{all}");
}

#[tokio::test]
async fn a_value_lives_only_in_a_0600_file_under_secrets() {
    use std::os::unix::fs::PermissionsExt;
    let gale = TestGale::start().await;

    put(&gale, "API_KEY", json!({ "value": "sk-on-disk" })).await;

    let dir = gale.app.data_dir().secrets_dir();
    let file = dir.join("gale").join("API_KEY");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "sk-on-disk");
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join("gale")), 0o700);
}

#[tokio::test]
async fn switching_a_value_to_a_command_removes_the_file() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "value": "sk-gone" })).await;

    let entry = put(&gale, "API_KEY", json!({ "command": "echo x" })).await;

    assert_eq!(entry["kind"], "command");
    assert!(entry.get("value_set_at").is_none(), "{entry}");
    let file = gale.app.data_dir().secrets_dir().join("gale/API_KEY");
    assert!(!file.exists());
}

#[tokio::test]
async fn deleting_removes_the_entry_and_its_value_file() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "value": "sk-deleted" })).await;
    put(&gale, "OTHER", json!({ "command": "echo x" })).await;

    let res = gale
        .send_authed(request("DELETE", "/api/secrets/API_KEY"))
        .await;

    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let names: Vec<_> = entries(&gale)
        .await
        .iter()
        .map(|e| e["name"].clone())
        .collect();
    assert_eq!(names, vec![json!("OTHER")]);
    assert!(
        !gale
            .app
            .data_dir()
            .secrets_dir()
            .join("gale/API_KEY")
            .exists()
    );
    let (status, _) = call(&gale, "POST", "/api/secrets/API_KEY/test", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bad_names_and_bodies_are_400s_that_do_not_quote_the_body() {
    let gale = TestGale::start().await;
    for name in ["lower", "1ST", "HAS-DASH"] {
        let uri = format!("/api/secrets/{name}");
        let (status, body) = call(&gale, "PUT", &uri, Some(json!({"command": "x"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
        assert_eq!(body["error"]["code"], "bad_name");
    }
    for body in [
        json!({}),
        json!({ "command": "x", "value": "sk-both" }),
        json!({ "value": "" }),
        json!({ "command": "  " }),
        json!({ "valu": "sk-typo" }),
        json!({ "value": 5 }),
    ] {
        let (status, res) = call(&gale, "PUT", "/api/secrets/API_KEY", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(res["error"]["code"], "bad_body");
        assert!(!res.to_string().contains("sk-"), "{res}");
    }
    // Nothing was stored.
    let names: Vec<_> = entries(&gale)
        .await
        .iter()
        .map(|e| e["name"].clone())
        .collect();
    assert_eq!(names, Vec::<Value>::new());
}

#[tokio::test]
async fn each_change_is_recorded_as_an_operator_action() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "command": "echo x" })).await;
    put(&gale, "API_KEY", json!({ "value": "sk-not-in-actions" })).await;
    post(&gale, "API_KEY", "test").await;
    post(&gale, "API_KEY", "refresh").await;
    gale.send_authed(request("DELETE", "/api/secrets/API_KEY"))
        .await;

    let rows: Vec<(String, Option<String>, String, String)> = gale
        .app
        .state()
        .store
        .call(|c| {
            // gale's own first-start Actions (R-SEC-7) are left out.
            c.prepare(
                "SELECT actor, consumer, what, detail FROM actions \
                 WHERE actor = 'operator' ORDER BY id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect()
        })
        .await
        .unwrap();

    let whats: Vec<_> = rows.iter().map(|r| r.2.as_str()).collect();
    assert_eq!(
        whats,
        [
            "secret_set",
            "secret_set",
            "secret_test",
            "secret_refresh",
            "secret_delete"
        ]
    );
    assert!(rows.iter().all(|r| r.0 == "operator" && r.1.is_none()));
    assert!(
        rows[0].3.contains("API_KEY") && rows[0].3.contains("echo x"),
        "{}",
        rows[0].3
    );
    assert!(rows.iter().all(|r| !r.3.contains("sk-not-in-actions")));
}

fn api_key() -> Name {
    Name::parse("API_KEY").unwrap()
}

/// A Command that counts its runs in `file` and prints `value`.
fn counting(file: &std::path::Path, value: &str) -> Value {
    json!({ "command": format!("echo run >> '{}'; echo {value}", file.display()) })
}

fn runs(file: &std::path::Path) -> usize {
    std::fs::read_to_string(file).map_or(0, |s| s.lines().count())
}

#[tokio::test]
async fn a_resolved_value_is_cached_until_test_refresh_or_edit() {
    let gale = TestGale::start().await;
    let secrets = &gale.app.state().secrets;
    let count = gale.data_dir.path().join("count");
    put(&gale, "API_KEY", counting(&count, "first")).await;

    let a = secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();
    let b = secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (a.expose(), b.expose(), runs(&count)),
        ("first", "first", 1)
    );

    post(&gale, "API_KEY", "test").await;
    secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(runs(&count), 2);
    post(&gale, "API_KEY", "refresh").await;
    assert_eq!(runs(&count), 3);

    put(&gale, "API_KEY", counting(&count, "second")).await;
    let c = secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((c.expose(), runs(&count)), ("second", 4));

    secrets.forget(&Scope::Gale, &api_key());
    secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(runs(&count), 5);
}

#[tokio::test]
async fn resolving_a_value_reads_its_file() {
    let gale = TestGale::start().await;
    put(&gale, "API_KEY", json!({ "value": "sk-from-file" })).await;

    let v = gale
        .app
        .state()
        .secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(v.expose(), "sk-from-file");
    assert_eq!(format!("{v:?}"), "Secret(<redacted>)");
}

#[tokio::test]
async fn a_command_that_hangs_times_out_and_is_killed_with_its_children() {
    let gale = TestGale::start().await;
    let pid_file = gale.data_dir.path().join("pid");
    let command = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
    put(&gale, "API_KEY", json!({ "command": command })).await;
    let secrets = gale
        .app
        .state()
        .secrets
        .clone()
        .with_timeout(std::time::Duration::from_millis(300));

    let started = std::time::Instant::now();
    let failure = secrets
        .resolve(&Scope::Gale, &api_key())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(failure.reason(), "timed out");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let proc = std::path::PathBuf::from(format!("/proc/{}", pid.trim()));
    for _ in 0..50 {
        if !proc.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the Command's child {} is still running", pid.trim());
}

#[tokio::test]
async fn resolving_an_unknown_name_is_not_found() {
    let gale = TestGale::start().await;
    let r = gale
        .app
        .state()
        .secrets
        .resolve(&Scope::Gale, &api_key())
        .await;
    assert!(matches!(r, Err(SecretsError::NotFound)), "{r:?}");
}

#[tokio::test]
async fn the_state_stream_carries_the_gale_wide_snapshot() {
    let gale = TestGale::start().await;
    let events = &gale.app.state().events;
    let (backlog, mut rx) = events.subscribe(None);
    let first = backlog
        .iter()
        .find_map(|i| match i {
            Item::Event(e) if e.kind == Kind::Secrets => Some(e.clone()),
            _ => None,
        })
        .expect("a secrets snapshot at boot");
    assert_eq!(first.key, "gale");
    assert_eq!(
        serde_json::from_str::<Value>(&first.data).unwrap(),
        json!({ "scope": "gale", "entries": [] })
    );
    let forge = backlog
        .iter()
        .find_map(|i| match i {
            Item::Event(e) if e.key == "forge:github" => Some(e.clone()),
            _ => None,
        })
        .expect("a forge:github snapshot at boot");
    assert_eq!(
        serde_json::from_str::<Value>(&forge.data).unwrap(),
        json!({ "scope": "forge:github", "entries": [
            { "name": "GH_TOKEN", "kind": "command", "command": "gh auth token", "status": "ok" }
        ] })
    );

    put(&gale, "API_KEY", json!({ "command": "exit 2" })).await;
    let added = rx.recv().await.unwrap();
    post(&gale, "API_KEY", "test").await;
    let failed = rx.recv().await.unwrap();

    assert_eq!((added.kind, added.key.as_str()), (Kind::Secrets, "gale"));
    let failed: Value = serde_json::from_str(&failed.data).unwrap();
    assert_eq!(failed["entries"][0]["name"], "API_KEY");
    assert_eq!(failed["entries"][0]["status"], "failed");
    assert_eq!(failed["entries"][0]["reason"], "exit 2");
}
