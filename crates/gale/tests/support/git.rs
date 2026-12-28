//! A fake git host on a loopback port: bare repos served over git's dumb
//! HTTP protocol behind Basic auth, standing in for `https://github.com`.
//!
//! Every request must carry Basic auth whose password is an accepted token
//! ([`super::github::TOKEN`] by default); anything else gets a 401 with a
//! `WWW-Authenticate` challenge, which is what makes git ask `GIT_ASKPASS`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use super::github::TOKEN;

struct Inner {
    root: PathBuf,
    accepted: HashSet<String>,
    /// Whether the fake GitHub's installation tokens (`ghs_fake-…`) work.
    installation_tokens: bool,
    /// Every password sent, in order.
    seen: Vec<String>,
}

#[derive(Clone)]
pub struct FakeGitHost {
    /// What gale should use in place of `https://github.com`.
    pub url: String,
    inner: Arc<Mutex<Inner>>,
    _dir: Arc<tempfile::TempDir>,
}

impl FakeGitHost {
    pub async fn start() -> FakeGitHost {
        let dir = tempfile::tempdir().unwrap();
        let inner = Arc::new(Mutex::new(Inner {
            root: dir.path().to_owned(),
            accepted: HashSet::from([TOKEN.to_owned()]),
            installation_tokens: false,
            seen: Vec::new(),
        }));
        let app = Router::new()
            .route("/{*path}", get(serve))
            .with_state(inner.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        FakeGitHost {
            url,
            inner,
            _dir: Arc::new(dir),
        }
    }

    /// Publishes `owner/name` with one commit on `main` holding `files`.
    pub fn repo(&self, repo: &str, files: &[(&str, &str)]) {
        let root = self.inner.lock().unwrap().root.clone();
        let work = root.join("work").join(repo);
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        for (path, text) in files {
            let file = work.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git(&work, &["add", "-A"]);
        git(
            &work,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
        let bare = root.join("repos").join(format!("{repo}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        git(
            &root,
            &[
                "clone",
                "-q",
                "--bare",
                work.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        git(&bare, &["update-server-info"]);
    }

    /// A repo with a root Consumer flake that Prepares (see
    /// [`super::nix::Spindrift::default`]).
    pub fn consumer_repo(&self, repo: &str) {
        self.spindrift_repo(repo, &super::nix::Spindrift::default());
    }

    /// A repo with a root Consumer flake the fake `nix` answers for as
    /// `spindrift` says.
    pub fn spindrift_repo(&self, repo: &str, spindrift: &super::nix::Spindrift) {
        let files = spindrift.files();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        self.repo(repo, &files);
    }

    /// Pushes a commit adding `path` with `text` onto `owner/name`'s
    /// `main`. Returns the new tip.
    pub fn push(&self, repo: &str, path: &str, text: &str) -> String {
        let root = self.inner.lock().unwrap().root.clone();
        let work = root.join("work").join(repo);
        std::fs::write(work.join(path), text).unwrap();
        git(&work, &["add", "-A"]);
        git(
            &work,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "-m",
                "next",
            ],
        );
        let bare = root.join("repos").join(format!("{repo}.git"));
        git(&work, &["push", "-q", bare.to_str().unwrap(), "main"]);
        git(&bare, &["update-server-info"]);
        let out = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&work)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Accepts `token` as a password too.
    pub fn accept(&self, token: &str) {
        self.inner.lock().unwrap().accepted.insert(token.to_owned());
    }

    /// Accepts every installation token the fake GitHub mints.
    pub fn accept_installation_tokens(&self) {
        self.inner.lock().unwrap().installation_tokens = true;
    }

    pub fn reject(&self, token: &str) {
        self.inner.lock().unwrap().accepted.remove(token);
    }

    /// The passwords git sent so far.
    pub fn seen(&self) -> Vec<String> {
        self.inner.lock().unwrap().seen.clone()
    }
}

/// A minimal root flake that uses spindrift's flake module.
pub const CONSUMER_FLAKE: &str = r#"{
  inputs.spindrift.url = "github:jordansmall/spindrift";
  outputs = inputs: inputs.spindrift.lib.mkFlake { inherit inputs; } { };
}
"#;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn serve(
    State(inner): State<Arc<Mutex<Inner>>>,
    UrlPath(path): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let password = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(base64_decode)
        .and_then(|creds| creds.split_once(':').map(|(_, p)| p.to_owned()));
    let root = {
        let mut inner = inner.lock().unwrap();
        let ok = match &password {
            Some(p) => {
                inner.seen.push(p.clone());
                inner.accepted.contains(p)
                    || (inner.installation_tokens && p.starts_with("ghs_fake-"))
            }
            None => false,
        };
        if !ok {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Basic realm=\"git\"")],
                "",
            )
                .into_response();
        }
        inner.root.join("repos")
    };
    if path.split('/').any(|p| p == "..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match std::fs::read(root.join(&path)) {
        Ok(bytes) => ([(header::CONTENT_TYPE, "text/plain")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn base64_decode(text: &str) -> Option<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = ALPHABET.iter().position(|&a| a == c)? as u32;
        bits = (bits << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    String::from_utf8(out).ok()
}
