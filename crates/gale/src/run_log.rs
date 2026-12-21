//! A Run's log (R-API-2, R-SUP-7): the files of its directory a viewer can
//! follow, tagged by source.
//!
//! - `output`: spindrift's own stdout and stderr (`stdout.log`, `stderr.log`);
//! - `report`: the fd-3 report (`report.jsonl`);
//! - `pass`: each Box pass's Pass log, hardlinked into `pass/` under its
//!   spindrift name (`issue-<N>.log`, `issue-<N>-fix-<K>.log`,
//!   `issue-<N>-conflict-resolve.log`), which also names its pass.
//!
//! `GET /api/runs/{id}/log?from=<cursor>` streams the lines as SSE events
//! named by their tag (`output` `{stream, text}`, `report` `{text}`, `pass`
//! `{pass, text}`), each with the [`Cursor`] after it as its id, and an
//! `end` event once the Run has ended and its files are read out. With no
//! cursor a viewer gets about [`BACKFILL`] first. A live Run that someone
//! watches has one [`Tailer`], shared by its viewers and stopped with the
//! last of them; one nobody watches has none.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_util::Stream;
use tokio::sync::{broadcast, watch};

use crate::events::KEEPALIVE;
use crate::host::Host;
use crate::runs::Runs;

/// One file of a Run's log.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogSource {
    Stdout,
    Stderr,
    Report,
    /// A Pass log, by its file name in `pass/`.
    Pass(String),
}

impl LogSource {
    /// The source's key in a cursor: `stdout`, `stderr`, `report`,
    /// `pass/<file>`.
    pub fn key(&self) -> String {
        match self {
            LogSource::Stdout => "stdout".into(),
            LogSource::Stderr => "stderr".into(),
            LogSource::Report => "report".into(),
            LogSource::Pass(file) => format!("pass/{file}"),
        }
    }

    /// The source a cursor key names, if it is a valid one.
    pub fn from_key(key: &str) -> Option<LogSource> {
        Some(match key {
            "stdout" => LogSource::Stdout,
            "stderr" => LogSource::Stderr,
            "report" => LogSource::Report,
            _ => {
                let file = key.strip_prefix("pass/")?;
                pass_phase(file)?;
                LogSource::Pass(file.to_owned())
            }
        })
    }

    /// The file's path relative to the Run directory.
    pub fn path(&self) -> String {
        match self {
            LogSource::Stdout => "stdout.log".into(),
            LogSource::Stderr => "stderr.log".into(),
            LogSource::Report => "report.jsonl".into(),
            LogSource::Pass(file) => format!("pass/{file}"),
        }
    }
}

/// The pass a Pass log's file name is of (`initial`, `fix-pass-K`,
/// `conflict-resolve`), or `None` when it is not a Pass log's name
/// (spindrift `v0.39.1`: `issue-<N>[-fix-<K>|-conflict-resolve].log`).
pub fn pass_phase(file: &str) -> Option<String> {
    let rest = file.strip_prefix("issue-")?.strip_suffix(".log")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let tail = &rest[digits..];
    if tail.is_empty() {
        return Some("initial".into());
    }
    if tail == "-conflict-resolve" {
        return Some("conflict-resolve".into());
    }
    let k = tail.strip_prefix("-fix-")?;
    (!k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())).then(|| format!("fix-pass-{k}"))
}

/// The file name of the Pass log a `box` record's `pass_log` names, if it
/// is one: a Pass log's name directly under `.spindrift/logs/`.
pub fn pass_log_file(pass_log: &str) -> Option<&str> {
    let file = pass_log.strip_prefix(".spindrift/logs/")?;
    pass_phase(file).map(|_| file)
}

/// About how much of a Run's log a viewer with no cursor gets first.
pub const BACKFILL: u64 = 64 * 1024;

/// The most one read of a log file takes.
const CHUNK: usize = 64 * 1024;

/// The longest line sent; a longer one is cut.
pub const MAX_TEXT: usize = 16 * 1024;

