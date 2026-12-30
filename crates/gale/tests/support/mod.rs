//! A test harness that drives gale's HTTP app in-process, without a socket.
//!
//! `TestGale::start()` boots gale on a temp data dir exactly as `gale` does,
//! and `request()` builds requests that pass the Host allowlist by default.
#![allow(dead_code)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use std::path::PathBuf;
use std::sync::Arc;

use gale::app::{App, Options};
use gale::capacity::{FixedProbe, GIB, Measurement, MemoryProbe, Runtime};
use gale::config::Config;

pub mod git;
pub mod github;
pub mod leaks;
pub mod nix;
pub mod sse;

use git::FakeGitHost;
use github::FakeGitHub;

pub const PORT: u16 = 7314;
pub const HOST: &str = "127.0.0.1:7314";

pub struct TestGale {
    pub app: App,
    pub data_dir: tempfile::TempDir,
    /// Every non-streaming response body sent so far, for the NF-4 check.
    pub responses: leaks::Responses,
    /// The GitHub this gale talks to.
    pub github: FakeGitHub,
    /// The git host Clones come from, in place of `https://github.com`.
    pub git: FakeGitHost,
    /// Searched first for Commands; holds a fake `gh` (see
    /// [`github::fake_gh`]) whose `gh auth token` prints [`github::TOKEN`],
    /// and a fake `nix` (see [`nix`]).
    pub bin: PathBuf,
}

impl TestGale {
    /// Boots on a fresh data dir, on a Host whose podman has 32 GiB, with a
    /// logged-in fake `gh` and a fake GitHub that accepts its token. Waits
    /// for the first start's checks (R-SEC-7).
    pub async fn start() -> TestGale {
        TestGale::start_with_gh(Some(github::TOKEN)).await
    }

    /// Like [`TestGale::start`], with the fake `gh auth token` printing
    /// `token`, or failing when `None`.
    pub async fn start_with_gh(token: Option<&str>) -> TestGale {
        let data_dir = tempfile::tempdir().unwrap();
        let bin = github::fake_gh(&data_dir.path().join("bin"));
        github::set_gh_token(&bin, token);
        TestGale::start_on(
            data_dir,
            leaks::Responses::default(),
            FakeGitHub::start().await,
            FakeGitHost::start().await,
            podman_32_gib(),
        )
        .await
    }

    /// Like [`TestGale::start`], letting `tune` change the options and
    /// write into the bin dir (the fake `nix`'s switches) before gale boots.
    pub async fn start_tuned(tune: impl FnOnce(&std::path::Path, &mut Options)) -> TestGale {
        let data_dir = tempfile::tempdir().unwrap();
        let bin = github::fake_gh(&data_dir.path().join("bin"));
        github::set_gh_token(&bin, Some(github::TOKEN));
        TestGale::start_on_tuned(
            data_dir,
            leaks::Responses::default(),
            FakeGitHub::start().await,
            FakeGitHost::start().await,
            podman_32_gib(),
            tune,
        )
        .await
    }

    /// Boots on a fresh data dir, measuring Capacity with `probe`.
    pub async fn start_with_probe(probe: Arc<dyn MemoryProbe>) -> TestGale {
        let data_dir = tempfile::tempdir().unwrap();
        github::fake_gh(&data_dir.path().join("bin"));
        TestGale::start_on(
            data_dir,
            leaks::Responses::default(),
            FakeGitHub::start().await,
            FakeGitHost::start().await,
            probe,
        )
        .await
    }

    /// Stops this gale and boots another on the same data dir. Responses
    /// recorded so far are kept for the NF-4 check.
    pub async fn restart(self) -> TestGale {
        self.restart_after(async |_| {}).await
    }

    /// [`TestGale::restart`], letting `tune` change the next gale's options
    /// as [`TestGale::start_tuned`] does.
    pub async fn restart_tuned(
        self,
        tune: impl FnOnce(&std::path::Path, &mut Options),
    ) -> TestGale {
        let TestGale {
            app,
            data_dir,
            responses,
            github,
            git,
            ..
        } = self;
        drop(app);
        TestGale::start_on_tuned(data_dir, responses, github, git, podman_32_gib(), tune).await
    }

    /// [`TestGale::restart`], calling `while_down` with gale's data dir
    /// (`<tempdir>/.gale`) once this gale has stopped and before the next
    /// one boots.
    pub async fn restart_after(self, while_down: impl AsyncFnOnce(&std::path::Path)) -> TestGale {
        let TestGale {
            app,
            data_dir,
            responses,
            github,
            git,
            ..
        } = self;
        let root = app.data_dir().root().to_owned();
        drop(app);
        while_down(&root).await;
        TestGale::start_on(data_dir, responses, github, git, podman_32_gib()).await
    }

    async fn start_on(
        data_dir: tempfile::TempDir,
        responses: leaks::Responses,
        github: FakeGitHub,
        git: FakeGitHost,
        probe: Arc<dyn MemoryProbe>,
    ) -> TestGale {
        TestGale::start_on_tuned(data_dir, responses, github, git, probe, |_, _| {}).await
    }

