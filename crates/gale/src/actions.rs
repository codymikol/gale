//! **Actions** (R-AUTH-4): every control and change, recorded with its
//! [`Actor`], the Operator or gale itself. An outcome (a Run settling, a
//! Prepare failing) is not an Action.
//!
//! Every handler that controls or changes something calls [`record`] with the
//! `Extension<Actor>` the auth middleware gave it; gale's own decisions record
//! [`Actor::Gale`]. The issue and Consumer timelines read them back with
//! [`list`], served as `GET /api/activity`.

use rusqlite::{Row, params};
use serde::Serialize;

use crate::actor::Actor;
use crate::store::{Store, StoreError};

/// The default and largest page of Actions.
pub const DEFAULT_LIMIT: u32 = 50;
pub const MAX_LIMIT: u32 = 500;

/// An Action to record.
#[derive(Debug, Clone)]
pub struct NewAction {
    pub actor: Actor,
    /// The Consumer it concerns; `None` for gale-wide Actions (Settings).
    pub consumer: Option<String>,
    /// The issue it concerns, within `consumer`.
    pub issue: Option<u64>,
    /// The Run it concerns, if any.
    pub run: Option<String>,
    /// A short machine name for what was done: `stop`, `pause`, `launch`…
    pub what: String,
    /// A sentence for the timeline. Never a Secret value (NF-4).
    pub detail: String,
}

/// A recorded Action.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Action {
    pub id: i64,
    /// When, as RFC 3339 UTC with milliseconds.
    pub at: String,
    pub actor: Actor,
    pub consumer: Option<String>,
    pub issue: Option<u64>,
    pub run: Option<String>,
    pub what: String,
    pub detail: String,
}

/// Whose Actions to list.
#[derive(Debug, Clone)]
pub enum Scope {
    /// One issue's Actions.
    Issue { consumer: String, issue: u64 },
    /// Every Action on a Consumer, its issues' included.
    Consumer(String),
    /// gale-wide Actions, such as Settings changes: those on no Consumer.
    GaleWide,
}

const COLUMNS: &str = "id, at, actor, consumer, issue, run, what, detail";

/// Records `action` and returns it as stored.
pub async fn record(store: &Store, action: NewAction) -> Result<Action, StoreError> {
    store
        .call(move |conn| {
            conn.query_row(
                &format!(
                    "INSERT INTO actions (actor, consumer, issue, run, what, detail) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING {COLUMNS}"
                ),
                params![
                    action.actor.as_str(),
                    action.consumer,
                    action.issue,
                    action.run,
                    action.what,
                    action.detail
                ],
                from_row,
            )
        })
        .await
}

/// The Actions in `scope`, newest first, at most `limit` of them.
pub async fn list(store: &Store, scope: Scope, limit: u32) -> Result<Vec<Action>, StoreError> {
    let limit = limit.min(MAX_LIMIT);
    store
        .call(move |conn| match scope {
            Scope::Issue { consumer, issue } => conn
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM actions WHERE consumer = ?1 AND issue = ?2 \
                     ORDER BY id DESC LIMIT ?3"
                ))?
                .query_map(params![consumer, issue, limit], from_row)?
                .collect(),
            Scope::Consumer(consumer) => conn
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM actions WHERE consumer = ?1 \
                     ORDER BY id DESC LIMIT ?2"
                ))?
                .query_map(params![consumer, limit], from_row)?
                .collect(),
            Scope::GaleWide => conn
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM actions WHERE consumer IS NULL \
                     ORDER BY id DESC LIMIT ?1"
                ))?
                .query_map(params![limit], from_row)?
                .collect(),
        })
        .await
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<Action> {
    let actor: String = row.get(2)?;
    Ok(Action {
        id: row.get(0)?,
        at: row.get(1)?,
        actor: Actor::parse(&actor).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                format!("unknown actor {actor:?}").into(),
            )
        })?,
        consumer: row.get(3)?,
        issue: row.get(4)?,
        run: row.get(5)?,
        what: row.get(6)?,
        detail: row.get(7)?,
    })
}
