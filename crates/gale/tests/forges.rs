//! The Forge routes (R-API-3, ADR 0013). `github` is built in.

mod support;

use axum::http::StatusCode;
use serde_json::json;
use support::{TestGale, call};

#[tokio::test]
async fn the_credential_lives_on_its_forge() {
    let gale = TestGale::start().await;
    let uri = "/api/forges/github/credential";

    let (status, view) = call(
        &gale,
        "PUT",
        uri,
        Some(json!({ "kind": "token", "command": "gh auth token" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    for (method, uri) in [
        ("GET", uri.to_owned()),
        ("POST", format!("{uri}/test")),
        ("POST", format!("{uri}/refresh")),
    ] {
        let (status, view) = call(&gale, method, &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{method} {uri}: {view}");
        assert_eq!(view["command"], "gh auth token");
    }
    for (method, uri) in [
        ("GET", "/api/credential"),
        ("PUT", "/api/credential"),
        ("POST", "/api/credential/test"),
        ("POST", "/api/credential/refresh"),
    ] {
        let (status, body) = call(&gale, method, uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
    }
}

#[tokio::test]
async fn an_unknown_forge_has_no_credential() {
    let gale = TestGale::start().await;
    let uri = "/api/forges/nope/credential";

    for (method, uri, body) in [
        ("GET", uri.to_owned(), None),
        (
            "PUT",
            uri.to_owned(),
            Some(json!({ "kind": "token", "command": "echo x" })),
        ),
        ("POST", format!("{uri}/test"), None),
        ("POST", format!("{uri}/refresh"), None),
    ] {
        let (status, body) = call(&gale, method, &uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        assert_eq!(body["error"]["message"], "No such Forge.");
    }
    let (_, view) = call(&gale, "GET", "/api/forges/github/credential", None).await;
    assert_eq!(view["command"], "gh auth token");
}

#[tokio::test]
async fn github_is_the_one_forge_listed() {
    let gale = TestGale::start().await;

    let (status, body) = call(&gale, "GET", "/api/forges", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "forges": [{ "name": "github", "kind": "github", "base_url": null }] })
    );
}

#[tokio::test]
async fn one_forge_is_read_by_name() {
    let gale = TestGale::start().await;

    let (status, body) = call(&gale, "GET", "/api/forges/github", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "name": "github", "kind": "github", "base_url": null })
    );

    let (status, body) = call(&gale, "GET", "/api/forges/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["message"], "No such Forge.");
}

#[tokio::test]
async fn any_forge_with_a_row_can_be_read() {
    let gale = TestGale::start().await;
    gale.app
        .state()
        .store
        .call(|conn| {
            conn.execute(
                "INSERT INTO forges (name, kind, base_url) \
                 VALUES ('codeberg', 'forgejo', 'https://codeberg.org')",
                [],
            )
        })
        .await
        .unwrap();

    let (status, body) = call(&gale, "GET", "/api/forges/codeberg", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["base_url"], "https://codeberg.org");
}
