//! A Run's live log (US-7, AC 6): Pass logs hardlinked into the Run
//! directory (R-SUP-7) and `GET /api/runs/{id}/log` (R-API-2).
//!
//! The fake spindrift writes its Pass logs where spindrift `v0.39.1` does,
//! `.spindrift/logs/issue-<N>[-fix-K|-conflict-resolve].log` under the
//! Clone, named by each `box` record's `pass_log` (R-SPN-2).

mod support;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::set_dispatch;
use support::sse::{Frame, Stream};
use support::{TestGale, body_json, request, request_json};

async fn get(gale: &TestGale, path: &str) -> Value {
    body_json(gale.send_authed(request("GET", path)).await).await
}

async fn until(gale: &TestGale, path: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..400 {
        last = get(gale, path).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{path} never got {what}: {last:#}");
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// A gale with `acme/api` Prepared, launching on its own.
async fn ready() -> TestGale {
    let gale = TestGale::start_tuned(|_, options| options.admit = true).await;
    gale.forge.consumer_repo("acme/api");
    gale.github.repo("acme/api");
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": "acme/api" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    until(&gale, "/api/consumers/api", "a Prepared revision", |c| {
        !c["prepared"].is_null() && c["prepare"].is_null()
    })
    .await;
    gale
}

/// Launches issue `n` running `script`; returns the Run's id.
async fn launch(gale: &TestGale, n: u64, script: &str) -> String {
    set_dispatch(&gale.bin, script);
    gale.github.issue(
        "acme/api",
        FakeIssue::new(n, &format!("Issue {n}")).label("agent-ready"),
    );
    gale.app.state().poller.poll_now().await;
    let page = until(gale, "/api/runs", "a Run", |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == n)
    })
    .await;
    page["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["issue"] == n)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn gate(gale: &TestGale, issue: u64, name: &str) -> PathBuf {
    let path = gale.bin.join(format!("gate-{issue}-{name}"));
    std::fs::write(&path, "").unwrap();
    path
}

fn open(path: &Path) {
    std::fs::remove_file(path).unwrap();
}

fn run_dir(gale: &TestGale, id: &str) -> PathBuf {
    gale.app.data_dir().runs_dir().join(id)
}

fn clone_logs(gale: &TestGale) -> PathBuf {
    gale.app.data_dir().repos_dir().join("api/.spindrift/logs")
}

/// Two Box passes, each writing its Pass log only after its `box` record.
const TWO_PASSES: &str = r#"
mkdir -p .spindrift/logs
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'.log"}'
gate log
echo "initial pass says hi" >> .spindrift/logs/issue-$FAKE_ISSUE.log
gate fix
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"fix-pass-1","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'-fix-1.log"}'
echo "fix pass says hi" >> .spindrift/logs/issue-$FAKE_ISSUE-fix-1.log
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#;

#[tokio::test]
async fn each_pass_log_is_hardlinked_into_the_run_directory_as_soon_as_it_appears() {
    let gale = ready().await;
    let gates = ["log", "fix", "end"].map(|g| gate(&gale, 12, g));
    let id = launch(&gale, 12, TWO_PASSES).await;
    until(&gale, &format!("/api/runs/{id}"), "running", |r| {
        r["state"] == "running"
    })
    .await;
    let pass = run_dir(&gale, &id).join("pass");

    // The box record came before its Pass log: gale waits for it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!pass.join("issue-12.log").exists());
    open(&gates[0]);
    let linked = pass.join("issue-12.log");
    eventually("the initial Pass log is linked", || linked.exists()).await;
    let original = clone_logs(&gale).join("issue-12.log");
    assert_eq!(
        std::fs::metadata(&linked).unwrap().ino(),
        std::fs::metadata(&original).unwrap().ino(),
        "a hardlink, not a copy"
    );

    open(&gates[1]);
    let fix = pass.join("issue-12-fix-1.log");
    eventually("the fix Pass log is linked", || fix.exists()).await;
    assert_eq!(std::fs::read_to_string(&fix).unwrap(), "fix pass says hi\n");
    open(&gates[2]);
    until(&gale, &format!("/api/runs/{id}"), "settled", |r| {
        r["state"] == "settled"
    })
    .await;
}

