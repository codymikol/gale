//! A Box image that vanished (R-SUP-5, R-SUP-6, ADR 0004, AC 11): gale
//! Prepares the pinned revision again and relaunches, rather than counting
//! it against the Consumer.
//!
//! The fake `nix`'s `spindrift build` leaves `<bin>/image-<sha>` behind;
//! deleting it stands in for `podman image prune -a`. The texts a Run
//! prints on a miss are spindrift v0.39.1's (`tests/fixtures/spindrift/
//! missing-image-*.stderr`, R-SPN-2), and the bwrap snapshot is where its
//! `IsReady` looks: `<Clone>/.spindrift/nix-var-snapshot/<generation>/db.sqlite`.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::github::FakeIssue;
use support::nix::{Spindrift, log, set_dispatch};
use support::{TestGale, body_json, request, request_json};

/// The bwrap generation of `run-input-bwrap.json`.
const GENERATION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-agent-closure";

async fn launching() -> TestGale {
    let gale = TestGale::start_tuned(|_, options| options.admit = true).await;
    fake_podman(&gale.bin);
    gale
}

/// A `podman` whose `info` fails while `<bin>/podman-down` exists, logging
/// each call to `<bin>/podman.log`.
fn fake_podman(bin: &Path) {
    let script = r#"#!/bin/sh
bin=$(dirname "$0")
printf '%s\n' "$*" >> "$bin/podman.log"
case "$1" in
  info)
    if [ -e "$bin/podman-down" ]; then
      echo "Error: unable to connect to Podman socket: connection refused" >&2
      exit 125
    fi
    echo '{}' ;;
esac
"#;
    let path = bin.join("podman");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/spindrift")
            .join(name),
    )
    .unwrap()
}

/// A Run script that fails as spindrift does when the Box image is gone
/// (`missing` is the fixture holding its stderr), else settles complete.
fn dispatch_needing_image(bin: &Path, missing: &str) {
    let text = fixture(missing);
    std::fs::write(bin.join("missing.stderr"), text).unwrap();
    set_dispatch(
        bin,
        r#"
if [ ! -e "$FAKE_BIN/image-$FAKE_REV" ]; then
  cat "$FAKE_BIN/missing.stderr" >&2
  exit 1
fi
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"r-'$FAKE_ISSUE'"}'
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete","record_id":"r-'$FAKE_ISSUE'"}'
exit 0
"#,
    );
}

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

/// Adds `acme/<name>` as `spindrift` says and waits for its Prepared
/// revision; returns its sha.
async fn ready(gale: &TestGale, name: &str, spindrift: &Spindrift) -> String {
    let repo = format!("acme/{name}");
    gale.forge.spindrift_repo(&repo, spindrift);
    gale.github.repo(&repo);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let c = until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await;
    c["prepared"]["sha"].as_str().unwrap().to_owned()
}

fn eligible(gale: &TestGale, name: &str, label: &str, number: u64) {
    gale.github.issue(
        &format!("acme/{name}"),
        FakeIssue::new(number, &format!("Issue {number}")).label(label),
    );
}

async fn poll(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
}

