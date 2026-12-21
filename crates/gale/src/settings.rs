//! Gale-wide settings (US-13, G-3): the Capacity figure, the per-Run
//! overhead, the Prepare reservation, the hold wait and the retention age.
//!
//! They live in the `settings` table, one JSON value per key; a missing key
//! means the default. [`load`] reads them for whoever needs them (admission,
//! Prepare, pruning); [`save`] replaces them all and records one Action per
//! changed field.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::actions::{self, NewAction};
use crate::actor::Actor;
use crate::capacity::GIB;
use crate::store::{Store, StoreError};

/// Every gale-wide setting. `PUT /api/settings` takes the whole document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The Operator's Capacity figure for Host `local`; `None` uses the
    /// measured one (R-ADM-2).
    #[serde(default)]
    pub capacity_bytes: Option<u64>,
    /// Added to every Run's Footprint (R-ADM-1).
    pub overhead_bytes: u64,
    /// Held against Capacity while a Prepare runs (R-PRE-3).
    pub prepare_reservation_bytes: u64,
    /// How long the front candidate waits before gale holds Capacity for it
    /// (R-ADM-5).
    pub hold_wait_seconds: u64,
    /// How old an ended Run directory gets before it is pruned (R-PKG-4).
    pub retention_days: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            capacity_bytes: None,
            overhead_bytes: GIB,
            prepare_reservation_bytes: 2 * GIB,
            hold_wait_seconds: 10 * 60,
            retention_days: 30,
        }
    }
}

const CAPACITY: &str = "capacity_bytes";
const OVERHEAD: &str = "overhead_bytes";
const PREPARE: &str = "prepare_reservation_bytes";
const HOLD_WAIT: &str = "hold_wait_seconds";
const RETENTION: &str = "retention_days";

impl Settings {
    /// Why these settings can't be saved, as a sentence for the Operator.
    pub fn invalid(&self) -> Option<&'static str> {
        if self.capacity_bytes == Some(0) {
            return Some(
                "The Capacity figure must be more than 0, or empty to use the measured one.",
            );
        }
        if self.retention_days == 0 {
            return Some("The retention age must be at least 1 day.");
        }
        None
    }

    /// One Action sentence per field that differs from `old`.
    fn changes_from(&self, old: &Settings) -> Vec<String> {
        let mut out = Vec::new();
        if self.capacity_bytes != old.capacity_bytes {
            out.push(match self.capacity_bytes {
                Some(b) => format!("Set Capacity to {}.", gib(b)),
                None => "Cleared the Capacity figure, so gale uses the measured one.".into(),
            });
        }
        if self.overhead_bytes != old.overhead_bytes {
            out.push(format!(
                "Set the per-Run overhead to {}.",
                gib(self.overhead_bytes)
            ));
        }
        if self.prepare_reservation_bytes != old.prepare_reservation_bytes {
            out.push(format!(
                "Set the Prepare reservation to {}.",
                gib(self.prepare_reservation_bytes)
            ));
        }
        if self.hold_wait_seconds != old.hold_wait_seconds {
            out.push(format!(
                "Set the hold wait to {}.",
                duration(self.hold_wait_seconds)
            ));
        }
        if self.retention_days != old.retention_days {
            out.push(format!(
                "Set the retention age to {}.",
                plural(self.retention_days, "day")
            ));
        }
        out
    }
}

/// `bytes` in GiB for a sentence: "24 GiB", "1.5 GiB", "0.25 GiB".
pub fn gib(bytes: u64) -> String {
    let g = bytes as f64 / GIB as f64;
    let s = format!("{g:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s} GiB")
}

fn duration(seconds: u64) -> String {
    if seconds.is_multiple_of(60) {
        plural(seconds / 60, "minute")
    } else {
        plural(seconds, "second")
    }
}