/// "As soon as it appears" holds across a gale restart: a Pass log named
/// by a `box` record the last gale read, but not there yet when it
/// stopped, is linked by the next.
#[tokio::test]
async fn a_pass_log_named_before_a_restart_is_linked_after_it() {
    let gale = ready().await;
    let gates = ["log", "fix", "end"].map(|g| gate(&gale, 12, g));
    let id = launch(&gale, 12, TWO_PASSES).await;
    until(&gale, &format!("/api/runs/{id}"), "running", |r| {
        r["state"] == "running"
    })
    .await;
    // The `box` record is read and its offset saved.
    tokio::time::sleep(Duration::from_millis(100)).await;

    let gale = gale.restart().await;
    open(&gates[0]);

    let linked = run_dir(&gale, &id).join("pass/issue-12.log");
    eventually("the initial Pass log is linked", || linked.exists()).await;
    open(&gates[1]);
    open(&gates[2]);
    until(&gale, &format!("/api/runs/{id}"), "settled", |r| {
        r["state"] == "settled"
    })
    .await;
}

async fn watch(gale: &TestGale, id: &str, from: Option<&str>) -> Stream {
    let uri = match from {
        Some(c) => format!("/api/runs/{id}/log?from={}", encode(c)),
        None => format!("/api/runs/{id}/log"),
    };
    Stream::new(gale.send_authed(request("GET", &uri)).await)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Reads events until one satisfies `done`; returns every event read.
async fn read_until(stream: &mut Stream, what: &str, done: impl Fn(&Frame) -> bool) -> Vec<Frame> {
    let mut seen = Vec::new();
    loop {
        let Some(f) = stream.try_next_event(Duration::from_secs(10)).await else {
            panic!("never got {what}; saw {seen:#?}");
        };
        let stop = done(&f);
        seen.push(f);
        if stop {
            return seen;
        }
    }
}

fn says(f: &Frame, event: &str, text: &str) -> bool {
    f.event.as_deref() == Some(event) && f.json()["text"] == text
}

/// Talks on stdout and stderr, reports, and writes two Pass logs, each
/// step behind a gate.
const TALKING: &str = r#"
mkdir -p .spindrift/logs
echo "launcher starting"
echo "a warning" >&2
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'.log"}'
echo "agent line 1" >> .spindrift/logs/issue-$FAKE_ISSUE.log
gate more
echo "agent line 2" >> .spindrift/logs/issue-$FAKE_ISSUE.log
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"fix-pass-1","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'-fix-1.log"}'
echo "fixer line" >> .spindrift/logs/issue-$FAKE_ISSUE-fix-1.log
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
echo "launcher done"
"#;

