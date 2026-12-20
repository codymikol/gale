//! spindrift's fd-3 report (R-SUP-2, R-SUP-3, R-SPN-2).
//!
//! A Run's spindrift writes one JSON object per line to fd 3, a pipe its
//! wrapper relays into `report.jsonl` (ADR 0006). The protocol is internal to
//! spindrift (`internal/report/report.go`, ADR 0053 there): lines are at most
//! [`MAX_LINE`] bytes with their `\n`, and readers skip malformed lines and
//! unknown events. `tests/report.rs` pins the records as `v0.39.1` writes
//! them.
//!
//! [`Tail`] reads `report.jsonl` from a saved byte offset: it takes only
//! `\n`-terminated lines, so a record the relay has copied only in part
//! waits for the rest, and the offset it hands back always sits at a line
//! start. EOF means "nothing new yet"; whether the Run exited comes from its
//! `exit_code` file, never from the report.

use serde_json::Value;

/// The longest line spindrift writes, `\n` included (`report.MaxLine`).
pub const MAX_LINE: usize = 4096;

/// What a `settled` record says the issue ended up at: the Run's outcome
/// (R-RUN-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettledState {
    Complete,
    Failed,
    Recoverable,
    Ambiguous,
}

impl SettledState {
    pub fn parse(text: &str) -> Option<SettledState> {
        Some(match text {
            "complete" => SettledState::Complete,
            "failed" => SettledState::Failed,
            "recoverable" => SettledState::Recoverable,
            "ambiguous" => SettledState::Ambiguous,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SettledState::Complete => "complete",
            SettledState::Failed => "failed",
            SettledState::Recoverable => "recoverable",
            SettledState::Ambiguous => "ambiguous",
        }
    }
}

/// One report record gale reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// The Box image is being built (keyless, during bootstrap).
    ImageBuild { state: String },
    /// A Box pass started: `initial`, `fix-pass-N`, `conflict-resolve`, or
    /// `recover` (which runs no Box, so has no Pass log).
    Box {
        issue: u64,
        phase: String,
        pass_log: Option<String>,
        record_id: Option<String>,
    },
    /// The model behind the Box changed.
    Model { issue: u64, model: String },
    /// The host waits on CI for the issue's PR: the Run is gating.
    CiWait { issue: u64, pr_url: Option<String> },
    /// The issue settled: the Run's outcome, written once at the end.
    Settled {
        issue: u64,
        state: SettledState,
        note: Option<String>,
        pr_url: Option<String>,
        record_id: Option<String>,
    },
    /// An event gale does not use (`not_due`, or one newer than gale).
    Other { event: String },
}

impl Record {
    /// Parses one line (without its `\n`). `None` when it is malformed: not
    /// a JSON object, no event, or a known event missing what it must carry.
    pub fn parse(line: &[u8]) -> Option<Record> {
        let v: Value = serde_json::from_slice(line).ok()?;
        let obj = v.as_object()?;
        let event = obj.get("event")?.as_str()?;
        let text = |k: &str| {
            obj.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let issue = || text("issue")?.parse::<u64>().ok();
        Some(match event {
            "image_build" => Record::ImageBuild {
                state: text("state")?,
            },
            "box" => Record::Box {
                issue: issue()?,
                phase: text("phase")?,
                pass_log: text("pass_log"),
                record_id: text("record_id"),
            },
            "model" => Record::Model {
                issue: issue()?,
                model: text("model")?,
            },
            "ci_wait" => Record::CiWait {
                issue: issue()?,
                pr_url: text("pr_url"),
            },
            "settled" => Record::Settled {
                issue: issue()?,
                state: SettledState::parse(&text("state")?)?,
                note: text("note"),
                pr_url: text("pr_url"),
                record_id: text("record_id"),
            },
            other => Record::Other {
                event: other.to_owned(),
            },
        })
    }
}

/// Reads `report.jsonl` from a saved offset (R-SUP-3).
#[derive(Debug, Clone)]
pub struct Tail {
    offset: u64,
    /// Inside a line already longer than [`MAX_LINE`], discarded up to its
    /// newline. Not saved: after a restart its tail parses as malformed and
    /// is skipped all the same.
    skipping: bool,
}

impl Tail {
    pub fn new(offset: u64) -> Tail {
        Tail {
            offset,
            skipping: false,
        }
    }

    /// The offset to read from next, and to save.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Takes `bytes`, the file's content from [`Tail::offset`] on (to EOF
    /// or a read limit), and returns the records of its complete lines.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Record> {
        let mut records = Vec::new();
        let mut start = 0;
        while let Some(end) = bytes[start..].iter().position(|b| *b == b'\n') {
            let line = &bytes[start..start + end];
            let skipping = std::mem::replace(&mut self.skipping, false);
            if !skipping
                && line.len() < MAX_LINE
                && let Some(record) = Record::parse(line)
            {
                records.push(record);
            }
            start += end + 1;
        }
        let rest = bytes.len() - start;
        if self.skipping || rest >= MAX_LINE {
            // A fragment that can no longer be a line: drop it as it grows.
            self.skipping = true;
            start = bytes.len();
        }
        self.offset += start as u64;
        records
    }
}
