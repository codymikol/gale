//! The state stream, `GET /api/events` (R-API-1, ADR 0007).

mod support;

use axum::body::Body;
use axum::http::{Response, StatusCode, header};
use gale::events::Kind;
use http_body_util::BodyExt;
use serde_json::json;
use support::{TestGale, request};

/// One parsed SSE frame: an event, or a comment such as a keepalive.
#[derive(Debug, Default, Clone)]
struct Frame {
    id: Option<u64>,
    event: Option<String>,
    data: String,
    comment: Option<String>,
}

impl Frame {
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.data).unwrap()
    }
}

/// Reads an SSE response body frame by frame.
struct Stream {
    body: Body,
    buf: String,
}

impl Stream {
    fn new(res: Response<Body>) -> Stream {
        assert_eq!(res.status(), StatusCode::OK);
        let ty = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ty.starts_with("text/event-stream"), "{ty}");
        Stream {
            body: res.into_body(),
            buf: String::new(),
        }
    }

    /// The next frame. Panics if the stream ends first.
    async fn next(&mut self) -> Frame {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let raw: String = self.buf.drain(..end + 2).collect();
                return parse(&raw);
            }
            let frame = self.body.frame().await.expect("the stream ended").unwrap();
            if let Ok(data) = frame.into_data() {
                self.buf.push_str(std::str::from_utf8(&data).unwrap());
            }
        }
    }

    /// The next frame that is an event, skipping comments.
    async fn next_event(&mut self) -> Frame {
        loop {
            let f = self.next().await;
            if f.event.is_some() {
                return f;
            }
        }
    }

    /// Reads every event already waiting (a fresh connect's snapshots of
    /// everything) and returns the last, which has the highest id.
    async fn drain(&mut self) -> Frame {
        let mut last = self.next_event().await;
        while let Some(f) = self.try_next_event().await {
            last = f;
        }
        last
    }

    /// The next event, or `None` if none arrives within a short while.
    async fn try_next_event(&mut self) -> Option<Frame> {
        tokio::time::timeout(std::time::Duration::from_millis(200), self.next_event())
            .await
            .ok()
    }
}

fn parse(raw: &str) -> Frame {
    let mut f = Frame::default();
    for line in raw.lines() {
        if let Some(c) = line.strip_prefix(':') {
            f.comment = Some(c.trim().to_owned());
        } else if let Some((k, v)) = line.split_once(':') {
            let v = v.strip_prefix(' ').unwrap_or(v);
            match k {
                "id" => f.id = Some(v.parse().unwrap()),
                "event" => f.event = Some(v.to_owned()),
                "data" => {
                    if !f.data.is_empty() {
                        f.data.push('\n');
                    }
                    f.data.push_str(v);
                }
                _ => {}
            }
        }
    }
    f
}

async fn connect(gale: &TestGale, last_event_id: Option<u64>) -> Stream {
    let mut req = request("GET", "/api/events");
    if let Some(id) = last_event_id {
        req.headers_mut()
            .insert("last-event-id", id.to_string().parse().unwrap());
    }
    Stream::new(gale.send_authed(req).await)
}

#[tokio::test]
async fn connecting_yields_a_status_snapshot() {
    let gale = TestGale::start().await;

    let mut stream = connect(&gale, None).await;

    // Snapshots replay in id order, and `status` may have been republished
    // after the Secrets (when the Linux builder check finishes), so it need
    // not come first.
    let mut first = stream.next_event().await;
    for _ in 0..20 {
        if first.event.as_deref() == Some("status") {
            break;
        }
        first = stream.next_event().await;
    }
    assert_eq!(first.event.as_deref(), Some("status"));
    assert!(first.id.is_some());
    let status = first.json();
    assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        status["schema"],
        gale::store::MIGRATIONS.last().unwrap().version
    );
}