#[tokio::test]
async fn opening_a_live_run_streams_its_output_report_and_pass_lines() {
    let gale = ready().await;
    let gates = ["more", "end"].map(|g| gate(&gale, 7, g));
    let id = launch(&gale, 7, TALKING).await;
    let linked = run_dir(&gale, &id).join("pass/issue-7.log");
    eventually("the Pass log is linked", || linked.exists()).await;

    let mut stream = watch(&gale, &id, None).await;
    let mut seen = Vec::new();
    for (event, text) in [
        ("output", "launcher starting"),
        ("output", "a warning"),
        ("pass", "agent line 1"),
    ] {
        if !seen.iter().any(|f| says(f, event, text)) {
            seen.extend(read_until(&mut stream, text, |f| says(f, event, text)).await);
        }
    }
    let line = |event: &str, text: &str| seen.iter().find(|f| says(f, event, text)).unwrap().json();
    assert_eq!(line("output", "launcher starting")["stream"], "stdout");
    assert_eq!(line("output", "a warning")["stream"], "stderr");
    assert_eq!(line("pass", "agent line 1")["pass"], "initial");
    let reports: Vec<Value> = seen
        .iter()
        .filter(|f| f.event.as_deref() == Some("report"))
        .map(|f| serde_json::from_str(f.json()["text"].as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(reports.len(), 1, "{seen:#?}");
    assert_eq!(reports[0]["event"], "box");
    assert!(
        seen.iter().all(|f| f.id.is_some()),
        "every line has a cursor"
    );

    // Lines written later stream as they are written.
    open(&gates[0]);
    let mut later = Vec::new();
    for text in ["agent line 2", "fixer line"] {
        if !later.iter().any(|f| says(f, "pass", text)) {
            later.extend(read_until(&mut stream, text, |f| says(f, "pass", text)).await);
        }
    }
    let fix = later
        .iter()
        .find(|f| says(f, "pass", "fixer line"))
        .unwrap();
    assert_eq!(fix.json()["pass"], "fix-pass-1");
    open(&gates[1]);
    let rest = read_until(&mut stream, "the end", |f| {
        f.event.as_deref() == Some("end")
    })
    .await;
    assert!(
        rest.iter().any(|f| says(f, "output", "launcher done")),
        "{rest:#?}"
    );
    assert!(
        rest.iter().any(|f| f.event.as_deref() == Some("report")
            && f.json()["text"].as_str().unwrap().contains("settled")),
        "{rest:#?}"
    );
    // The stream ends with the Run.
    assert!(stream.next_event().await.is_none());
}

/// Writes `$1` numbered lines (from `$2`) to stdout and the Pass log.
const COUNTING: &str = r#"
mkdir -p .spindrift/logs
lines() { i=$2; while [ $i -lt $(( $2 + $1 )) ]; do echo "out $i"; echo "agent $i" >> .spindrift/logs/issue-$FAKE_ISSUE.log; i=$((i+1)); done; }
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","pass_log":".spindrift/logs/issue-'$FAKE_ISSUE'.log"}'
lines 50 0
gate more
lines 50 50
gate end
lines 50 100
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#;

fn texts(frames: &[Frame], event: &str) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f.event.as_deref() == Some(event))
        .map(|f| f.json()["text"].as_str().unwrap().to_owned())
        .collect()
}

fn numbered(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix} {i}")).collect()
}

#[tokio::test]
async fn reconnecting_with_a_cursor_resumes_without_gaps_or_duplicates() {
    let gale = ready().await;
    let gates = ["more", "end"].map(|g| gate(&gale, 3, g));
    let id = launch(&gale, 3, COUNTING).await;
    let linked = run_dir(&gale, &id).join("pass/issue-3.log");
    eventually("the Pass log has 50 lines", || {
        std::fs::read_to_string(&linked).is_ok_and(|t| t.lines().count() == 50)
    })
    .await;

    // A first visit reads part of the log and goes away.
    let mut first = watch(&gale, &id, None).await;
    let mut seen = Vec::new();
    for (event, text) in [("pass", "agent 49"), ("output", "out 49")] {
        if !seen.iter().any(|f| says(f, event, text)) {
            seen.extend(read_until(&mut first, text, |f| says(f, event, text)).await);
        }
    }
    let cursor = seen.last().unwrap().id.clone().unwrap();
    drop(first);
    open(&gates[0]);
    eventually("more lines", || {
        std::fs::read_to_string(&linked).is_ok_and(|t| t.lines().count() == 100)
    })
    .await;

    // The browser comes back with the last cursor as `Last-Event-ID`.
    let mut req = request("GET", &format!("/api/runs/{id}/log"));
    req.headers_mut()
        .insert("last-event-id", cursor.parse().unwrap());
    let mut second = Stream::new(gale.send_authed(req).await);
    seen.extend(read_until(&mut second, "agent 99", |f| says(f, "pass", "agent 99")).await);
    let cursor = seen.last().unwrap().id.clone().unwrap();
    drop(second);
    open(&gates[1]);

    // And again with `from`, after the Run ended.
    until(&gale, &format!("/api/runs/{id}"), "settled", |r| {
        r["state"] == "settled"
    })
    .await;
    let mut third = watch(&gale, &id, Some(&cursor)).await;
    seen.extend(read_until(&mut third, "the end", |f| f.event.as_deref() == Some("end")).await);

    assert_eq!(texts(&seen, "pass"), numbered("agent", 150));
    assert_eq!(texts(&seen, "output"), numbered("out", 150));
    assert_eq!(texts(&seen, "report").len(), 2);
}

