//! The **Actor**: who took an action in gale (R-AUTH-4).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    /// The Operator, through the web app or API. v1 has exactly one.
    Operator,
    /// gale acting on its own, as in an automatic recover.
    Gale,
}
