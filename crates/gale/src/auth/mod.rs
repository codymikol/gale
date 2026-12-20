//! The authentication stopgap (ADR 0009, R-AUTH-1..4).
//!
//! This is the one module that knows how a request proves who sent it. Past
//! its middleware, handlers see only an [`Actor`] request extension.
//! Replacing the stopgap with an auth service in front of gale means
//! replacing this module; routes and streams do not change.
//!
//! Every request passes, in order:
//! 1. the `Host` allowlist (defeats DNS rebinding),
//! 2. for non-GET/HEAD, an `Origin` check (defeats CSRF),
//! 3. the session cookie, except on `/login`, which sets it.

mod token;

use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use serde::Deserialize;

pub use token::Token;

use crate::actor::Actor;
use crate::error::ApiError;

pub const COOKIE_NAME: &str = "gale_session";
pub const LOGIN_PATH: &str = "/login";

/// What the middleware checks requests against.
#[derive(Clone)]
pub struct Guard {
    inner: Arc<GuardInner>,
}

struct GuardInner {
    token: Token,
    allowed_hosts: Vec<String>,
}

impl Guard {
    /// A guard for gale listening on loopback `port`: the allowed hosts are
    /// the loopback names with that port.
    pub fn for_loopback(token: Token, port: u16) -> Guard {
        let allowed_hosts = ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .map(|h| format!("{h}:{port}"))
            .collect();
        Guard {
            inner: Arc::new(GuardInner {
                token,
                allowed_hosts,
            }),
        }
    }

    pub fn token(&self) -> &Token {
        &self.inner.token
    }

    /// Wraps `app` in the checks and adds the `/login` route.
    pub fn protect<S: Clone + Send + Sync + 'static>(&self, app: Router<S>) -> Router<S> {
        let login = Router::new()
            .route(LOGIN_PATH, get(login))
            .with_state(self.clone());
        app.merge(login)
            .layer(middleware::from_fn_with_state(self.clone(), check))
    }

    fn host_allowed(&self, host: &str) -> bool {
        self.inner
            .allowed_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(host))
    }

    fn origin_allowed(&self, origin: &str) -> bool {
        origin
            .strip_prefix("http://")
            .is_some_and(|host| self.host_allowed(host))
    }
}

async fn check(State(guard): State<Guard>, mut req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned)
        .or_else(|| req.uri().authority().map(|a| a.to_string()));
    if !host.is_some_and(|h| guard.host_allowed(&h)) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "host_not_allowed",
            "gale only answers to its loopback address.",
        )
        .into_response();
    }

    if req.method() != Method::GET && req.method() != Method::HEAD {
        let origin = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|o| o.to_str().ok());
        if !origin.is_some_and(|o| guard.origin_allowed(o)) {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "origin_not_allowed",
                "Changes must come from gale's own web app.",
            )
            .into_response();
        }
    }

    if req.uri().path() != LOGIN_PATH {
        let cookie = session_cookie(req.headers());
        if !cookie.is_some_and(|c| guard.token().matches_cookie(c)) {
            return ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Log in with the URL gale printed when it started.",
            )
            .into_response();
        }
        req.extensions_mut().insert(Actor::Operator);
    }

    next.run(req).await
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == COOKIE_NAME).then_some(value)
        })
}

#[derive(Deserialize)]
struct LoginQuery {
    #[serde(default)]
    token: String,
}

async fn login(State(guard): State<Guard>, Query(query): Query<LoginQuery>) -> Response {
    if !guard.token().matches(&query.token) {
        return ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_token",
            "That login token is not gale's current token.",
        )
        .into_response();
    }
    let cookie = format!(
        "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
        guard.token().cookie_value()
    );
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}