#[tokio::test]
async fn viewers_of_a_run_share_one_tailer_which_stops_when_they_all_leave() {
    let gale = ready().await;
    let end = gate(&gale, 4, "end");
    let id = launch(&gale, 4, TALKING).await;
    let logs = gale.app.state().logs.clone();
    assert_eq!(logs.tailers(), 0, "nobody watches yet");

    let mut a = watch(&gale, &id, None).await;
    let mut b = watch(&gale, &id, None).await;
    for s in [&mut a, &mut b] {
        read_until(s, "launcher starting", |f| {
            says(f, "output", "launcher starting")
        })
        .await;
    }
    assert_eq!(logs.tailers(), 1);
    drop(a);
    assert_eq!(logs.tailers(), 1, "one viewer is left");
    drop(b);
    eventually("the tailer stopped", || logs.tailers() == 0).await;
    open(&end);
}

#[tokio::test]
async fn an_ended_runs_log_is_its_last_64_kb_then_the_end() {
    let gale = ready().await;
    let id = launch(
        &gale,
        5,
        r#"
i=0; while [ $i -lt 3000 ]; do echo "a line of output number $i"; i=$((i+1)); done
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    )
    .await;
    until(&gale, &format!("/api/runs/{id}"), "settled", |r| {
        r["state"] == "settled"
    })
    .await;

    let mut stream = watch(&gale, &id, None).await;
    let seen = read_until(&mut stream, "the end", |f| {
        f.event.as_deref() == Some("end")
    })
    .await;
    let out = texts(&seen, "output");
    let bytes: usize = out.iter().map(|l| l.len() + 1).sum();
    assert!(
        (16 * 1024..=64 * 1024).contains(&bytes),
        "about 64 KB of backfill, at line starts: {bytes}"
    );
    assert_eq!(out.last().unwrap(), "a line of output number 2999");
    assert!(out[0].starts_with("a line of output number "), "{}", out[0]);
    assert_eq!(
        gale.app.state().logs.tailers(),
        0,
        "an ended Run needs none"
    );
    assert!(stream.next_event().await.is_none());
}

#[tokio::test]
async fn an_unknown_run_or_a_bad_cursor_is_refused() {
    let gale = ready().await;
    let res = gale
        .send_authed(request("GET", "/api/runs/01ARZ3NDEKTSV4RRFFQ69G5FAV/log"))
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let id = launch(&gale, 6, "echo hi\n").await;
    let res = gale
        .send_authed(request(
            "GET",
            &format!("/api/runs/{id}/log?from=..%2Fetc%3D1"),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"]["code"], "bad_cursor");
}

#[tokio::test]
async fn the_issue_panel_and_its_log_are_served() {
    let gale = TestGale::start().await;
    let text = |path: &'static str| {
        let gale = &gale;
        async move {
            let res = gale.send_authed(request("GET", path)).await;
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            support::body_text(res).await
        }
    };
    let main = text("/main.js").await;
    for c in ["gale-issue-detail", "gale-log"] {
        assert!(
            main.contains(&format!("./components/{c}.js")),
            "main.js lacks {c}"
        );
    }
    let panel = text("/components/gale-panel.js").await;
    assert!(panel.contains("gale-issue-detail"));
    let detail = text("/components/gale-issue-detail.js").await;
    assert!(detail.contains("createElement('gale-log')"));
    let log = text("/components/gale-log.js").await;
    assert!(log.contains("logStreams.open"), "the one shared log stream");
    text("/runs.js").await;
}
