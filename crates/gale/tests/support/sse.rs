//! Reading an SSE response frame by frame.

use std::time::Duration;

use axum::body::Body;
use axum::http::{Response, StatusCode, header};
use http_body_util::BodyExt;

/// One parsed SSE frame: an event, or a comment such as a keepalive.
#[derive(Debug, Default, Clone)]
pub struct Frame {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
    pub comment: Option<String>,
}

impl Frame {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.data).unwrap()
    }
}

/// An SSE response body.
pub struct Stream {
    body: Body,
    buf: String,
}

impl Stream {
    pub fn new(res: Response<Body>) -> Stream {
        assert_eq!(res.status(), StatusCode::OK);
        let ty = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ty.starts_with("text/event-stream"), "{ty}");
        Stream {
            body: res.into_body(),
            buf: String::new(),
        }
    }

    /// The next frame, or `None` when the stream ended.
    pub async fn next(&mut self) -> Option<Frame> {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let raw: String = self.buf.drain(..end + 2).collect();
                return Some(parse(&raw));
            }
            let frame = self.body.frame().await?.unwrap();
            if let Ok(data) = frame.into_data() {
                self.buf.push_str(std::str::from_utf8(&data).unwrap());
            }
        }
    }

    /// The next event, skipping comments; `None` when the stream ended.
    pub async fn next_event(&mut self) -> Option<Frame> {
        loop {
            let f = self.next().await?;
            if f.event.is_some() {
                return Some(f);
            }
        }
    }

    /// The next event, or `None` if none arrives within `wait`.
    pub async fn try_next_event(&mut self, wait: Duration) -> Option<Frame> {
        tokio::time::timeout(wait, self.next_event())
            .await
            .ok()
            .flatten()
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
                "id" => f.id = Some(v.to_owned()),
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
