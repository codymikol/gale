//! A fake GitHub API on a loopback port, and a fake `gh` for Commands.
//!
//! The fake answers `GET /rate_limit`: 200 for a token it accepts (with an
//! expiration header when one is set), 401 for any other.

use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;

/// The token the fake `gh` prints and the fake GitHub accepts by default.
pub const TOKEN: &str = "gho_fake-test-token";

#[derive(Default)]
struct Inner {
    accepted: HashSet<String>,
    expiration: Option<String>,
    /// Every token sent, in order.
    seen: Vec<String>,
}

#[derive(Clone)]
pub struct FakeGitHub {
    pub url: String,
    inner: Arc<Mutex<Inner>>,
}

impl FakeGitHub {
    pub async fn start() -> FakeGitHub {
        let inner = Arc::new(Mutex::new(Inner::default()));
        inner.lock().unwrap().accepted.insert(TOKEN.to_owned());
        let app = Router::new()
            .route("/rate_limit", get(rate_limit))
            .with_state(inner.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        FakeGitHub { url, inner }
    }

    pub fn accept(&self, token: &str) {
        self.inner.lock().unwrap().accepted.insert(token.to_owned());
    }

    pub fn reject(&self, token: &str) {
        self.inner.lock().unwrap().accepted.remove(token);
    }

    /// Sends `github-authentication-token-expiration: <text>` from now on.
    pub fn expiration(&self, text: &str) {
        self.inner.lock().unwrap().expiration = Some(text.to_owned());
    }

    /// The tokens sent so far.
    pub fn seen(&self) -> Vec<String> {
        self.inner.lock().unwrap().seen.clone()
    }
}

async fn rate_limit(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    let mut inner = inner.lock().unwrap();
    inner.seen.push(token.clone());
    if !inner.accepted.contains(&token) {
        return (StatusCode::UNAUTHORIZED, r#"{"message":"Bad credentials"}"#).into_response();
    }
    let mut res = (StatusCode::OK, r#"{"resources":{}}"#).into_response();
    if let Some(e) = &inner.expiration {
        res.headers_mut()
            .insert("github-authentication-token-expiration", e.parse().unwrap());
    }
    res
}

/// A directory holding a fake `gh` whose `gh auth token` prints the
/// contents of `<dir>/gh-token`, or exits 1 when there is no such file.
pub fn fake_gh(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let gh = dir.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\n\
         [ \"$1 $2\" = \"auth token\" ] || exit 2\n\
         f=\"$(dirname \"$0\")/gh-token\"\n\
         [ -f \"$f\" ] || exit 1\n\
         cat \"$f\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    set_gh_token(dir, Some(TOKEN));
    dir.to_owned()
}

/// What the fake `gh auth token` in `dir` prints; `None` makes it fail.
pub fn set_gh_token(dir: &Path, token: Option<&str>) {
    let f = dir.join("gh-token");
    match token {
        Some(t) => std::fs::write(f, format!("{t}\n")).unwrap(),
        None => {
            let _ = std::fs::remove_file(f);
        }
    }
}
