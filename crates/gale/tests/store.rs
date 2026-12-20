//! The SQLite store: one WAL-mode file behind a single writer actor, with
//! embedded forward-only migrations (R-STO-1, R-PKG-3).

use gale::store::{Migration, Store, StoreError};

#[tokio::test]
async fn opening_a_fresh_data_dir_creates_a_wal_mode_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gale.db");

    let store = Store::open(&path).await.unwrap();

    let mode: String = store
        .call(|conn| conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)))
        .await
        .unwrap();
    assert_eq!(mode, "wal");
    assert!(path.exists());
}

const OLD: &[Migration] = &[Migration {
    version: 1,
    sql: "CREATE TABLE things (name TEXT NOT NULL);",
}];
const NEW: &[Migration] = &[
    OLD[0],
    Migration {
        version: 2,
        sql: "ALTER TABLE things ADD COLUMN size INTEGER;",
    },
];

#[tokio::test]
async fn upgrading_backs_up_the_old_database_then_migrates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gale.db");
    let old = Store::open_with(&path, OLD).await.unwrap();
    old.call(|c| c.execute("INSERT INTO things (name) VALUES ('kept')", []))
        .await
        .unwrap();
    drop(old);

    let new = Store::open_with(&path, NEW).await.unwrap();

    assert_eq!(new.schema_version().await.unwrap(), 2);
    let backup = Store::open_with(&dir.path().join("gale.db.bak-1"), OLD)
        .await
        .unwrap();
    assert_eq!(backup.schema_version().await.unwrap(), 1);
    let name: String = backup
        .call(|c| c.query_row("SELECT name FROM things", [], |r| r.get(0)))
        .await
        .unwrap();
    assert_eq!(name, "kept");
}

#[tokio::test]
async fn a_fresh_database_takes_no_backup() {
    let dir = tempfile::tempdir().unwrap();
    Store::open_with(&dir.path().join("gale.db"), NEW)
        .await
        .unwrap();

    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains(".bak-"))
        .collect();
    assert!(names.is_empty(), "unexpected backups: {names:?}");
}

#[tokio::test]
async fn an_older_gale_refuses_a_database_from_a_newer_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gale.db");
    drop(Store::open_with(&path, NEW).await.unwrap());

    let err = Store::open_with(&path, OLD).await.err().unwrap();

    assert!(matches!(
        err,
        StoreError::NewerSchema {
            found: 2,
            supported: 1,
            ..
        }
    ));
    assert!(err.to_string().contains("newer gale"), "{err}");
}

#[tokio::test]
async fn gales_own_schema_applies_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("gale.db")).await.unwrap();
    assert_eq!(
        store.schema_version().await.unwrap(),
        gale::store::MIGRATIONS.last().unwrap().version
    );
}
