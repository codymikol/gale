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

use gale::app::App;
use gale::config::Config;

pub mod leaks;

pub const PORT: u16 = 7314;
pub const HOST: &str = "127.0.0.1:7314";

pub struct TestGale {
    pub app: App,
    pub data_dir: tempfile::TempDir,
    /// Every non-streaming response body sent so far, for the NF-4 check.
    pub responses: leaks::Responses,
}

impl TestGale {
    pub async fn start() -> TestGale {
        leaks::capture_logs();
        let data_dir = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: Some(data_dir.path().join(".gale")),
            port: PORT,
            log_level: "info".into(),
        };
        let app = App::boot(&config).await.unwrap();
        TestGale {
            app,
            data_dir,
            responses: leaks::Responses::default(),
        }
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
