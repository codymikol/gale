//! The SQLite store (R-STO-1, R-PKG-3).
//!
//! One file, `<data-dir>/gale.db`, in WAL mode. A single writer actor (a
//! dedicated thread) owns the only [`Connection`]; everything else talks to it
//! through a cloneable [`Store`] handle by sending closures with [`Store::call`].
//!
//! Migrations are embedded, forward-only and numbered by `PRAGMA user_version`.
//! Before migrating an existing database the store snapshots it to
//! `gale.db.bak-<schema version>`, and it refuses to open a database whose
//! schema is newer than this gale knows.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tokio::sync::{mpsc, oneshot};

/// One forward-only schema step. `version` is the `user_version` the database
/// has once `sql` has run; versions start at 1 and increase by one.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

/// gale's schema, oldest first. Append only: never edit a shipped migration.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("migrations/0002_actions.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("migrations/0003_secrets.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("migrations/0004_consumers.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("migrations/0005_revisions.sql"),
    },
    Migration {
        version: 6,
        sql: include_str!("migrations/0006_runs.sql"),
    },
    Migration {
        version: 7,
        sql: include_str!("migrations/0007_logs_pruned.sql"),
    },
    Migration {
        version: 8,
        sql: include_str!("migrations/0008_pause.sql"),
    },
    Migration {
        version: 9,
        sql: include_str!("migrations/0009_startup_failures.sql"),
    },
    Migration {
        version: 10,
        sql: include_str!("migrations/0010_run_controls.sql"),
    },
    Migration {
        version: 11,
        sql: include_str!("migrations/0011_recover.sql"),
    },
    Migration {
        version: 12,
        sql: include_str!("migrations/0012_notices.sql"),
    },
    Migration {
        version: 13,
        sql: include_str!("migrations/0013_failed_recover.sql"),
    },
    Migration {
        version: 14,
        sql: include_str!("migrations/0014_reprepared.sql"),
    },
    Migration {
        version: 15,
        sql: include_str!("migrations/0015_label_swaps.sql"),
    },
    Migration {
        version: 16,
        sql: include_str!("migrations/0016_forges.sql"),
    },
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(
        "{path} was written by a newer gale (schema {found}); this gale understands schema {supported} at most. \
         Install the newer gale again, or restore a gale.db.bak-<version> backup"
    )]
    NewerSchema {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the store's writer has stopped")]
    Closed,
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// A handle to the store's single writer. Cheap to clone.
#[derive(Clone)]
pub struct Store {
    jobs: mpsc::UnboundedSender<Job>,
}

impl Store {
    /// Opens (creating if needed) the database at `path` and brings it to
    /// gale's current schema.
    pub async fn open(path: &Path) -> Result<Store, StoreError> {
        Self::open_with(path, MIGRATIONS).await
    }

    /// Like [`Store::open`] with an explicit migration list. Tests use it to
    /// stand in for older and newer gales.
    pub async fn open_with(
        path: &Path,
        migrations: &'static [Migration],
    ) -> Result<Store, StoreError> {
        let (jobs, mut inbox) = mpsc::unbounded_channel::<Job>();
        let (ready, opened) = oneshot::channel();
        let path = path.to_owned();
        std::thread::Builder::new()
            .name("gale-store".into())
            .spawn(move || {
                let mut conn = match open_and_migrate(&path, migrations) {
                    Ok(conn) => {
                        let _ = ready.send(Ok(()));
                        conn
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                while let Some(job) = inbox.blocking_recv() {
                    job(&mut conn);
                }
            })
            .expect("spawn the store thread");
        opened.await.map_err(|_| StoreError::Closed)??;
        Ok(Store { jobs })
    }

    /// Runs `f` on the writer's connection and returns its result.
    pub async fn call<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        self.jobs
            .send(Box::new(move |conn| {
                let _ = reply.send(f(conn));
            }))
            .map_err(|_| StoreError::Closed)?;
        Ok(result.await.map_err(|_| StoreError::Closed)??)
    }

    /// The database's schema version (`PRAGMA user_version`).
    pub async fn schema_version(&self) -> Result<u32, StoreError> {
        self.call(user_version).await
    }
}

fn user_version(conn: &mut Connection) -> rusqlite::Result<u32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

fn open_and_migrate(path: &Path, migrations: &[Migration]) -> Result<Connection, StoreError> {
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "wal")?;
    conn.pragma_update(None, "synchronous", "normal")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;

    let found = user_version(&mut conn)?;
    let supported = migrations.last().map_or(0, |m| m.version);
    if found > supported {
        return Err(StoreError::NewerSchema {
            path: path.to_owned(),
            found,
            supported,
        });
    }
    if found == supported {
        return Ok(conn);
    }
    if found > 0 {
        backup(&conn, path, found)?;
    }
    for m in migrations.iter().filter(|m| m.version > found) {
        let tx = conn.transaction()?;
        tx.execute_batch(m.sql)?;
        tx.pragma_update(None, "user_version", m.version)?;
        tx.commit()?;
        tracing::info!(version = m.version, "applied migration");
    }
    Ok(conn)
}

/// Snapshots the database (WAL included) to `<path>.bak-<version>`. An
/// existing snapshot of the same version is kept: it holds the same schema
/// from an earlier, interrupted upgrade.
fn backup(conn: &Connection, path: &Path, version: u32) -> Result<(), StoreError> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".bak-{version}"));
    let target = PathBuf::from(name);
    if target.exists() {
        return Ok(());
    }
    conn.execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
    tracing::info!(backup = %target.display(), "backed up the database before migrating");
    Ok(())
}