/// How often a tailer looks at its Run's files, at most.
pub const TAIL_EVERY: Duration = Duration::from_millis(250);

/// Where a viewer is in each file of a Run's log: the byte offset of the
/// next line it has not had. Written `stdout=12,report=340,pass/issue-7.log=0`;
/// a file it does not name is read from its start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cursor(BTreeMap<LogSource, u64>);

impl Cursor {
    pub fn parse(text: &str) -> Option<Cursor> {
        let mut out = BTreeMap::new();
        for part in text.split(',').filter(|p| !p.is_empty()) {
            let (key, offset) = part.split_once('=')?;
            out.insert(LogSource::from_key(key)?, offset.parse().ok()?);
        }
        Some(Cursor(out))
    }

    pub fn get(&self, source: &LogSource) -> u64 {
        self.0.get(source).copied().unwrap_or(0)
    }

    fn set(&mut self, source: &LogSource, offset: u64) {
        self.0.insert(source.clone(), offset);
    }
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (source, offset)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            write!(f, "{}={offset}", source.key())?;
        }
        Ok(())
    }
}

/// One line of a Run's log, `start..end` in its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub source: LogSource,
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// The complete lines of `bytes` (read from `offset`). A chunk as long as
/// [`CHUNK`] with no line end is one (overlong) line; at the end of a Run
/// (`flush`) so is whatever follows the last line end.
fn split(source: &LogSource, offset: u64, bytes: &[u8], flush: bool) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let rest = &bytes[start..];
        let (len, next) = match rest.iter().position(|b| *b == b'\n') {
            Some(i) => (i, i + 1),
            None if flush || (start == 0 && bytes.len() >= CHUNK) => (rest.len(), rest.len()),
            None => break,
        };
        let raw = &rest[..len];
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        out.push(Line {
            source: source.clone(),
            start: offset + start as u64,
            end: offset + (start + next) as u64,
            text: cut(&String::from_utf8_lossy(raw)),
        });
        start += next;
    }
    out
}

fn cut(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_owned();
    }
    let mut end = MAX_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// The lines of `source` from `offset` in one read; empty when there are
/// none (yet).
async fn read_lines(
    host: &dyn Host,
    run: &str,
    source: &LogSource,
    offset: u64,
    flush: bool,
) -> Vec<Line> {
    match host.read_log(run, source, offset, CHUNK).await {
        Ok(bytes) => split(source, offset, &bytes, flush),
        Err(err) => {
            tracing::warn!(run, source = source.key(), %err, "could not read a Run's log");
            Vec::new()
        }
    }
}

/// Every Run's log viewers and their tailers. Cheap to clone.
#[derive(Clone)]
pub struct Logs {
    inner: Arc<Inner>,
}

struct Inner {
    host: Arc<dyn Host>,
    runs: Runs,
    every: Duration,
    tailers: Mutex<HashMap<String, Weak<Tailer>>>,
}

/// The one tailer of a watched live Run, shared by its viewers: it reads
/// what the Run's files gain and hands each new line to every viewer. It
/// stops when its last viewer goes.
struct Tailer {
    run: String,
    lines: broadcast::Sender<Arc<Line>>,
    ended: watch::Receiver<bool>,
    task: tokio::task::AbortHandle,
    logs: Weak<Inner>,
}

impl Drop for Tailer {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(logs) = self.logs.upgrade() {
            let mut tailers = logs.tailers.lock().unwrap();
            if tailers
                .get(&self.run)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), self))
            {
                tailers.remove(&self.run);
            }
        }
    }
}

impl Logs {
    pub fn new(host: Arc<dyn Host>, runs: Runs, every: Duration) -> Logs {
        Logs {
            inner: Arc::new(Inner {
                host,
                runs,
                every: every.min(TAIL_EVERY),
                tailers: Mutex::default(),
            }),
        }
    }

    /// How many Runs have a tailer: the live Runs someone is watching.
    pub fn tailers(&self) -> usize {
        self.inner
            .tailers
            .lock()
            .unwrap()
            .values()
            .filter(|w| w.strong_count() > 0)
            .count()
    }

