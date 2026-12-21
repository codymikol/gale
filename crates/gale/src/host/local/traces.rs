//! Reading spindrift's per-issue files in a Clone's `.spindrift/` (v0.39.1
//! layout: `internal/hostpaths`, `internal/recoverrecord`,
//! `internal/dispatch/claim.go`, `internal/dispatchrecord/store.go`), for
//! automatic recover (R-REC-1) and Stranded (R-REC-4). Everything is read
//! only, except the claim lock, which is taken for an instant when free.

use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::host::{Failure, Traces};

/// The traces of each of `issues` under `dir` (a Clone's `.spindrift`).
pub(super) fn read(dir: &Path, issues: &[u64]) -> Vec<Traces> {
    let db = open_records(&dir.join("dispatch-records.db"));
    issues
        .iter()
        .map(|&n| {
            let bundle = bundle_id(dir, n);
            Traces {
                failure: db.as_ref().and_then(|db| failure(db, n)),
                bundle: bundle.is_some(),
                gave_up: gave_up(dir, n, bundle.as_deref()),
                claimed: claimed(dir, n),
            }
        })
        .collect()
}

fn open_records(path: &Path) -> Option<rusqlite::Connection> {
    if !path.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(2));
    Some(conn)
}

/// The newest failed Dispatch Record of issue `n` (its `dispatch_key` is the
/// bare number), by settle order, then claim time.
fn failure(db: &rusqlite::Connection, n: u64) -> Option<Failure> {
    db.query_row(
        "SELECT reason, note FROM records WHERE dispatch_key = ?1 AND outcome = 'failed' \
         ORDER BY settled_seq IS NULL, settled_seq DESC, claim_time DESC LIMIT 1",
        [n.to_string()],
        |r| {
            Ok(Failure {
                reason: r.get::<_, String>(0)?.trim().chars().take(300).collect(),
                note: r.get::<_, String>(1)?.trim().chars().take(300).collect(),
            })
        },
    )
    .ok()
}

/// The content hash of issue `n`'s outbox bundle, as spindrift names it
/// (`recoverrecord.BundleID`).
fn bundle_id(dir: &Path, n: u64) -> Option<String> {
    let data = std::fs::read(dir.join("outbox").join(n.to_string()).join("seam.bundle")).ok()?;
    Some(hex::encode(Sha256::digest(&data)))
}

/// Whether issue `n`'s recover attempt record gave up. spindrift reads a
/// record for another bundle as no attempts yet (`recoverrecord.Load`), and
/// so does gale; with no bundle at all, the record stands.
fn gave_up(dir: &Path, n: u64, bundle: Option<&str>) -> bool {
    #[derive(serde::Deserialize)]
    struct Record {
        #[serde(default)]
        bundle: String,
        #[serde(default)]
        gave_up: bool,
    }
    let Ok(text) = std::fs::read(dir.join("logs").join(format!("issue-{n}.recover.json"))) else {
        return false;
    };
    let Ok(record) = serde_json::from_slice::<Record>(&text) else {
        return false;
    };
    record.gave_up && bundle.is_none_or(|b| b == record.bundle)
}

/// Whether a process holds issue `n`'s claim lock: a non-blocking `flock`
/// spindrift takes for as long as it works the issue, which the kernel drops
/// when the holder dies. gale tries the same lock and lets go at once; a
/// missing file is a free claim.
fn claimed(dir: &Path, n: u64) -> bool {
    let path = dir.join("logs").join(format!("issue-{n}.lock"));
    let Ok(file) = std::fs::File::open(&path) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(err)) => {
            tracing::warn!(%err, path = %path.display(), "could not read a claim lock");
            false
        }
    }
}
