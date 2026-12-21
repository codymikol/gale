//! The touch gate (US-6, R-RUN-2, AC 5): two issues whose touch-sets
//! overlap never run together, and the waiting one says which issue it
//! overlaps. A touch-set is the body's `## Touches` plus the open PR's
//! changed files (on spindrift's `agent/issue-<N>` branch).
//!
//! These gales do not admit on their own: each test runs its passes.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use gale::capacity::GIB;
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::set_dispatch;
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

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

/// Adds `acme/api`, waits for it to be Prepared, and leaves room for many
/// Runs.
async fn ready(gale: &TestGale) {
    gale.forge.spindrift_repo("acme/api", &Default::default());
    gale.github.repo("acme/api");
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": "acme/api" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    until(gale, "/api/consumers/api", "a Prepared revision", |c| {
        !c["prepared"].is_null() && c["prepare"].is_null()
    })
    .await;
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/settings",
            json!({
                "capacity_bytes": 100 * GIB,
                "overhead_bytes": GIB,
                "prepare_reservation_bytes": 2 * GIB,
                "hold_wait_seconds": 600,
                "retention_days": 30
            }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    // Every Run keeps going until its `gate-<issue>-end` is removed.
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
}

fn gate(gale: &TestGale, issue: u64) -> PathBuf {
    let path = gale.bin.join(format!("gate-{issue}-end"));
    std::fs::write(&path, "").unwrap();
    path
}

fn issue(gale: &TestGale, number: u64, body: &str) {
    gale.github.issue(
        "acme/api",
        FakeIssue::new(number, &format!("Issue {number}"))
            .label(DISPATCH)
            .body(body),
    );
}

async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
}

async fn live(gale: &TestGale) -> Vec<u64> {
    let mut out: Vec<u64> = get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["live"] == true)
        .map(|r| r["issue"].as_u64().unwrap())
        .collect();
    out.sort();
    out
}

async fn row(gale: &TestGale, number: u64) -> Value {
    let q = get(gale, "/api/consumers/api/queue").await;
    q["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == number)
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn two_issues_whose_touches_overlap_never_run_together() {
    let gale = TestGale::start().await;
    ready(&gale).await;
    let end_1 = gate(&gale, 1);
    gate(&gale, 2);
    gate(&gale, 3);
    issue(&gale, 1, "Do it.\n\n## Touches\n- src/api/**\n");
    issue(&gale, 2, "## Touches\n- docs/*.md\n- src/api/handlers.rs\n");
    issue(&gale, 3, "## Touches\n- docs/guide/*.md\n");

    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, [1, 3], "#2 overlaps #1 in the same pass");
    let r = row(&gale, 2).await;
    assert_eq!(r["status"], "touch_gated");
    assert_eq!(r["verdict"], "touch_gated");
    assert_eq!(
        r["reason"],
        "Touch-gated: touches src/api/handlers.rs overlap #1."
    );
    assert_eq!(r["touches"], json!(["docs/*.md", "src/api/handlers.rs"]));

    // spindrift swaps #1's label on claiming it: gale now reads its
    // touches on its own. #2 still waits for the live Run.
    gale.github.issue(
        "acme/api",
        FakeIssue::new(1, "Issue 1")
            .label("agent-in-progress")
            .body("## Touches\n- src/api/**\n"),
    );
    poll_and_pass(&gale).await;
    assert_eq!(live(&gale).await, [1, 3]);
    assert_eq!(
        row(&gale, 2).await["reason"],
        "Touch-gated: touches src/api/handlers.rs overlap #1."
    );

    // Once #1 ends, #2 goes.
    std::fs::remove_file(end_1).unwrap();
    for _ in 0..400 {
        if !live(&gale).await.contains(&1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    gale.github.issue(
        "acme/api",
        FakeIssue::new(1, "Issue 1")
            .label("agent-complete")
            .closed(),
    );
    poll_and_pass(&gale).await;
    assert_eq!(live(&gale).await, [2, 3]);
}

#[tokio::test]
async fn an_open_prs_changed_files_count_as_touches() {
    let gale = TestGale::start().await;
    ready(&gale).await;
    gate(&gale, 1);
    gate(&gale, 2);
    // #1 declares nothing, but its open PR changes src/lib.rs.
    issue(&gale, 1, "No touches declared.");
    gale.github
        .pull("acme/api", "agent/issue-1", &["src/lib.rs", "README.md"]);
    // A PR off spindrift's branch does not count.
    gale.github.pull("acme/api", "feature/x", &["src/main.rs"]);
    poll_and_pass(&gale).await;
    assert_eq!(live(&gale).await, [1]);

    issue(&gale, 2, "## Touches\n- src/*.rs\n");
    issue(&gale, 3, "## Touches\n- src/main.rs\n");
    gate(&gale, 3);
    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, [1, 3]);
    assert_eq!(
        row(&gale, 2).await["reason"],
        "Touch-gated: touches src/*.rs overlap #1."
    );
    assert_eq!(
        row(&gale, 1).await["status"],
        "running",
        "the live Run shows on its row"
    );
}