    /// The live Run's tailer, started if nobody watched it yet. A new one
    /// starts at the files' ends as they are now: a viewer reads what is
    /// there itself, after subscribing.
    async fn tailer(&self, run: &str) -> Arc<Tailer> {
        if let Some(t) = self.existing(run) {
            return t;
        }
        let pos: BTreeMap<LogSource, u64> = self
            .inner
            .host
            .log_sources(run)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut tailers = self.inner.tailers.lock().unwrap();
        if let Some(t) = tailers.get(run).and_then(Weak::upgrade) {
            return t;
        }
        let (lines, _) = broadcast::channel(1024);
        let (ended_tx, ended) = watch::channel(false);
        let task = tokio::spawn(tail(
            self.inner.host.clone(),
            self.inner.runs.clone(),
            run.to_owned(),
            self.inner.every,
            pos,
            lines.clone(),
            ended_tx,
        ))
        .abort_handle();
        let tailer = Arc::new(Tailer {
            run: run.to_owned(),
            lines,
            ended,
            task,
            logs: Arc::downgrade(&self.inner),
        });
        tailers.insert(run.to_owned(), Arc::downgrade(&tailer));
        tailer
    }

    fn existing(&self, run: &str) -> Option<Arc<Tailer>> {
        self.inner
            .tailers
            .lock()
            .unwrap()
            .get(run)
            .and_then(Weak::upgrade)
    }

    /// Where a viewer with no cursor starts: about [`BACKFILL`] before the
    /// end, shared between the files, each at a line start.
    async fn backfill(&self, run: &str) -> Cursor {
        let host = &*self.inner.host;
        let sources = host.log_sources(run).await.unwrap_or_default();
        let share = BACKFILL / sources.len().max(1) as u64;
        let mut cursor = Cursor::default();
        for (source, len) in sources {
            let mut at = len.saturating_sub(share);
            if at > 0 {
                // Start after the first line end at or after `at - 1`.
                let bytes = host
                    .read_log(run, &source, at - 1, share as usize + 1)
                    .await
                    .unwrap_or_default();
                at = match bytes.iter().position(|b| *b == b'\n') {
                    Some(i) => at + i as u64,
                    None => len,
                };
            }
            cursor.set(&source, at);
        }
        cursor
    }

    /// The SSE stream of Run `run`'s log from `from`, or from its backfill.
    pub async fn stream(
        &self,
        run: &str,
        from: Option<Cursor>,
    ) -> Sse<impl Stream<Item = Result<SseEvent, std::convert::Infallible>> + use<>> {
        // Subscribe before reading, so nothing written meanwhile is missed.
        let tail = if self.inner.runs.is_live(run) {
            let tailer = self.tailer(run).await;
            let rx = tailer.lines.subscribe();
            let ended = tailer.ended.clone();
            Some((tailer, rx, ended))
        } else {
            None
        };
        let pos = match from {
            Some(c) => c,
            None => self.backfill(run).await,
        };
        let viewer = Viewer {
            host: self.inner.host.clone(),
            run: run.to_owned(),
            pos,
            pending: VecDeque::new(),
            ending: tail.is_none(),
            tail,
            caught_up: false,
            done: false,
        };
        let stream = futures_util::stream::unfold(viewer, |mut v| async move {
            let out = v.next().await?;
            Some((Ok(out), v))
        });
        Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEPALIVE).text("keepalive"))
    }
}

/// The tailer's task: reads what the Run's files gain every `every` and
/// sends each line, until the Run has ended and its files are read out.
async fn tail(
    host: Arc<dyn Host>,
    runs: Runs,
    run: String,
    every: Duration,
    mut pos: BTreeMap<LogSource, u64>,
    lines: broadcast::Sender<Arc<Line>>,
    ended: watch::Sender<bool>,
) {
    loop {
        let live = runs.is_live(&run);
        for (source, _) in host.log_sources(&run).await.unwrap_or_default() {
            loop {
                let at = pos.get(&source).copied().unwrap_or(0);
                let read = read_lines(&*host, &run, &source, at, !live).await;
                let Some(last) = read.last() else { break };
                pos.insert(source.clone(), last.end);
                for line in read {
                    let _ = lines.send(Arc::new(line));
                }
            }
        }
        if !live {
            let _ = ended.send(true);
            return;
        }
        tokio::time::sleep(every).await;
    }
}