fn plural(n: u64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// The settings as they stand.
pub async fn load(store: &Store) -> Result<Settings, StoreError> {
    store.call(|conn| read(conn)).await
}

fn read(conn: &rusqlite::Connection) -> rusqlite::Result<Settings> {
    let mut s = Settings::default();
    let get = |key: &str| -> rusqlite::Result<Option<serde_json::Value>> {
        let text: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    };
    if let Some(v) = get(CAPACITY)? {
        s.capacity_bytes = v.as_u64();
    }
    if let Some(n) = get(OVERHEAD)?.and_then(|v| v.as_u64()) {
        s.overhead_bytes = n;
    }
    if let Some(n) = get(PREPARE)?.and_then(|v| v.as_u64()) {
        s.prepare_reservation_bytes = n;
    }
    if let Some(n) = get(HOLD_WAIT)?.and_then(|v| v.as_u64()) {
        s.hold_wait_seconds = n;
    }
    if let Some(n) = get(RETENTION)?.and_then(|v| v.as_u64()) {
        s.retention_days = n;
    }
    Ok(s)
}

/// Where gale-wide Pause (G-2) is kept. It is not one of the [`Settings`]:
/// it is a control, not a form field.
const PAUSED: &str = "paused";

/// Whether gale as a whole is Paused (G-2).
pub async fn paused(store: &Store) -> Result<bool, StoreError> {
    store
        .call(|conn| {
            let text: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    params![PAUSED],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(text.as_deref() == Some("true"))
        })
        .await
}

/// Pauses or Resumes gale as a whole, recorded as an Action by `actor`.
/// Returns whether anything changed.
pub async fn set_paused(store: &Store, paused: bool, actor: Actor) -> Result<bool, StoreError> {
    let changed = store
        .call(move |conn| {
            let tx = conn.transaction()?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    params![PAUSED],
                    |r| r.get(0),
                )
                .optional()?;
            let was = old.as_deref() == Some("true");
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![PAUSED, paused.to_string()],
            )?;
            // Resume also lifts the host-tainted pause (R-RUN-5).
            let untainted =
                !paused && tx.execute("DELETE FROM settings WHERE key = ?1", params![TAINTED])? > 0;
            tx.commit()?;
            Ok((was != paused, untainted))
        })
        .await?;
    let (changed, untainted) = changed;
    if changed || untainted {
        actions::record(
            store,
            NewAction {
                actor,
                consumer: None,
                issue: None,
                run: None,
                what: if paused { "pause" } else { "resume" }.into(),
                detail: if paused {
                    "Paused all of gale: nothing new launches until Resume.".into()
                } else if untainted {
                    "Resumed all of gale, lifting the host-tainted pause.".into()
                } else {
                    "Resumed all of gale.".into()
                },
            },
        )
        .await?;
    }
    Ok(changed || untainted)
}

/// Where the host-tainted pause (R-RUN-5) is kept: the sentence saying why,
/// as JSON, absent when the Host is not tainted. gale-wide Resume clears it.
const TAINTED: &str = "host_tainted";

/// Why launches are paused host-wide after a Run exited 5 (host-tainted),
/// if they are.
pub async fn tainted(store: &Store) -> Result<Option<String>, StoreError> {
    store
        .call(|conn| {
            let text: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    params![TAINTED],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
        })
        .await
}

/// Pauses launches host-wide (`Some(why)`) or lifts that pause (`None`).
/// Returns whether anything changed.
pub async fn set_tainted(store: &Store, why: Option<String>) -> Result<bool, StoreError> {
    store
        .call(move |conn| match why {
            Some(why) => {
                let value = serde_json::to_string(&why).expect("a string serialises");
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![TAINTED, value],
                )?;
                Ok(true)
            }
            None => Ok(conn.execute("DELETE FROM settings WHERE key = ?1", params![TAINTED])? > 0),
        })
        .await
}

/// Replaces every setting with `new`, recording one Action by `actor` per
/// changed field. Returns the settings now in force and whether anything
/// changed. The caller checks [`Settings::invalid`] first.
pub async fn save(
    store: &Store,
    actor: Actor,
    new: Settings,
) -> Result<(Settings, bool), StoreError> {
    let to_write = new.clone();
    let old = store
        .call(move |conn| {
            let tx = conn.transaction()?;
            let old = read(&tx)?;
            for (key, value) in [
                (CAPACITY, serde_json::json!(to_write.capacity_bytes)),
                (OVERHEAD, to_write.overhead_bytes.into()),
                (PREPARE, to_write.prepare_reservation_bytes.into()),
                (HOLD_WAIT, to_write.hold_wait_seconds.into()),
                (RETENTION, to_write.retention_days.into()),
            ] {
                tx.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![key, value.to_string()],
                )?;
            }
            tx.commit()?;
            Ok(old)
        })
        .await?;
    let changes = new.changes_from(&old);
    let changed = !changes.is_empty();
    for detail in changes {
        actions::record(
            store,
            NewAction {
                actor,
                consumer: None,
                issue: None,
                run: None,
                what: "settings".into(),
                detail,
            },
        )
        .await?;
    }
    Ok((new, changed))
}
