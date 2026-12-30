//! The NF-4 leak check: no response, event, log line or file in gale's
//! data dir (the SQLite file included) contains a Secret value or a
//! command's output.
//!
//! Use it from any test that touches Secrets or adds responses, events or
//! logs: plant known markers (a Value, a Command's stdout and stderr), drive
//! gale, then call [`TestGale::assert_never_leaked`] with the markers. It
//! searches:
//!
//! - every response body the `TestGale` has sent (SSE responses excepted),
//! - every event still in the state stream's ring, read over `/api/events`,
//! - a fresh `GET` of every path in [`SWEEP`] (add new endpoints there),
//! - every log line any test in this binary has emitted, at TRACE level,
//! - every file under the data dir except the `secrets/` Value files.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Response, header};
use http_body_util::BodyExt;
use tracing_subscriber::fmt::MakeWriter;

use super::{TestGale, request};

/// `GET` endpoints the check re-reads. Later tickets add theirs.
pub const SWEEP: &[&str] = &[
    "/api/status",
    "/api/secrets",
    "/api/forges/github/secrets",
    "/api/forges",
    "/api/forges/github",
    "/api/forges/github/credential",
    "/api/settings",
    "/api/consumers",
    "/api/activity?consumer=",
    "/api/runs",
    "/api/notices",
];

/// Directories under the data dir that may hold Secret values on purpose.
/// `tokens` holds the App's installation tokens for `--gh-token-refresh-file`
/// (R-SEC-6), the one credential gale writes on purpose.
pub const ALLOWED_DIRS: &[&str] = &["secrets", "tokens"];

/// Response bodies a `TestGale` has sent.
#[derive(Default)]
pub struct Responses(Mutex<Vec<u8>>);

impl Responses {
    /// Keeps a copy of `res`'s body (unless it is an event stream) and hands
    /// back an identical response.
    pub async fn record(&self, res: Response<Body>) -> Response<Body> {
        let streaming = res
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|t| t.as_bytes().starts_with(b"text/event-stream"));
        if streaming {
            return res;
        }
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        {
            let mut seen = self.0.lock().unwrap();
            seen.extend_from_slice(&bytes);
            seen.push(b'\n');
        }
        Response::from_parts(parts, Body::from(bytes))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = LogBuffer;
    fn make_writer(&'a self) -> LogBuffer {
        self.clone()
    }
}

static LOGS: OnceLock<LogBuffer> = OnceLock::new();

/// Sends every log line in this test binary, at every level, to a buffer
/// the check searches. Called by `TestGale::start`.
pub fn capture_logs() {
    LOGS.get_or_init(|| {
        let buffer = LogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(buffer.clone())
            .finish();
        // Another harness may have installed one first; then logs go there.
        let _ = tracing::subscriber::set_global_default(subscriber);
        buffer
    });
}

/// Everything logged so far in this test binary.
pub fn logs() -> String {
    LOGS.get()
        .map(|b| String::from_utf8_lossy(&b.0.lock().unwrap()).into_owned())
        .unwrap_or_default()
}

impl TestGale {
    /// Panics, naming where, if any of `needles` appears anywhere NF-4
    /// forbids. See the module docs for what is searched.
    pub async fn assert_never_leaked(&self, needles: &[&str]) {
        let mut places = vec![
            ("a response".to_owned(), self.responses.text()),
            ("the state stream".to_owned(), self.stream_ring().await),
            ("a log line".to_owned(), logs()),
        ];
        for path in SWEEP {
            let res = self.send_authed(request("GET", path)).await;
            let body = res.into_body().collect().await.unwrap().to_bytes();
            places.push((
                format!("GET {path}"),
                String::from_utf8_lossy(&body).into_owned(),
            ));
        }
        let root = self.app.data_dir().root().to_owned();
        files(&root, &root, &mut places);

        for needle in needles {
            assert!(!needle.is_empty());
            for (place, text) in &places {
                assert!(
                    !text.contains(needle),
                    "NF-4: {needle:?} leaked into {place}"
                );
            }
        }
    }

    /// Every event still in the state stream's ring, as SSE text.
    async fn stream_ring(&self) -> String {
        let mut req = request("GET", "/api/events");
        req.headers_mut()
            .insert("last-event-id", "0".parse().unwrap());
        let res = self.send_authed(req).await;
        let mut body = res.into_body();
        let mut text = String::new();
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(Duration::from_millis(200), body.frame()).await
        {
            if let Ok(data) = frame.into_data() {
                text.push_str(&String::from_utf8_lossy(&data));
            }
        }
        assert!(
            text.contains("event: forge"),
            "read no Forge from the stream"
        );
        text
    }
}

fn files(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let rel = path.strip_prefix(root).unwrap();
        if ALLOWED_DIRS.iter().any(|d| rel.starts_with(d)) {
            continue;
        }
        if path.is_dir() {
            files(root, &path, out);
        } else {
            let bytes = std::fs::read(&path).unwrap();
            out.push((
                format!("the file {}", rel.display()),
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
}
