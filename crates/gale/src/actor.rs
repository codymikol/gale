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

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Actor::Operator => "operator",
            Actor::Gale => "gale",
        }
    }

    pub fn parse(s: &str) -> Option<Actor> {
        match s {
            "operator" => Some(Actor::Operator),
            "gale" => Some(Actor::Gale),
            _ => None,
        }
    }
}