/// Waits for the Run of `issue` to have ended.
async fn ended(gale: &TestGale, issue: u64) -> Value {
    let page = until(gale, "/api/runs", "an ended Run", |page| {
        page["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == issue && r["live"] == false)
    })
    .await;
    page["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["issue"] == issue)
        .unwrap()
        .clone()
}

async fn run_count(gale: &TestGale) -> usize {
    get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .len()
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

fn image(gale: &TestGale, sha: &str) -> PathBuf {
    gale.bin.join(format!("image-{sha}"))
}

fn clone_dir(gale: &TestGale, name: &str) -> PathBuf {
    gale.app.data_dir().repos_dir().join(name)
}

/// The bwrap run input, with in-Box Nix on or off and the closure paths
/// given.
fn bwrap_input(nix_in_box: bool, closure: &[(&str, String)]) -> String {
    let mut doc: Value = serde_json::from_str(&fixture("run-input-bwrap.json")).unwrap();
    if nix_in_box {
        doc["artifacts"]["NIX_CONFIG_FILE"] =
            json!("/nix/store/ffffffffffffffffffffffffffffffff-nix.conf");
    }
    for (key, path) in closure {
        doc["artifacts"][*key] = json!(path);
    }
    doc.to_string()
}

#[tokio::test]
async fn a_pruned_box_image_is_prepared_again_and_the_run_relaunched() {
    let gale = launching().await;
    let sha = ready(&gale, "api", &Spindrift::default()).await;
    dispatch_needing_image(&gale.bin, "missing-image-oci.stderr");
    // `podman image prune -a`.
    std::fs::remove_file(image(&gale, &sha)).unwrap();
    eligible(&gale, "api", "agent-ready", 12);

    poll(&gale).await;

    let run = ended(&gale, 12).await;
    assert_eq!(run["status"], "complete", "{run:#}");
    assert_eq!(run["exit_code"], 0);
    // One Run, launched twice around a second build of its revision.
    assert_eq!(run_count(&gale).await, 1);
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 2, "{nix}");
    assert_eq!(count(&nix, "launch-env 12 "), 2, "{nix}");
    assert!(
        nix.find(&format!("build-end {sha}")).unwrap() < nix.rfind("launch-env 12 ").unwrap(),
        "{nix}"
    );
    // The runtime was asked first (R-SUP-5).
    let podman = std::fs::read_to_string(gale.bin.join("podman.log")).unwrap();
    assert!(podman.lines().any(|l| l.starts_with("info")), "{podman}");
    // Preparing again is gale's Action.
    let acts = get(&gale, "/api/activity?issue=api/12").await;
    let whats: Vec<&str> = acts["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["what"].as_str().unwrap())
        .collect();
    assert!(whats.contains(&"reprepare"), "{acts:#}");
}

#[tokio::test]
async fn a_second_miss_right_after_preparing_again_is_a_startup_failure() {
    let gale = launching().await;
    let sha = ready(&gale, "api", &Spindrift::default()).await;
    set_dispatch(
        &gale.bin,
        "echo 'image absent; run `spindrift build`' >&2\nexit 1\n",
    );
    eligible(&gale, "api", "agent-ready", 12);

    poll(&gale).await;

    let run = ended(&gale, 12).await;
    assert_eq!(run["state"], "startup_failed", "{run:#}");
    assert_eq!(run["exit_code"], 1);
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("image"), "{reason}");
    assert_eq!(run_count(&gale).await, 1);
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 2, "{nix}");
    assert_eq!(count(&nix, "launch-env 12 "), 2, "{nix}");
}

/// gale remembers that it Prepared a Run's revision again in the Run's
/// row, so a second miss after a gale restart is still a Startup failure
/// and not one more re-Prepare.
#[tokio::test]
async fn a_second_miss_after_a_restart_is_still_a_startup_failure() {
    let gale = launching().await;
    let sha = ready(&gale, "api", &Spindrift::default()).await;
    // The first launch misses at once; the relaunch waits on a gate, then
    // misses again.
    set_dispatch(
        &gale.bin,
        r#"
if [ -e "$FAKE_BIN/relaunched" ]; then gate miss; fi
touch "$FAKE_BIN/relaunched"
echo 'image absent; run `spindrift build`' >&2
exit 1
"#,
    );
    let gate = gale.bin.join("gate-12-miss");
    std::fs::write(&gate, "").unwrap();
    eligible(&gale, "api", "agent-ready", 12);
    poll(&gale).await;
    for _ in 0..400 {
        if count(&log(&gale.bin), "launch-env 12 ") == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(count(&log(&gale.bin), "launch-env 12 "), 2, "relaunched");

    let gale = gale.restart().await;
    std::fs::remove_file(&gate).unwrap();

    let run = ended(&gale, 12).await;
    assert_eq!(run["state"], "startup_failed", "{run:#}");
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 2, "{nix}");
}

#[tokio::test]
async fn a_runtime_that_does_not_answer_is_not_prepared_again() {
    let gale = launching().await;
    let sha = ready(&gale, "api", &Spindrift::default()).await;
    dispatch_needing_image(&gale.bin, "missing-image-oci.stderr");
    std::fs::remove_file(image(&gale, &sha)).unwrap();
    std::fs::write(gale.bin.join("podman-down"), "").unwrap();
    eligible(&gale, "api", "agent-ready", 12);

    poll(&gale).await;

    let run = ended(&gale, 12).await;
    // Not the Consumer's fault, so not a Startup failure (R-SUP-5, R-SEC-3):
    // nothing is labelled, nothing counts towards Unhealthy.
    assert_eq!(run["state"], "declined", "{run:#}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        gale.github.writes().is_empty(),
        "{:?}",
        gale.github.writes()
    );
    let c = get(&gale, "/api/consumers/api").await;
    assert_eq!(c["unhealthy"], false, "{c:#}");
    let counted: i64 = rusqlite::Connection::open(gale.app.data_dir().db_path())
        .unwrap()
        .query_row(
            "SELECT startup_failures FROM consumers WHERE name = 'api'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(counted, 0);
    let reason = run["reason"].as_str().unwrap();
    assert!(reason.contains("podman"), "{reason}");
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 1, "{nix}");
    assert_eq!(count(&nix, "launch-env 12 "), 1, "{nix}");
}

#[tokio::test]
async fn a_failure_that_only_looks_like_a_miss_is_not_prepared_again() {
    // The text, but the report is not empty: spindrift got further. It is
    // an ordinary exit before a Box (a decline, R-RUN-4), not a miss.
    let gale = launching().await;
    let sha = ready(&gale, "api", &Spindrift::default()).await;
    set_dispatch(
        &gale.bin,
        r#"report '{"event":"image_build","phase":"started"}'
echo 'image absent; run `spindrift build`' >&2
exit 1
"#,
    );
    eligible(&gale, "api", "agent-ready", 12);

    poll(&gale).await;

    let run = ended(&gale, 12).await;
    assert_eq!(run["state"], "declined", "{run:#}");
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 1, "{nix}");
}

