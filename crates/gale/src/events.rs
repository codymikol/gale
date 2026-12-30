//! The state stream (R-API-1, ADR 0007): one SSE stream, `GET /api/events`,
//! carrying a full snapshot of every resource that changed.
//!
//! [`Events`] is the hub. Whatever changes a resource publishes its new
//! snapshot with [`Events::publish`]; the hub gives it the next monotonic id,
//! keeps it in a ring buffer for resuming, remembers it as that resource's
//! latest snapshot, and fans it out to every open stream.
//!
//! A stream that connects fresh gets the latest snapshot of everything. One
//! that resumes with `Last-Event-ID` gets the events it missed, or, when that
//! id has fallen out of the ring (or is from before a restart), a `reset`
//! event followed by the latest snapshot of everything. A client handles
//! `reset` by dropping its cache.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_util::Stream;
use serde::Serialize;
use tokio::sync::broadcast;

/// How often every stream sends a keepalive comment.
pub const KEEPALIVE: Duration = Duration::from_secs(15);

/// How many recent events are kept for resuming.
pub const RING: usize = 1024;

/// What a snapshot is of. Each is sent as an SSE event of that name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// One Run, keyed by its id.
    Run,
    /// One Consumer with its conditions, keyed by its name.
    Consumer,
    /// One Consumer's whole Queue, keyed by the Consumer's name.
    Queue,
    /// One stored Forge's health, keyed by its name.
    Forge,
    /// The Secrets of one scope, keyed by the scope.
    Secrets,
    /// The ~50 most recent Notices; a singleton.
    Notices,
    /// gale's status; a singleton.
    Status,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Run => "run",
            Kind::Consumer => "consumer",
            Kind::Queue => "queue",
            Kind::Forge => "forge",
            Kind::Secrets => "secrets",
            Kind::Notices => "notices",
            Kind::Status => "status",
        }
    }
}

/// One published snapshot.
#[derive(Debug)]
pub struct Event {
    pub id: u64,
    pub kind: Kind,
    pub key: String,
    /// The snapshot as JSON text.
    pub data: String,
}

/// What a stream sends next.
#[derive(Debug, Clone)]
pub enum Item {
    /// The client is too far behind: drop everything and take what follows.
    Reset,
    Event(Arc<Event>),
}

/// The hub. Cheap to clone.
#[derive(Clone)]
pub struct Events {
    inner: Arc<Mutex<Inner>>,
    tx: broadcast::Sender<Arc<Event>>,
}

struct Inner {
    last_id: u64,
    ring: VecDeque<Arc<Event>>,
    latest: BTreeMap<(Kind, String), Arc<Event>>,
}

impl Default for Events {
    fn default() -> Self {
        Events::new()
    }
}

impl Events {
    pub fn new() -> Events {
        let (tx, _) = broadcast::channel(RING);
        Events {
            inner: Arc::new(Mutex::new(Inner {
                last_id: 0,
                ring: VecDeque::with_capacity(RING),
                latest: BTreeMap::new(),
            })),
            tx,
        }
    }

    /// Publishes `snapshot` as the latest state of `(kind, key)` (use `""`
    /// for singletons). A snapshot identical to the latest one is dropped.
    /// Returns the event's id, if one was sent.
    pub fn publish(&self, kind: Kind, key: &str, snapshot: &impl Serialize) -> Option<u64> {
        let data = serde_json::to_string(snapshot).expect("snapshots serialise");
        let mut inner = self.inner.lock().unwrap();
        let slot = (kind, key.to_owned());
        if inner.latest.get(&slot).is_some_and(|e| e.data == data) {
            return None;
        }
        inner.last_id += 1;
        let event = Arc::new(Event {
            id: inner.last_id,
            kind,
            key: key.to_owned(),
            data,
        });
        if inner.ring.len() == RING {
            inner.ring.pop_front();
        }
        inner.ring.push_back(event.clone());
        inner.latest.insert(slot, event.clone());
        // Sent under the lock so a subscriber's backlog and its receiver
        // never overlap or leave a gap.
        let _ = self.tx.send(event.clone());
        Some(event.id)
    }

    /// Publishes `tombstone` (by convention the resource's key field plus
    /// `"removed": true`) for a resource that no longer exists, and forgets
    /// `(kind, key)`: streams that connect afterwards never hear of it, and
    /// clients that do drop it from their cache.
    pub fn remove(&self, kind: Kind, key: &str, tombstone: &impl Serialize) -> Option<u64> {
        let id = self.publish(kind, key, tombstone);
        self.inner
            .lock()
            .unwrap()
            .latest
            .remove(&(kind, key.to_owned()));
        id
    }

    /// The items a client should get first, given the last event id it saw,
    /// and a receiver for everything published afterwards.
    pub fn subscribe(
        &self,
        last_seen: Option<u64>,
    ) -> (Vec<Item>, broadcast::Receiver<Arc<Event>>) {
        let inner = self.inner.lock().unwrap();
        let rx = self.tx.subscribe();
        (inner.backlog(last_seen), rx)
    }

    /// The SSE response for one client.
    pub fn sse(
        &self,
        last_seen: Option<u64>,
    ) -> Sse<impl Stream<Item = Result<SseEvent, std::convert::Infallible>> + use<>> {
        let (backlog, rx) = self.subscribe(last_seen);
        let state = Cursor {
            events: self.clone(),
            pending: backlog.into(),
            rx,
            last_sent: last_seen,
        };
        let stream = futures_util::stream::unfold(state, |mut c| async move {
            let item = c.next().await?;
            Some((Ok(c.encode(item)), c))
        });
        Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEPALIVE).text("keepalive"))
    }
}

impl Inner {
    fn everything(&self) -> Vec<Item> {
        let mut all: Vec<_> = self.latest.values().cloned().collect();
        all.sort_by_key(|e| e.id);
        all.into_iter().map(Item::Event).collect()
    }

    fn backlog(&self, last_seen: Option<u64>) -> Vec<Item> {
        let Some(seen) = last_seen else {
            return self.everything();
        };
        if seen == self.last_id {
            return Vec::new();
        }
        let oldest = self.ring.front().map_or(self.last_id + 1, |e| e.id);
        if seen > self.last_id || seen + 1 < oldest {
            let mut items = vec![Item::Reset];
            items.extend(self.everything());
            return items;
        }
        self.ring
            .iter()
            .filter(|e| e.id > seen)
            .cloned()
            .map(Item::Event)
            .collect()
    }
}

/// One client's position in the stream.
struct Cursor {
    events: Events,
    pending: VecDeque<Item>,
    rx: broadcast::Receiver<Arc<Event>>,
    last_sent: Option<u64>,
}

impl Cursor {
    async fn next(&mut self) -> Option<Item> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Some(item);
            }
            match self.rx.recv().await {
                Ok(event) => {
                    if self.last_sent.is_some_and(|id| event.id <= id) {
                        continue;
                    }
                    return Some(Item::Event(event));
                }
                // Too slow to keep up: catch up from the ring, or reset.
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let (backlog, rx) = self.events.subscribe(self.last_sent);
                    self.pending = backlog.into();
                    self.rx = rx;
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    fn encode(&mut self, item: Item) -> SseEvent {
        match item {
            Item::Reset => SseEvent::default().event("reset").data("{}"),
            Item::Event(e) => {
                self.last_sent = Some(e.id);
                SseEvent::default()
                    .id(e.id.to_string())
                    .event(e.kind.as_str())
                    .data(&e.data)
            }
        }
    }
}
