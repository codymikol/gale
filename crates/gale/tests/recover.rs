//! The recover Kind and Stranded issues (US-8, R-REC-1, R-REC-2, R-REC-4,
//! R-RUN-6, AC 9): gale runs `spindrift recover <N>` where spindrift's
//! failures are recoverable, and holds issues left half-worked outside gale.
//!
//! spindrift's state for an issue sits in the Clone's `.spindrift/`: the
//! Dispatch Record store (`dispatch-records.db`), the outbox bundle
//! (`outbox/<N>/seam.bundle`), the recover attempt record
//! (`logs/issue-<N>.recover.json`) and the claim lock
//! (`logs/issue-<N>.lock`, a `flock`).
//!
//! These gales do not admit on their own: each test runs its passes.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use gale::actor::Actor;
use gale::secrets::{Name, NewSecret, Scope};
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::{log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";
const FAILED: &str = "agent-failed";
const IN_PROGRESS: &str = "agent-in-progress";

async fn get(gale: &TestGale, path: &str) -> Value {
    body_json(gale.send_authed(request("GET", path)).await).await
}

async fn post(gale: &TestGale, path: &str) -> (StatusCode, Value) {
    let res = gale.send_authed(request("POST", path)).await;
    let status = res.status();
    (status, body_json(res).await)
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

/// A gale with `acme/api` Prepared.
async fn ready() -> TestGale {
    let gale = TestGale::start().await;
    gale.git.consumer_repo("acme/api");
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

fn spindrift_dir(gale: &TestGale) -> PathBuf {
    let dir = gale
        .app
        .data_dir()
        .repos_dir()
        .join("api")
        .join(".spindrift");
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    dir
}

/// Records a Dispatch Record of #`n` that settled failed with `reason`, in
/// spindrift's store (`internal/dispatchrecord`, the columns gale reads).
fn failed_record(gale: &TestGale, n: u64, reason: &str, note: &str) {
    let db = rusqlite::Connection::open(spindrift_dir(gale).join("dispatch-records.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS records (record_id TEXT PRIMARY KEY, kind TEXT NOT NULL, \
         dispatch_key TEXT NOT NULL, claim_time INTEGER NOT NULL, attribution TEXT NOT NULL, \
         outcome TEXT NOT NULL, reason TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', \
         settled_seq INTEGER);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO records (record_id, kind, dispatch_key, claim_time, attribution, outcome, \
         reason, note) VALUES (?1, 'work', ?2, ?3, '', 'failed', ?4, ?5)",
        rusqlite::params![
            format!("rec-{n}-{reason}"),
            n.to_string(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64,
            reason,
            note
        ],
    )
    .unwrap();
}

/// Leaves an outbox bundle for #`n`.
fn bundle(gale: &TestGale, n: u64) {
    let dir = spindrift_dir(gale).join("outbox").join(n.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("seam.bundle"), format!("bundle of #{n}")).unwrap();
}

/// Writes #`n`'s recover attempt record, for its current bundle.
fn recover_record(gale: &TestGale, n: u64, gave_up: bool) {
    use sha2::Digest;
    let bundle =
        std::fs::read(spindrift_dir(gale).join(format!("outbox/{n}/seam.bundle"))).unwrap();
    let id = hex::encode(sha2::Sha256::digest(&bundle));
    std::fs::write(
        spindrift_dir(gale).join(format!("logs/issue-{n}.recover.json")),
        json!({"count": 3, "last": "2026-12-20T10:00:00Z", "bundle": id, "gave_up": gave_up})
            .to_string(),
    )
    .unwrap();
}

fn issue(gale: &TestGale, n: u64, labels: &[&str], body: &str) {
    let mut i = FakeIssue::new(n, &format!("Issue {n}")).body(body);
    for l in labels {
        i = i.label(l);
    }
    gale.github.issue("acme/api", i);
}

async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
}

async fn runs(gale: &TestGale) -> Vec<Value> {
    get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .clone()
}

async fn until_run(gale: &TestGale, n: u64, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let page = until(gale, "/api/runs", what, |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == n && done(r))
    })
    .await;
    page["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["issue"] == n && done(r))
        .unwrap()
        .clone()
}

async fn row(gale: &TestGale, n: u64) -> Value {
    get(gale, "/api/consumers/api/queue").await["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == n)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The issue's Actions, `(what, actor)`, oldest first.
async fn timeline(gale: &TestGale, n: u64) -> Vec<(String, String)> {
    let acts = get(gale, &format!("/api/activity?issue=api/{n}")).await;
    let mut out: Vec<(String, String)> = acts["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["what"].as_str().unwrap().to_owned(),
                a["actor"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.reverse();
    out
}

/// A recover that adopts and lands: `box` (phase recover), then settles.
const RECOVERS: &str = r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"recover"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
exit 0
"#;

#[tokio::test]
async fn an_issue_failed_with_relay_failed_gets_a_recover_run_by_gale() {
    let gale = ready().await;
    set_dispatch(&gale.bin, RECOVERS);
    failed_record(
        &gale,
        7,
        "relay-failed",
        "relay-failed: the bundle relay failed",
    );
    issue(&gale, 7, &[FAILED], "");

    gale.app.state().poller.poll_now().await;
    let item = row(&gale, 7).await;
    assert_eq!(item["kind"], "recover", "{item:#}");
    assert_eq!(item["status"], "recover");
    assert!(
        item["reason"].as_str().unwrap().contains("relay-failed"),
        "{item:#}"
    );
    gale.app.state().admission.pass().await;

    let run = until_run(&gale, 7, "settled", |r| r["live"] == false).await;
    assert_eq!(run["kind"], "recover");
    assert_eq!(run["actor"], "gale");
    assert_eq!(run["outcome"], "complete");
    assert!(
        log(&gale.bin)
            .lines()
            .any(|l| l.starts_with("launch ") && l.contains("-- recover 7 ")),
        "{}",
        log(&gale.bin)
    );
    assert_eq!(
        timeline(&gale, 7).await,
        [("launch".to_owned(), "gale".to_owned())]
    );
}

#[tokio::test]
async fn an_explicit_failure_never_triggers_recover() {
    let gale = ready().await;
    failed_record(&gale, 8, "ci-red", "CI red with no fix pass budget");
    issue(&gale, 8, &[FAILED], "");
    // box-failed is unexpected only with an outbox bundle.
    failed_record(&gale, 9, "box-failed", "the Box failed");
    issue(&gale, 9, &[FAILED], "");
    // No Dispatch Record: gale cannot tell, so it leaves it.
    issue(&gale, 10, &[FAILED], "");

    poll_and_pass(&gale).await;

    for n in [8, 9, 10] {
        assert_eq!(row(&gale, n).await, Value::Null, "#{n}");
    }
    assert!(runs(&gale).await.is_empty());
}

#[tokio::test]
async fn box_failed_with_an_outbox_bundle_is_recovered() {
    let gale = ready().await;
    set_dispatch(&gale.bin, RECOVERS);
    failed_record(&gale, 9, "box-failed", "the Box failed");
    bundle(&gale, 9);
    issue(&gale, 9, &[FAILED], "");

    poll_and_pass(&gale).await;

    let run = until_run(&gale, 9, "ended", |r| r["live"] == false).await;
    assert_eq!(run["kind"], "recover");
}

#[tokio::test]
async fn the_other_unexpected_reasons_are_recovered() {
    let gale = ready().await;
    failed_record(&gale, 1, "landing-failed", "the PR could not land");
    failed_record(
        &gale,
        2,
        "",
        "fix-relay-failed: its commits never reached the PR",
    );
    failed_record(&gale, 3, "", "mergeable-unknown");
    failed_record(
        &gale,
        4,
        "",
        "status=rebase-push-retries-exhausted attempts=3",
    );
    failed_record(&gale, 5, "merge-guard-check-error", "");
    for n in 1..=5 {
        issue(&gale, n, &[FAILED], "");
    }

    gale.app.state().poller.poll_now().await;

    for n in 1..=5 {
        assert_eq!(row(&gale, n).await["status"], "recover", "#{n}");
    }
}

#[tokio::test]
async fn gave_up_stops_further_recover_attempts() {
    let gale = ready().await;
    failed_record(&gale, 11, "relay-failed", "");
    bundle(&gale, 11);
    recover_record(&gale, 11, true);
    issue(&gale, 11, &[FAILED], "");
    // A give-up for an older bundle does not count.
    failed_record(&gale, 12, "relay-failed", "");
    bundle(&gale, 12);
    recover_record(&gale, 12, true);
    bundle_again(&gale, 12);
    issue(&gale, 12, &[FAILED], "");

    gale.app.state().poller.poll_now().await;

    assert_eq!(row(&gale, 11).await, Value::Null);
    assert_eq!(row(&gale, 12).await["status"], "recover");
}

fn bundle_again(gale: &TestGale, n: u64) {
    let dir = spindrift_dir(gale).join("outbox").join(n.to_string());
    std::fs::write(dir.join("seam.bundle"), format!("a new bundle of #{n}")).unwrap();
}

/// A failed Run whose work survives (an outbox bundle or an open PR)
/// offers Recover, which launches `recover <N>` now as the Operator.
#[tokio::test]
async fn recover_launches_recover_n_now_and_shows_in_the_timeline() {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"fix-exhausted","pr_url":"https://github.com/acme/api/pull/3"}'
exit 0
"#,
    );
    issue(&gale, 14, &[DISPATCH], "");
    poll_and_pass(&gale).await;
    let run = until_run(&gale, 14, "failed", |r| r["live"] == false).await;
    assert_eq!(run["status"], "failed");
    assert_eq!(run["controls"], json!(["retry", "recover"]));
    issue(&gale, 14, &[FAILED], "");
    set_dispatch(&gale.bin, RECOVERS);
    let id = run["id"].as_str().unwrap();

    let (status, body) = post(&gale, &format!("/api/runs/{id}/recover")).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    assert_eq!(body["kind"], "recover");
    assert_eq!(body["actor"], "operator");
    assert_ne!(body["id"], id);
    until_run(&gale, 14, "the recover settled", |r| {
        r["kind"] == "recover" && r["live"] == false
    })
    .await;
    assert!(
        log(&gale.bin)
            .lines()
            .any(|l| l.starts_with("launch ") && l.contains("-- recover 14 ")),
        "{}",
        log(&gale.bin)
    );
    assert_eq!(
        timeline(&gale, 14).await,
        [
            ("launch".to_owned(), "gale".to_owned()),
            ("recover".to_owned(), "operator".to_owned()),
            ("launch".to_owned(), "operator".to_owned()),
        ]
    );
}

#[tokio::test]
async fn recover_runs_a_secret_command_outside_the_launch_lock() {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"fix-exhausted","pr_url":"https://github.com/acme/api/pull/3"}'
exit 0
"#,
    );
    issue(&gale, 14, &[DISPATCH], "");
    poll_and_pass(&gale).await;
    let run = until_run(&gale, 14, "failed", |r| r["live"] == false).await;
    issue(&gale, 14, &[FAILED], "");
    set_dispatch(&gale.bin, RECOVERS);
    let [asked, gate] = ["asked", "gate"].map(|name| gale.bin.join(name));
    let command = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; echo token",
        asked.display(),
        gate.display()
    );
    gale.app
        .state()
        .secrets
        .set(
            &Scope::Consumer("api".into()),
            &Name::parse("CLAUDE_CODE_OAUTH_TOKEN").unwrap(),
            NewSecret::Command(command),
            Actor::Operator,
        )
        .await
        .unwrap();
    let path = format!("/api/runs/{}/recover", run["id"].as_str().unwrap());
    let runs = gale.app.state().runs.clone();

    let ((status, body), free) = tokio::join!(post(&gale, &path), async {
        for _ in 0..400 {
            if asked.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(asked.exists(), "the Secret Command never ran");
        let free = tokio::time::timeout(Duration::from_secs(5), runs.hold_launches())
            .await
            .is_ok();
        std::fs::write(&gate, "").unwrap();
        free
    });

    assert!(free, "the Secret Command ran under the launch lock");
    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
}

/// A gale where #14 ended failed with an open PR: its Run's recover path.
async fn recoverable() -> (TestGale, String) {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"fix-exhausted","pr_url":"https://github.com/acme/api/pull/3"}'
exit 0
"#,
    );
    issue(&gale, 14, &[DISPATCH], "");
    poll_and_pass(&gale).await;
    let run = until_run(&gale, 14, "failed", |r| r["live"] == false).await;
    issue(&gale, 14, &[FAILED], "");
    set_dispatch(&gale.bin, RECOVERS);
    let path = format!("/api/runs/{}/recover", run["id"].as_str().unwrap());
    (gale, path)
}

async fn set_token(gale: &TestGale, command: &str) {
    gale.app
        .state()
        .secrets
        .set(
            &Scope::Consumer("api".into()),
            &Name::parse("CLAUDE_CODE_OAUTH_TOKEN").unwrap(),
            NewSecret::Command(command.into()),
            Actor::Operator,
        )
        .await
        .unwrap();
}

async fn appears(path: &std::path::Path) {
    for _ in 0..400 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{} never appeared", path.display());
}

#[tokio::test]
async fn recover_resolves_again_a_secret_replaced_while_it_waited_for_the_lock() {
    let (gale, path) = recoverable().await;
    set_dispatch(
        &gale.bin,
        "printf %s \"$CLAUDE_CODE_OAUTH_TOKEN\" > \"$FAKE_BIN/token\"\n",
    );
    let asked = gale.bin.join("asked");
    set_token(
        &gale,
        &format!("touch '{}'; echo old-token", asked.display()),
    )
    .await;
    let runs = gale.app.state().runs.clone();
    let launching = runs.hold_launches().await;

    let ((status, body), ()) = tokio::join!(post(&gale, &path), async {
        appears(&asked).await;
        set_token(&gale, "echo new-token").await;
        drop(launching);
    });

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    until_run(&gale, 14, "the recover ended", |r| {
        r["kind"] == "recover" && r["live"] == false
    })
    .await;
    let given = std::fs::read_to_string(gale.bin.join("token")).unwrap();
    assert_eq!(given, "new-token");
}

#[tokio::test]
async fn recover_launches_a_revision_prepared_while_it_waited_for_the_lock() {
    let (gale, path) = recoverable().await;
    let asked = gale.bin.join("asked");
    set_token(&gale, &format!("touch '{}'; echo token", asked.display())).await;
    let runs = gale.app.state().runs.clone();
    let launching = runs.hold_launches().await;
    let newer = "f".repeat(40);

    let ((status, body), ()) = tokio::join!(post(&gale, &path), async {
        appears(&asked).await;
        let sha = newer.clone();
        gale.app
            .state()
            .store
            .call(move |conn| conn.execute("UPDATE revisions SET sha = ?1", [sha]))
            .await
            .unwrap();
        drop(launching);
    });

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    assert_eq!(body["sha"], newer.as_str(), "{body:#}");
}

#[tokio::test]
async fn recover_gives_up_on_a_secret_that_keeps_changing() {
    let (gale, path) = recoverable().await;
    let asked: Vec<_> = (0..4)
        .map(|n| gale.bin.join(format!("asked-{n}")))
        .collect();
    let command = |n: usize| format!("touch '{}'; echo token", asked[n].display());
    set_token(&gale, &command(0)).await;
    let runs = gale.app.state().runs.clone();
    let mut launching = runs.hold_launches().await;

    let ((status, err), ()) = tokio::join!(
        async {
            tokio::time::timeout(Duration::from_secs(10), post(&gale, &path))
                .await
                .expect("recover never gave up")
        },
        async {
            for (n, resolved) in asked.iter().enumerate().take(3) {
                appears(resolved).await;
                // For recover to finish resolving and queue for the lock.
                tokio::time::sleep(Duration::from_millis(200)).await;
                set_token(&gale, &command(n + 1)).await;
                drop(launching);
                // The lock is fair: recover gets its turn first.
                launching = runs.hold_launches().await;
            }
            drop(launching);
        }
    );

    assert_eq!(status, StatusCode::BAD_GATEWAY, "{err:#}");
    let message = err["error"]["message"].as_str().unwrap();
    assert!(message.contains("kept changing"), "{message}");
}

#[tokio::test]
async fn recover_of_an_issue_with_a_live_run_is_refused_without_resolving_secrets() {
    let (gale, path) = recoverable().await;
    set_dispatch(&gale.bin, "gate end\n");
    let (status, body) = post(&gale, &path).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    let asked = gale.bin.join("asked");
    set_token(&gale, &format!("touch '{}'; echo token", asked.display())).await;

    let (status, err) = post(&gale, &path).await;

    std::fs::write(gale.bin.join("gate-14-end"), "").unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{err:#}");
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("live Run"),
        "{err:#}"
    );
    assert!(!asked.exists(), "the Secret Command ran");
}

#[tokio::test]
async fn recover_is_only_for_a_failed_run_whose_work_survives() {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"fix-exhausted"}'
exit 0
"#,
    );
    issue(&gale, 15, &[DISPATCH], "");
    issue(&gale, 16, &[DISPATCH], "");
    bundle(&gale, 16);
    poll_and_pass(&gale).await;
    let bare = until_run(&gale, 15, "failed", |r| r["live"] == false).await;
    let bundled = until_run(&gale, 16, "failed", |r| r["live"] == false).await;
    assert_eq!(bare["controls"], json!(["retry"]));
    assert_eq!(bundled["controls"], json!(["retry", "recover"]));

    let (status, err) = post(
        &gale,
        &format!("/api/runs/{}/recover", bare["id"].as_str().unwrap()),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "not_recoverable");
}