/// What a viewer sends next.
enum Out {
    Line(Line, String),
    End(String),
}

impl Out {
    fn encode(self) -> SseEvent {
        match self {
            Out::Line(line, cursor) => {
                let (event, data) = match &line.source {
                    LogSource::Stdout => (
                        "output",
                        serde_json::json!({ "stream": "stdout", "text": line.text }),
                    ),
                    LogSource::Stderr => (
                        "output",
                        serde_json::json!({ "stream": "stderr", "text": line.text }),
                    ),
                    LogSource::Report => ("report", serde_json::json!({ "text": line.text })),
                    LogSource::Pass(file) => (
                        "pass",
                        serde_json::json!({ "pass": pass_phase(file), "text": line.text }),
                    ),
                };
                SseEvent::default()
                    .id(cursor)
                    .event(event)
                    .data(data.to_string())
            }
            Out::End(cursor) => SseEvent::default().id(cursor).event("end").data("{}"),
        }
    }
}

type Tail = (
    Arc<Tailer>,
    broadcast::Receiver<Arc<Line>>,
    watch::Receiver<bool>,
);

/// One viewer of a Run's log. Its lines come from its own reads of the
/// files until it has caught up, then from the shared tailer; a line it
/// already had is skipped and a gap is read from the file, so a cursor
/// resumes without gaps or duplicates.
struct Viewer {
    host: Arc<dyn Host>,
    run: String,
    pos: Cursor,
    pending: VecDeque<Out>,
    tail: Option<Tail>,
    caught_up: bool,
    /// The Run has ended: read the files out, then end.
    ending: bool,
    done: bool,
}

impl Viewer {
    async fn next(&mut self) -> Option<SseEvent> {
        loop {
            if let Some(out) = self.pending.pop_front() {
                return Some(out.encode());
            }
            if self.done {
                return None;
            }
            if !self.caught_up {
                self.caught_up = !self.read_round().await;
                continue;
            }
            let Some((_, rx, ended)) = self.tail.as_mut().filter(|_| !self.ending) else {
                self.done = true;
                self.tail = None;
                self.pending.push_back(Out::End(self.pos.to_string()));
                continue;
            };
            let got = tokio::select! {
                got = rx.recv() => got.map(Some),
                _ = ended.wait_for(|e| *e) => Ok(None),
            };
            match got {
                Ok(Some(line)) => self.take(&line),
                Err(broadcast::error::RecvError::Lagged(_)) => self.caught_up = false,
                // The tailer is done: read the files out.
                Ok(None) | Err(broadcast::error::RecvError::Closed) => {
                    self.ending = true;
                    self.caught_up = false;
                }
            }
        }
    }

    /// A line from the tailer.
    fn take(&mut self, line: &Line) {
        let at = self.pos.get(&line.source);
        if line.start == at {
            self.push(line.clone());
        } else if line.start > at {
            // A gap: read it from the file.
            self.caught_up = false;
        }
    }

    fn push(&mut self, line: Line) {
        self.pos.set(&line.source, line.end);
        let cursor = self.pos.to_string();
        self.pending.push_back(Out::Line(line, cursor));
    }

    /// One read of every file from the viewer's position; whether it found
    /// anything.
    async fn read_round(&mut self) -> bool {
        let sources = self
            .host
            .log_sources(&self.run)
            .await
            .unwrap_or_default();
        let mut found = false;
        for (source, _) in sources {
            let at = self.pos.get(&source);
            let lines = read_lines(&*self.host, &self.run, &source, at, self.ending).await;
            if lines.is_empty() {
                self.pos.set(&source, at);
                continue;
            }
            found = true;
            for line in lines {
                self.push(line);
            }
        }
        found
    }
}
