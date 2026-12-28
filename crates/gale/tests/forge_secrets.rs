//! The per-Forge Secret tier (R-SEC-1, ADR 0013): `forge:<name>`, holding
//! that Forge's token name.

mod support;

use axum::http::StatusCode;
use gale::actor::Actor;
use gale::events::{Item, Kind};
use gale::secrets::{Name, NewSecret, Scope, Secret, SecretsError};
use serde_json::json;
use support::{TestGale, call};

#[tokio::test]
async fn the_github_forge_has_its_own_gh_token_entry() {
    let gale = TestGale::start().await;

    let (status, entry) = call(
        &gale,
        "PUT",
        "/api/forges/github/secrets/GH_TOKEN",
        Some(json!({ "value": "gho_forge" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");

    let (status, snap) = call(&gale, "GET", "/api/forges/github/secrets", None).await;
    assert_eq!(status, StatusCode::OK, "{snap}");
    assert_eq!(snap, json!({ "scope": "forge:github", "entries": [entry] }));
    let file = gale
        .app
        .data_dir()
        .secrets_dir()
        .join("forges/github/GH_TOKEN");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "gho_forge");
}

#[tokio::test]
async fn an_unknown_forge_has_no_secrets() {
    let gale = TestGale::start().await;
    for (method, uri, body) in [
        ("GET", "/api/forges/nope/secrets", None),
        (
            "PUT",
            "/api/forges/nope/secrets/GH_TOKEN",
            Some(json!({ "command": "echo x" })),
        ),
    ] {
        let (status, body) = call(&gale, method, uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
        assert_eq!(body["error"]["message"], "No such Forge.");
    }
}

#[tokio::test]
async fn a_forge_secret_can_be_tested_refreshed_and_deleted() {
    let gale = TestGale::start().await;
    let uri = "/api/forges/github/secrets/GH_TOKEN";
    call(&gale, "PUT", uri, Some(json!({ "command": "echo x" }))).await;

    for what in ["test", "refresh"] {
        let (status, entry) = call(&gale, "POST", &format!("{uri}/{what}"), None).await;
        assert_eq!(status, StatusCode::OK, "{what}: {entry}");
        assert_eq!(entry["status"], "ok");
    }
    let (status, _) = call(&gale, "DELETE", uri, None).await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, snap) = call(&gale, "GET", "/api/forges/github/secrets", None).await;
    assert_eq!(snap["entries"], json!([]));
}

#[tokio::test]
async fn the_forge_tier_holds_only_its_token_name() {
    let gale = TestGale::start().await;

    for name in ["API_KEY", "FORGEJO_TOKEN"] {
        let uri = format!("/api/forges/github/secrets/{name}");
        let (status, body) = call(&gale, "PUT", &uri, Some(json!({ "value": "sk-x" }))).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        assert_eq!(body["error"]["code"], "refused");
        assert_eq!(
            body["error"]["message"],
            format!("The GitHub Forge holds only GH_TOKEN, not {name}.")
        );
    }
    let (_, snap) = call(&gale, "GET", "/api/forges/github/secrets", None).await;
    assert!(!snap.to_string().contains("API_KEY"), "{snap}");
}

#[tokio::test]
async fn the_state_stream_always_carries_the_github_forge_snapshot() {
    let gale = TestGale::start().await;
    call(&gale, "DELETE", "/api/forges/github/secrets/GH_TOKEN", None).await;
    let gale = gale.restart().await;

    let (backlog, _rx) = gale.app.state().events.subscribe(None);

    let keys: Vec<&str> = backlog
        .iter()
        .filter_map(|i| match i {
            Item::Event(e) if e.kind == Kind::Secrets => Some(e.key.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(keys, ["gale", "forge:github"]);
}

#[tokio::test]
async fn the_first_start_fills_the_github_forge_gh_token() {
    let gale = TestGale::start().await;

    let (_, forge) = call(&gale, "GET", "/api/forges/github/secrets", None).await;
    let (_, gale_wide) = call(&gale, "GET", "/api/secrets", None).await;

    assert_eq!(
        forge["entries"],
        json!([{ "name": "GH_TOKEN", "kind": "command", "command": "gh auth token", "status": "ok" }])
    );
    assert_eq!(gale_wide["entries"], json!([]));
}

/// A gale-wide entry from before forge tokens moved to their Forge: the API
/// no longer makes one, so it goes straight into the store.
async fn leftover(gale: &TestGale, name: &'static str) {
    gale.app
        .state()
        .store
        .call(move |conn| {
            conn.execute(
                "INSERT INTO secrets (scope, name, command) VALUES ('gale', ?1, 'echo old')",
                [name],
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_forge_token_resolves_from_the_consumer_then_the_forge_never_gale_wide() {
    let gale = TestGale::start().await;
    let secrets = &gale.app.state().secrets;
    let uri = "/api/forges/github/secrets/GH_TOKEN";
    call(&gale, "DELETE", uri, None).await;

    for name in ["GH_TOKEN", "FORGEJO_TOKEN"] {
        leftover(&gale, name).await;
        let found = secrets
            .resolve_for("api", &Name::parse(name).unwrap())
            .await;
        assert!(
            matches!(found, Err(SecretsError::NotFound)),
            "{name}: {found:?}"
        );
    }

    let gh_token = Name::parse("GH_TOKEN").unwrap();
    call(&gale, "PUT", uri, Some(json!({ "value": "gho_forge" }))).await;
    let found = secrets.resolve_for("api", &gh_token).await.unwrap();
    assert_eq!(found.scope, Scope::github());
    assert_eq!(found.value.unwrap().expose(), "gho_forge");

    let own = Scope::Consumer("api".into());
    secrets
        .set(
            &own,
            &gh_token,
            NewSecret::Value(Secret::new("gho_own")),
            Actor::Operator,
        )
        .await
        .unwrap();
    let found = secrets.resolve_for("api", &gh_token).await.unwrap();
    assert_eq!(found.scope, own);
}

#[tokio::test]
async fn a_forge_token_cannot_be_set_gale_wide() {
    let gale = TestGale::start().await;

    for name in ["GH_TOKEN", "FORGEJO_TOKEN"] {
        let uri = format!("/api/secrets/{name}");
        let (status, body) = call(&gale, "PUT", &uri, Some(json!({ "value": "sk-x" }))).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        assert_eq!(body["error"]["code"], "refused");
        assert_eq!(
            body["error"]["message"],
            format!("{name} is a forge token: it lives on its Forge, not gale-wide.")
        );
    }
    let (_, snap) = call(&gale, "GET", "/api/secrets", None).await;
    assert_eq!(snap["entries"], json!([]));
}

#[tokio::test]
async fn a_leftover_gale_wide_forge_token_is_listed_as_not_used_and_only_deletes() {
    let gale = TestGale::start().await;
    leftover(&gale, "GH_TOKEN").await;

    let (_, snap) = call(&gale, "GET", "/api/secrets", None).await;
    assert_eq!(
        snap["entries"],
        json!([{
            "name": "GH_TOKEN", "kind": "command", "command": "echo old", "status": "untested",
            "not_used": "Not used: a forge token lives on its Forge",
        }])
    );
    // The Forge's own GH_TOKEN is used.
    let (_, forge) = call(&gale, "GET", "/api/forges/github/secrets", None).await;
    assert!(!forge.to_string().contains("not_used"), "{forge}");

    for what in ["test", "refresh"] {
        let uri = format!("/api/secrets/GH_TOKEN/{what}");
        let (status, body) = call(&gale, "POST", &uri, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {body}");
        assert_eq!(body["error"]["code"], "refused");
    }

    let (status, _) = call(&gale, "DELETE", "/api/secrets/GH_TOKEN", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, snap) = call(&gale, "GET", "/api/secrets", None).await;
    assert_eq!(snap["entries"], json!([]));
}

#[tokio::test]
async fn a_gale_wide_forge_token_that_is_not_there_is_not_found() {
    let gale = TestGale::start().await;

    for name in ["GH_TOKEN", "FORGEJO_TOKEN"] {
        for what in ["test", "refresh"] {
            let uri = format!("/api/secrets/{name}/{what}");
            let (status, body) = call(&gale, "POST", &uri, None).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
            assert_eq!(body["error"]["code"], "not_found");
        }
    }
}