#[tokio::test]
async fn a_bwrap_launch_finds_its_snapshot_first_and_prepares_again_without_it() {
    let gale = launching().await;
    let spindrift = Spindrift {
        run_input: Some(bwrap_input(true, &[])),
        extra: vec![(".fake/snapshot".into(), GENERATION.into())],
        ..Spindrift::bwrap()
    };
    let sha = ready(&gale, "api", &spindrift).await;
    let snapshot = clone_dir(&gale, "api")
        .join(".spindrift/nix-var-snapshot")
        .join(GENERATION);
    assert!(snapshot.join("db.sqlite").is_file());

    // With the snapshot there, the launch goes ahead.
    eligible(&gale, "api", "ready-for-agent", 12);
    poll(&gale).await;
    assert_eq!(ended(&gale, 12).await["status"], "complete");
    assert_eq!(count(&log(&gale.bin), &format!("build-start {sha}")), 1);

    // Another build reclaimed it: gale Prepares again before launching.
    std::fs::remove_dir_all(&snapshot).unwrap();
    eligible(&gale, "api", "ready-for-agent", 13);
    poll(&gale).await;
    let run = ended(&gale, 13).await;
    assert_eq!(run["status"], "complete", "{run:#}");
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 2, "{nix}");
    assert_eq!(count(&nix, "launch-env 13 "), 1, "{nix}");
    assert!(
        nix.rfind(&format!("build-end {sha}")).unwrap() < nix.find("launch-env 13 ").unwrap(),
        "{nix}"
    );
    assert!(snapshot.join("db.sqlite").is_file());
}

#[tokio::test]
async fn a_bwrap_closure_still_missing_after_preparing_again_is_a_startup_failure() {
    let gale = launching().await;
    let store = tempfile::tempdir().unwrap();
    let closure: Vec<(&str, String)> = [
        "AGENT_FILES",
        "AGENT_ENV",
        "PASSWD_FILE",
        "GROUP_FILE",
        "SYSCALL_FILTER",
    ]
    .into_iter()
    .map(|k| {
        let path = store.path().join(k.to_lowercase());
        std::fs::write(&path, "").unwrap();
        (k, path.display().to_string())
    })
    .collect();
    let spindrift = Spindrift {
        run_input: Some(bwrap_input(false, &closure)),
        ..Spindrift::bwrap()
    };
    let sha = ready(&gale, "api", &spindrift).await;

    eligible(&gale, "api", "ready-for-agent", 12);
    poll(&gale).await;
    assert_eq!(ended(&gale, 12).await["status"], "complete");

    // `nix-collect-garbage` took part of the closure.
    std::fs::remove_file(&closure[1].1).unwrap();
    eligible(&gale, "api", "ready-for-agent", 13);
    poll(&gale).await;
    let run = ended(&gale, 13).await;
    assert_eq!(run["state"], "startup_failed", "{run:#}");
    let nix = log(&gale.bin);
    assert_eq!(count(&nix, &format!("build-start {sha}")), 2, "{nix}");
    assert!(!nix.contains("launch-env 13 "), "never launched: {nix}");
}