/// Writes #`n`'s claim lock file, and holds its `flock` when `held`
/// (another process working it) until the returned file is dropped.
fn claim(gale: &TestGale, n: u64, held: bool) -> std::fs::File {
    let path = spindrift_dir(gale).join(format!("logs/issue-{n}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    if held {
        file.lock().unwrap();
    }
    file
}

#[tokio::test]
async fn a_stranded_issue_shows_under_needs_attention_and_touch_gates_an_overlapping_pick() {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    // #20 is in progress with nothing holding its claim, and gale never
    // started it: Stranded.
    let _free = claim(&gale, 20, false);
    issue(&gale, 20, &[IN_PROGRESS], "## Touches\n- src/api/**\n");
    // #21 is in progress and its claim is held: something works it.
    let _held = claim(&gale, 21, true);
    issue(&gale, 21, &[IN_PROGRESS], "## Touches\n- docs/**\n");
    // #22 overlaps #20; #23 overlaps nothing.
    issue(
        &gale,
        22,
        &[DISPATCH],
        "## Touches\n- src/api/handlers.rs\n",
    );
    issue(&gale, 23, &[DISPATCH], "## Touches\n- web/**\n");
    std::fs::write(gale.bin.join("gate-23-end"), "").unwrap();

    poll_and_pass(&gale).await;

    let stranded = row(&gale, 20).await;
    assert_eq!(stranded["status"], "stranded", "{stranded:#}");
    assert_eq!(stranded["touches"], json!(["src/api/**"]));
    assert!(stranded["run"].is_null());
    assert_eq!(row(&gale, 21).await, Value::Null);
    let gated = row(&gale, 22).await;
    assert_eq!(gated["status"], "touch_gated");
    assert_eq!(
        gated["reason"],
        "Touch-gated: touches src/api/handlers.rs overlap #20."
    );
    let live: Vec<u64> = runs(&gale)
        .await
        .iter()
        .map(|r| r["issue"].as_u64().unwrap())
        .collect();
    assert_eq!(live, [23]);
    let page = std::fs::read_to_string("web/queue.js").unwrap();
    assert!(page.contains("stranded: 'attention'"));
}

#[tokio::test]
async fn an_issue_a_live_gale_run_works_is_not_stranded() {
    let gale = ready().await;
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    std::fs::write(gale.bin.join("gate-30-end"), "").unwrap();
    issue(&gale, 30, &[DISPATCH], "");
    poll_and_pass(&gale).await;
    until_run(&gale, 30, "running", |r| r["state"] == "running").await;
    // spindrift claimed it; the fake holds no flock.
    issue(&gale, 30, &[IN_PROGRESS], "");

    poll_and_pass(&gale).await;

    assert_eq!(row(&gale, 30).await["status"], "running");
}

/// A recover that fails again, leaving its PR open.
const RECOVER_FAILS: &str = r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"recover"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"relay-failed: again","pr_url":"https://github.com/acme/api/pull/9"}'
exit 0
"#;