    async fn start_on_tuned(
        data_dir: tempfile::TempDir,
        responses: leaks::Responses,
        github: FakeGitHub,
        git: FakeGitHost,
        probe: Arc<dyn MemoryProbe>,
        tune: impl FnOnce(&std::path::Path, &mut Options),
    ) -> TestGale {
        leaks::capture_logs();
        let bin = data_dir.path().join("bin");
        nix::fake_nix(&bin);
        nix::fake_podman(&bin);
        let mut options = Options {
            probe,
            github_api: github.url.clone(),
            command_path_prefix: Some(bin.clone()),
            git_url: git.url.clone(),
            prepare_backoff: std::time::Duration::from_millis(20),
            poll_every: None,
            observe_every: std::time::Duration::from_millis(20),
            // Tests that launch Runs turn it on (`start_tuned`), so a poll
            // elsewhere never starts one.
            admit: false,
            // Tests prune when they ask (`state.retention.prune()`).
            prune_every: None,
            // Tests re-mint App tokens when they ask
            // (`state.credential.maintain()`).
            remint: false,
            ..Options::default()
        };
        tune(&bin, &mut options);
        let mut app = App::boot_with_options(&config(&data_dir), options)
            .await
            .unwrap();
        app.settled().await;
        TestGale {
            app,
            data_dir,
            responses,
            github,
            git,
            bin,
        }
    }

    /// The `forge` snapshot of the stored Forge `name` the state stream serves,
    /// once it has caught up with how the Forge stands now.
    pub async fn forge(&self, name: &str) -> serde_json::Value {
        let state = self.app.state();
        let poller = state.poller.each().iter().find(|p| p.forge_name() == name);
        let poller = poller.unwrap_or_else(|| panic!("no Forge {name}"));
        let (mut served, mut current) = (None, serde_json::Value::Null);
        for _ in 0..400 {
            let (items, _) = state.events.subscribe(None);
            served = items.iter().find_map(|item| match item {
                gale::events::Item::Event(e) if e.kind.as_str() == "forge" && e.key == name => {
                    Some(serde_json::from_str::<serde_json::Value>(&e.data).unwrap())
                }
                _ => None,
            });
            let forge = gale::status::ForgeStatus::current(state, poller).await;
            current = serde_json::to_value(forge.unwrap()).unwrap();
            if served.as_ref() == Some(&current) {
                return current;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("forge {name} serves {served:#?}, not {current:#}");
    }

    pub fn router(&self) -> Router {
        self.app.router()
    }

    /// The login URL's path and query, as gale prints it.
    pub fn login_path(&self) -> String {
        let url = self.app.login_url();
        url.split_once(HOST).unwrap().1.to_owned()
    }

    /// Logs in and returns the `Cookie` header value to send afterwards.
    pub async fn login(&self) -> String {
        let res = self.send(request("GET", &self.login_path())).await;
        assert_eq!(res.status(), StatusCode::SEE_OTHER, "login failed");
        let set = res.headers()[header::SET_COOKIE].to_str().unwrap();
        set.split(';').next().unwrap().to_owned()
    }

    pub async fn send(&self, req: Request<Body>) -> Response<Body> {
        let res = self.router().oneshot(req).await.unwrap();
        self.responses.record(res).await
    }

    /// Sends a logged-in request.
    pub async fn send_authed(&self, mut req: Request<Body>) -> Response<Body> {
        let cookie = self.login().await;
        req.headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        self.send(req).await
    }
}

fn podman_32_gib() -> Arc<dyn MemoryProbe> {
    Arc::new(FixedProbe(Measurement::Runtime {
        runtime: Runtime::Podman,
        total_bytes: 32 * GIB,
    }))
}

fn config(data_dir: &tempfile::TempDir) -> Config {
    Config {
        data_dir: Some(data_dir.path().join(".gale")),
        port: PORT,
        log_level: "info".into(),
    }
}

/// A request with an allowed `Host` and, for non-GETs, a matching `Origin`.
pub fn request(method: &str, uri: &str) -> Request<Body> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, HOST);
    if method != "GET" && method != "HEAD" {
        b = b.header(header::ORIGIN, format!("http://{HOST}"));
    }
    b.body(Body::empty()).unwrap()
}

/// Like [`request`], with a JSON body.
pub fn request_json(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    let (mut parts, _) = request(method, uri).into_parts();
    parts
        .headers
        .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    Request::from_parts(parts, Body::from(body.to_string()))
}

pub async fn body_bytes(res: Response<Body>) -> Vec<u8> {
    res.into_body().collect().await.unwrap().to_bytes().to_vec()
}

pub async fn body_json(res: Response<Body>) -> serde_json::Value {
    serde_json::from_slice(&body_bytes(res).await).unwrap()
}

pub async fn body_text(res: Response<Body>) -> String {
    String::from_utf8(body_bytes(res).await).unwrap()
}

/// Sends an authorised request and returns its status and JSON body, `Null`
/// when the body is not JSON.
pub async fn call(
    gale: &TestGale,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let req = match body {
        Some(b) => request_json(method, uri, b),
        None => request(method, uri),
    };
    let res = gale.send_authed(req).await;
    let status = res.status();
    let bytes = body_bytes(res).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}
