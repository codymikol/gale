//! NF-4 and R-SEC-4: no response, event, log line or the SQLite file holds
//! a Secret value or a command's output. See `support/leaks.rs`.

mod support;

use axum::http::StatusCode;
use gale::secrets::{Name, Scope};
use serde_json::{Value, json};
use support::{TestGale, request, request_json};

const VALUE: &str = "nf4-planted-value-6f1c";
const FORGE_VALUE: &str = "nf4-forge-value-5d2a";
const STDOUT: &str = "nf4-command-stdout-91ab";
const STDERR: &str = "nf4-command-stderr-27de";
const FAILING_STDOUT: &str = "nf4-failing-stdout-c3e0";

async fn send(gale: &TestGale, method: &str, uri: &str, body: Option<Value>) -> StatusCode {
    let req = match body {
        Some(b) => request_json(method, uri, b),
        None => request(method, uri),
    };
    gale.send_authed(req).await.status()
}

/// A Command that prints `out`, split so the Command text itself does not
/// contain the marker.
fn printing(out: &str, then: &str) -> Value {
    let (a, b) = out.split_at(4);
    json!({ "command": format!("printf '%s%s' '{a}' '{b}'; printf '%s%s' '{}' '{}' >&2; {then}", &STDERR[..4], &STDERR[4..]) })
}

#[tokio::test]
async fn no_secret_value_or_command_output_leaks_anywhere() {
    let gale = TestGale::start().await;
    let secrets = &gale.app.state().secrets;

    // A Value, set, replaced, tested and resolved.
    for v in [format!("{VALUE}-old"), VALUE.to_owned()] {
        let s = send(
            &gale,
            "PUT",
            "/api/secrets/API_KEY",
            Some(json!({ "value": v })),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    // The `forge:github` scope holds only GH_TOKEN.
    let uri = "/api/forges/github/secrets/GH_TOKEN";
    let s = send(&gale, "PUT", uri, Some(json!({ "value": FORGE_VALUE }))).await;
    assert_eq!(s, StatusCode::OK);
    for what in ["test", "refresh"] {
        assert_eq!(
            send(&gale, "POST", &format!("{uri}/{what}"), None).await,
            StatusCode::OK
        );
    }
    let v = secrets
        .resolve(&Scope::github(), &Name::parse("GH_TOKEN").unwrap())
        .await;
    assert_eq!(v.unwrap().unwrap().expose(), FORGE_VALUE);

    // A working Command and a failing one, both printing to stderr too.
    let s = send(
        &gale,
        "PUT",
        "/api/secrets/WORKING",
        Some(printing(STDOUT, "true")),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let s = send(
        &gale,
        "PUT",
        "/api/secrets/BROKEN",
        Some(printing(FAILING_STDOUT, "exit 1")),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    for name in ["API_KEY", "WORKING", "BROKEN"] {
        for what in ["test", "refresh"] {
            let uri = format!("/api/secrets/{name}/{what}");
            assert_eq!(send(&gale, "POST", &uri, None).await, StatusCode::OK);
        }
        let name = Name::parse(name).unwrap();
        let _ = secrets.resolve(&Scope::Gale, &name).await.unwrap();
    }
    // Bad requests that carry a Value must not echo it either.
    let bad = json!({ "value": format!("{VALUE}-bad"), "command": "x" });
    assert_eq!(
        send(&gale, "PUT", "/api/secrets/API_KEY", Some(bad)).await,
        StatusCode::BAD_REQUEST
    );
    let bad = json!({ "value": format!("{VALUE}-bad") });
    assert_eq!(
        send(&gale, "PUT", "/api/secrets/bad-name", Some(bad)).await,
        StatusCode::BAD_REQUEST
    );

    // The resolved values really are those markers.
    let v = secrets
        .resolve(&Scope::Gale, &Name::parse("WORKING").unwrap())
        .await;
    assert_eq!(v.unwrap().unwrap().expose(), STDOUT);

    gale.assert_never_leaked(&[VALUE, FORGE_VALUE, STDOUT, STDERR, FAILING_STDOUT])
        .await;
}

#[tokio::test]
#[should_panic(expected = "leaked into a log line")]
async fn the_check_catches_a_leak_into_the_log() {
    let gale = TestGale::start().await;
    tracing::info!("oops: nf4-canary-log-5521");
    gale.assert_never_leaked(&["nf4-canary-log-5521"]).await;
}

#[tokio::test]
#[should_panic(expected = "leaked into the file gale.db")]
async fn the_check_catches_a_leak_into_sqlite() {
    let gale = TestGale::start().await;
    gale.app
        .state()
        .store
        .call(|c| {
            c.execute(
                "INSERT INTO settings (key, value) VALUES ('x', '\"nf4-canary-db-8812\"')",
                [],
            )
        })
        .await
        .unwrap();
    gale.app
        .state()
        .store
        .call(|c| c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())))
        .await
        .unwrap();
    gale.assert_never_leaked(&["nf4-canary-db-8812"]).await;
}

#[tokio::test]
#[should_panic(expected = "leaked into the state stream")]
async fn the_check_catches_a_leak_into_the_stream() {
    let gale = TestGale::start().await;
    gale.app.state().events.publish(
        gale::events::Kind::Notices,
        "",
        &json!({ "oops": "nf4-canary-sse-1203" }),
    );
    gale.assert_never_leaked(&["nf4-canary-sse-1203"]).await;
}