#[tokio::test]
async fn the_stream_needs_the_session_cookie() {
    let gale = TestGale::start().await;

    let res = gale.send(request("GET", "/api/events")).await;

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

fn publish_status(gale: &TestGale, status: serde_json::Value) -> u64 {
    gale.app
        .state()
        .events
        .publish(Kind::Status, "", &status)
        .expect("a changed status is published")
}

#[tokio::test]
async fn a_change_to_status_pushes_a_new_snapshot() {
    let gale = TestGale::start().await;
    let mut stream = connect(&gale, None).await;
    let first = stream.drain().await;

    publish_status(&gale, json!({"version": "x", "schema": 99}));

    let next = stream.next_event().await;
    assert_eq!(next.event.as_deref(), Some("status"));
    assert!(next.id.unwrap() > first.id.unwrap(), "ids are monotonic");
    assert_eq!(next.json(), json!({"version": "x", "schema": 99}));
}

#[tokio::test]
async fn an_unchanged_snapshot_is_not_sent_again() {
    let gale = TestGale::start().await;
    let mut stream = connect(&gale, None).await;
    stream.drain().await;

    gale.app.state().refresh_status().await.unwrap();

    assert!(stream.try_next_event().await.is_none());
}

#[tokio::test]
async fn resuming_with_last_event_id_replays_what_was_missed() {
    let gale = TestGale::start().await;
    let mut stream = connect(&gale, None).await;
    let seen = stream.drain().await.id.unwrap();
    drop(stream);
    let a = publish_status(&gale, json!({"n": 1}));
    let b = publish_status(&gale, json!({"n": 2}));

    let mut stream = connect(&gale, Some(seen)).await;

    let first = stream.next_event().await;
    assert_eq!((first.id, first.json()), (Some(a), json!({"n": 1})));
    let second = stream.next_event().await;
    assert_eq!((second.id, second.json()), (Some(b), json!({"n": 2})));
    assert!(stream.try_next_event().await.is_none());
}

#[tokio::test]
async fn a_client_too_far_behind_gets_reset_then_everything() {
    let gale = TestGale::start().await;
    let mut stream = connect(&gale, None).await;
    let seen = stream.drain().await.id.unwrap();
    drop(stream);
    let mut last = 0;
    for n in 0..=gale::events::RING {
        last = publish_status(&gale, json!({"n": n}));
    }

    let mut stream = connect(&gale, Some(seen)).await;

    assert_eq!(stream.next_event().await.event.as_deref(), Some("reset"));
    let snapshot = stream.drain().await;
    assert_eq!(snapshot.event.as_deref(), Some("status"));
    assert_eq!(snapshot.id, Some(last));
    assert!(stream.try_next_event().await.is_none());
}

#[tokio::test]
async fn a_keepalive_arrives_every_15_seconds() {
    let gale = TestGale::start().await;
    let mut stream = connect(&gale, None).await;
    stream.drain().await;
    tokio::time::pause();
    // Draining took a moment of real time, so time from the first keepalive.
    let frame = stream.next().await;
    assert_eq!(frame.comment.as_deref(), Some("keepalive"));

    for _ in 0..2 {
        let start = tokio::time::Instant::now();
        let frame = stream.next().await;
        assert_eq!(frame.comment.as_deref(), Some("keepalive"));
        // Paused time still rounds timers up to the next millisecond.
        let waited = start.elapsed().as_secs_f64();
        assert!((15.0..15.01).contains(&waited), "waited {waited}s");
    }
}

#[tokio::test]
async fn an_id_from_before_a_restart_gets_reset() {
    let gale = TestGale::start().await;

    let mut stream = connect(&gale, Some(1_000_000)).await;

    assert_eq!(stream.next_event().await.event.as_deref(), Some("reset"));
    // Then everything, by id: `status` may have been republished after
    // `secrets` (the Linux builder check finishing), so it is not always
    // first.
    let mut seen = Vec::new();
    for _ in 0..2 {
        seen.push(stream.next_event().await.event.unwrap_or_default());
    }
    assert!(seen.iter().any(|e| e == "status"), "{seen:?}");
}