/// Polls, passes and waits for the `nth` Run of #`n` to end; the number of
/// Runs of #`n` after that.
async fn auto_recover_once(gale: &TestGale, n: u64) -> usize {
    poll_and_pass(gale).await;
    until(gale, "/api/runs", "every Run ended", |p| {
        p["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["live"] == false)
    })
    .await;
    runs(gale).await.iter().filter(|r| r["issue"] == n).count()
}

/// A gale whose #`n` failed with relay-failed and got three automatic
/// recovers, each failing again.
async fn capped(n: u64) -> TestGale {
    let gale = ready().await;
    set_dispatch(&gale.bin, RECOVER_FAILS);
    failed_record(&gale, n, "relay-failed", "");
    issue(&gale, n, &[FAILED], "");
    for attempt in 1..=3 {
        assert_eq!(auto_recover_once(&gale, n).await, attempt);
    }
    gale
}

async fn assert_stopped(gale: &TestGale, n: u64) {
    let item = row(gale, n).await;
    assert_eq!(item["status"], "failed", "{item:#}");
    assert_eq!(item["verdict"], "recover_stopped");
    assert!(
        item["reason"]
            .as_str()
            .unwrap()
            .starts_with("Automatic recover stopped after 3 attempts"),
        "{item:#}"
    );
}

#[tokio::test]
async fn automatic_recover_stops_after_three_attempts_even_across_a_restart() {
    let gale = capped(40).await;

    assert_eq!(auto_recover_once(&gale, 40).await, 3, "no fourth attempt");
    assert_stopped(&gale, 40).await;
    assert!(
        runs(&gale)
            .await
            .iter()
            .all(|r| r["kind"] == "recover" && r["actor"] == "gale")
    );

    let gale = gale.restart().await;
    set_dispatch(&gale.bin, RECOVER_FAILS);
    assert_eq!(auto_recover_once(&gale, 40).await, 3);
    assert_stopped(&gale, 40).await;
}

/// The cap counts automatic recovers of an `agent-failed` issue only
/// (R-REC-1): recovers the trigger label asked for are not among them.
#[tokio::test]
async fn trigger_label_recovers_do_not_count_towards_the_cap() {
    let gale = ready().await;
    set_dispatch(&gale.bin, RECOVER_FAILS);
    issue(&gale, 44, &["agent-recover-trigger"], "");
    for attempt in 1..=3 {
        assert_eq!(auto_recover_once(&gale, 44).await, attempt);
    }
    // spindrift takes the trigger label off and fails it unexpectedly.
    failed_record(&gale, 44, "relay-failed", "");
    issue(&gale, 44, &[FAILED], "");

    assert_eq!(
        auto_recover_once(&gale, 44).await,
        4,
        "gale recovers it on its own"
    );
    assert_ne!(row(&gale, 44).await["status"], "failed", "not stopped");
}

#[tokio::test]
async fn the_operators_recover_still_works_after_the_cap_and_resets_it() {
    let gale = capped(41).await;
    poll_and_pass(&gale).await;
    assert_stopped(&gale, 41).await;
    let last = runs(&gale).await[0].clone();
    assert_eq!(last["controls"], json!(["retry", "recover"]));

    let (status, body) = post(
        &gale,
        &format!("/api/runs/{}/recover", last["id"].as_str().unwrap()),
    )
    .await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    assert_eq!(body["actor"], "operator");
    until_run(&gale, 41, "the Operator's recover ended", |r| {
        r["actor"] == "operator" && r["live"] == false
    })
    .await;
    // The count starts again: gale recovers it on its own once more.
    assert_eq!(auto_recover_once(&gale, 41).await, 5);
    assert_eq!(runs(&gale).await[0]["actor"], "gale");
}

#[tokio::test]
async fn retry_resets_the_count() {
    let gale = capped(42).await;
    let last = runs(&gale).await[0]["id"].as_str().unwrap().to_owned();

    let (status, body) = post(&gale, &format!("/api/runs/{last}/retry")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body:#}");
    // spindrift fails it again with an unexpected reason.
    issue(&gale, 42, &[FAILED], "");

    assert_eq!(auto_recover_once(&gale, 42).await, 4);
}

#[tokio::test]
async fn a_settled_dispatch_run_resets_the_count() {
    let gale = capped(43).await;
    // The Operator re-labels it for dispatch by hand; spindrift works it
    // and fails it again.
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"failed","note":"relay-failed: no"}'
exit 0
"#,
    );
    issue(&gale, 43, &[DISPATCH], "");
    assert_eq!(auto_recover_once(&gale, 43).await, 4);
    assert_eq!(runs(&gale).await[0]["kind"], "dispatch");
    set_dispatch(&gale.bin, RECOVER_FAILS);
    issue(&gale, 43, &[FAILED], "");

    assert_eq!(auto_recover_once(&gale, 43).await, 5);
    assert_eq!(runs(&gale).await[0]["kind"], "recover");
}

