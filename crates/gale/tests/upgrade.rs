//! Upgrading a schema 15 database onto the GitHub Forge (ADR 0016).

mod support;

use std::os::unix::fs::PermissionsExt;

use gale::store::Store;
use rusqlite::Connection;
use support::TestGale;

const V15: &str = include_str!("fixtures/upgrade/v15.sql");
/// The fixture's Consumers with a Clone on disk.
const CLONES: [&str; 2] = ["gadgets", "widgets"];

/// gale booted on a data dir holding the v15 database.
async fn upgraded() -> TestGale {
    TestGale::start_tuned(|bin, _| {
        let root = bin.parent().unwrap().join(".gale");
        std::fs::create_dir(&root).unwrap();
        let conn = Connection::open(root.join("gale.db")).unwrap();
        conn.execute_batch(V15).unwrap();
        for name in CLONES {
            std::fs::create_dir_all(root.join("repos").join(name)).unwrap();
            std::fs::write(root.join("repos").join(name).join("marker"), name).unwrap();
        }

        let script = bin.join("gale-fixture-token");
        let ran = bin.join("fixture-commands-ran");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$1\" >> '{}'\necho ghp_fixture\n",
                ran.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    })
    .await
}

/// Every row `sql` selects, as text.
fn rows(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    let columns = stmt.column_count();
    stmt.query_map([], |r| {
        (0..columns)
            .map(|i| {
                r.get::<_, rusqlite::types::Value>(i)
                    .map(|v| format!("{v:?}"))
            })
            .collect::<rusqlite::Result<Vec<_>>>()
            .map(|row| row.join(" | "))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

/// `sql`'s rows in the upgraded database.
async fn now(gale: &TestGale, sql: &'static str) -> Vec<String> {
    gale.app
        .state()
        .store
        .call(move |conn| Ok(rows(conn, sql)))
        .await
        .unwrap()
}

/// `sql`'s rows as the fixture had them.
fn before(sql: &str) -> Vec<String> {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(V15).unwrap();
    rows(&conn, sql)
}

#[tokio::test]
async fn the_gale_wide_gh_token_moves_to_the_github_forge() {
    let gale = upgraded().await;

    assert_eq!(
        now(
            &gale,
            "SELECT scope, name, command FROM secrets ORDER BY scope, name"
        )
        .await,
        before(
            "SELECT CASE WHEN scope = 'gale' AND name = 'GH_TOKEN' THEN 'forge:github' \
             ELSE scope END AS s, name, command FROM secrets ORDER BY s, name"
        )
    );
}

#[tokio::test]
async fn the_gale_credential_moves_from_settings_to_the_github_forge() {
    let gale = upgraded().await;

    assert_eq!(
        now(&gale, "SELECT name, kind, base_url, credential FROM forges").await,
        before("SELECT 'github', 'github', NULL, value FROM settings WHERE key = 'credential'")
    );
    assert_eq!(
        now(&gale, "SELECT key, value FROM settings ORDER BY key").await,
        before("SELECT key, value FROM settings WHERE key <> 'credential' ORDER BY key")
    );
    let res = gale
        .send_authed(support::request("GET", "/api/forges/github/credential"))
        .await;
    assert_eq!(
        support::body_json(res).await["command"],
        "gale-fixture-token credential"
    );
}

#[tokio::test]
async fn consumers_move_to_the_github_forge_and_their_history_is_untouched() {
    let gale = upgraded().await;

    for name in CLONES {
        let marker = gale.app.data_dir().repos_dir().join(name).join("marker");
        assert_eq!(std::fs::read_to_string(marker).unwrap(), name);
    }

    assert_eq!(
        now(
            &gale,
            "SELECT id, name, repo, added_at, cap, paused, startup_failures, unhealthy, forge \
             FROM consumers ORDER BY id"
        )
        .await,
        before(
            "SELECT id, name, repo, added_at, cap, paused, startup_failures, unhealthy, 'github' \
             FROM consumers ORDER BY id"
        )
    );
    for sql in [
        "SELECT * FROM clones ORDER BY consumer",
        "SELECT * FROM runs ORDER BY id",
        // A start adds its own Prepares of the Clones' tips.
        "SELECT * FROM revisions WHERE state <> 'preparing' ORDER BY consumer, sha",
        "SELECT * FROM declines ORDER BY consumer, issue",
        "SELECT * FROM actions WHERE id <= 3 ORDER BY id",
    ] {
        assert_eq!(now(&gale, sql).await, before(sql), "{sql}");
    }

    let res = gale
        .send_authed(support::request("GET", "/api/consumers"))
        .await;
    let listed = support::body_json(res).await;
    let listed: Vec<_> = listed["consumers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].clone(), c["forge"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            ("gadgets".into(), "github".into()),
            ("other-widgets".into(), "github".into()),
            ("widgets".into(), "github".into()),
        ]
    );
}

#[tokio::test]
async fn the_migration_leaves_a_pending_label_swap_alone() {
    // Not booted: a start acts on pending swaps.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gale.db");
    Connection::open(&path).unwrap().execute_batch(V15).unwrap();
    let store = Store::open(&path).await.unwrap();

    let sql = "SELECT * FROM label_swaps";
    let after = store.call(move |conn| Ok(rows(conn, sql))).await.unwrap();

    assert_eq!(after, before(sql));
}

#[tokio::test]
async fn a_leftover_gale_wide_forgejo_token_is_listed_as_not_used() {
    let gale = upgraded().await;

    let res = gale
        .send_authed(support::request("GET", "/api/secrets"))
        .await;
    let snap = support::body_json(res).await;
    let entry = snap["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "FORGEJO_TOKEN")
        .unwrap_or_else(|| panic!("no FORGEJO_TOKEN: {snap}"));
    assert_eq!(
        entry["not_used"],
        "Not used: a forge token lives on its Forge"
    );
}

#[tokio::test]
async fn an_upgrade_is_quiet_but_for_one_gale_action() {
    let gale = upgraded().await;

    assert_eq!(
        now(
            &gale,
            "SELECT actor, consumer, issue, run, detail FROM actions WHERE id > 3"
        )
        .await,
        before(
            "SELECT 'gale', NULL, NULL, NULL, \
             'Moved the gale credential and the gale-wide GH_TOKEN onto the GitHub Forge'"
        )
    );
    assert_eq!(
        now(&gale, "SELECT id, text, at FROM notices ORDER BY id").await,
        before("SELECT id, text, at FROM notices ORDER BY id")
    );
    // Neither re-tested nor pre-filled: no Command ran, GitHub was not asked.
    assert!(gale.github.seen().is_empty());
    assert!(!gale.bin.join("fixture-commands-ran").exists());
}

#[tokio::test]
async fn a_rejected_credential_already_held_keeps_its_hold_under_the_forge_key() {
    let gale = upgraded().await;

    for sql in [
        "SELECT key FROM notice_holds ORDER BY scope",
        "SELECT key FROM notices ORDER BY id",
    ] {
        let renamed = before(sql)
            .into_iter()
            .map(|k| {
                k.replace(
                    "\"credential:rejected\"",
                    "\"forge:github:credential:rejected\"",
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(now(&gale, sql).await, renamed, "{sql}");
    }
}