/// The Notices about #`n`, oldest first: `(level, text)`.
async fn notices_of(gale: &TestGale, n: u64) -> Vec<(String, String)> {
    let all = get(gale, "/api/notices").await;
    let prefix = format!("issue=api/{n}");
    let mut out: Vec<(String, String)> = all["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["subject"].as_str().unwrap().starts_with(&prefix))
        .map(|x| {
            (
                x["level"].as_str().unwrap().to_owned(),
                x["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.reverse();
    out
}

#[tokio::test]
async fn hitting_the_automatic_recover_cap_raises_one_problem_notice() {
    let gale = capped(44).await;
    poll_and_pass(&gale).await;
    assert_stopped(&gale, 44).await;

    let notices = until(&gale, "/api/notices", "the cap's problem", |v| {
        v["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["level"] == "problem")
    })
    .await;
    let mine = notices_of(&gale, 44).await;
    // gale's own recovers failing are news; stopping is the problem.
    let levels: Vec<&str> = mine.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        levels,
        ["ending", "ending", "ending", "problem"],
        "{notices:#}"
    );
    assert!(
        mine[3]
            .1
            .contains("Automatic recover stopped after 3 attempts"),
        "{mine:?}"
    );

    // Still stopped after another poll and a restart: no repeat.
    poll_and_pass(&gale).await;
    let gale = gale.restart().await;
    set_dispatch(&gale.bin, RECOVER_FAILS);
    poll_and_pass(&gale).await;
    assert_stopped(&gale, 44).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(notices_of(&gale, 44).await.len(), 4);
}
