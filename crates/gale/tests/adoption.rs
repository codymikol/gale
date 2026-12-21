//! Surviving restarts (NF-3, R-SUP-4, R-REC-3, ADR 0006): gale adopts the
//! Runs that outlived it, and makes Lost the ones that died while it was
//! away, removing their leftover Box container and leaving labels alone.
//!
//! The Box container name `agent-<first 12 hex of sha256(realpath(cwd))>-issue-<N>`
//! is spindrift's (`v0.36.0`+, `cmd/launcher/internal/dispatch/terminate.go`),
//! not a versioned contract: these tests pin it (R-SPN-2).
#![allow(unsafe_code)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::github::FakeIssue;
use support::nix::{Spindrift, set_dispatch};
use support::{TestGale, body_json, request, request_json};

const DISPATCH: &str = "agent-ready";

async fn launching() -> TestGale {
    TestGale::start_tuned(|_, options| options.admit = true).await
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

async fn ready(gale: &TestGale, name: &str) {
    ready_with(gale, name, &Spindrift::default()).await;
}

async fn ready_with(gale: &TestGale, name: &str, spindrift: &Spindrift) {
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
    until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await;
}

/// Launches `issue` of `acme/api` and waits until its Run is `running`;
/// returns the Run.
async fn running(gale: &TestGale, issue: u64) -> Value {
    gale.github.issue(
        "acme/api",
        FakeIssue::new(issue, &format!("Issue {issue}")).label(DISPATCH),
    );
    gale.app.state().poller.poll_now().await;
    until_run(gale, issue, "running", |r| r["state"] == "running").await
}

async fn until_run(
    gale: &TestGale,
    issue: u64,
    what: &str,
    done: impl Fn(&Value) -> bool,
) -> Value {
    let path = "/api/runs";
    let page = until(gale, path, what, |page| {
        page["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["issue"] == issue && done(r))
    })
    .await;
    page["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["issue"] == issue && done(r))
        .unwrap()
        .clone()
}

fn gate(gale: &TestGale, issue: u64, name: &str) -> PathBuf {
    let path = gale.bin.join(format!("gate-{issue}-{name}"));
    std::fs::write(&path, "").unwrap();
    path
}

/// A fake container CLI that logs `<name> <args>` to `<bin>/containers.log`.
fn fake_container_cli(bin: &Path, name: &str) {
    let path = bin.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> \"$(dirname \"$0\")/containers.log\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn container_log(bin: &Path) -> String {
    std::fs::read_to_string(bin.join("containers.log")).unwrap_or_default()
}

/// spindrift's Box name for issue `n` of a launcher started in `cwd`.
fn box_name(cwd: &Path, n: u64) -> String {
    let real = std::fs::canonicalize(cwd).unwrap();
    let hash = hex::encode(Sha256::digest(real.as_os_str().as_encoded_bytes()));
    format!("agent-{}-issue-{n}", &hash[..12])
}

/// Kills the whole session of the Run in `run_dir` (spindrift, the relay
/// and the wrapper) and waits until spindrift is gone.
fn kill_run(run_dir: &Path) {
    let pid: i32 = std::fs::read_to_string(run_dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: plain syscalls on a pid this test's Run wrote.
    let sid = unsafe { libc::getsid(pid) };
    assert!(sid > 1, "no session for {pid}");
    unsafe { libc::kill(-sid, libc::SIGKILL) };
    for _ in 0..400 {
        if gale::host::local::process_start(pid as u32).is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Run {pid} outlived SIGKILL");
}

/// With gale stopped (data dir `root`), kills Run `id` and checks that
/// nothing notices: a stopped gale leaves its Runs alone.
async fn kill_while_down(root: &Path, id: &str) {
    kill_run(&root.join("runs").join(id));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let db = rusqlite::Connection::open(root.join("gale.db")).unwrap();
    let state: String = db
        .query_row("SELECT state FROM runs WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "running", "a stopped gale still supervised Run {id}");
    let bin = root.parent().unwrap().join("bin");
    assert_eq!(container_log(&bin), "");
}

/// Reports a Box, CI and a settle, each behind a gate.
const STEPS: &str = r#"
gate box
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial","record_id":"rec-1"}'
gate ci
report '{"event":"ci_wait","issue":"'$FAKE_ISSUE'","pr_url":"https://github.com/acme/api/pull/40"}'
gate settle
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete","record_id":"rec-1","pr_url":"https://github.com/acme/api/pull/40"}'
exit 0
"#;

#[tokio::test]
async fn a_run_outlives_a_restart_and_its_status_resumes_without_gaps_or_duplicates() {
    let gale = launching().await;
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, STEPS);
    let ci = gate(&gale, 9, "ci");
    let settle = gate(&gale, 9, "settle");
    let run = running(&gale, 9).await;
    let id = run["id"].as_str().unwrap().to_owned();

    // CI starts while gale is down: the report gains a line nobody reads.
    let gale = gale
        .restart_after(async |_| {
            std::fs::remove_file(&ci).unwrap();
        })
        .await;
    let gating = until_run(&gale, 9, "gating", |r| r["state"] == "gating").await;
    assert_eq!(gating["id"], id.as_str());
    assert_eq!(gating["pr_url"], "https://github.com/acme/api/pull/40");
    // The Box record is not read again: a re-read would make it running.
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let r = get(&gale, &format!("/api/runs/{id}")).await;
        assert_eq!(r["state"], "gating", "{r:#}");
    }

    // Once more, with the settle arriving after the next start.
    let gale = gale.restart().await;
    until_run(&gale, 9, "gating again", |r| r["state"] == "gating").await;
    std::fs::remove_file(&settle).unwrap();
    let done = until_run(&gale, 9, "settled", |r| r["live"] == false).await;
    assert_eq!(done["id"], id.as_str());
    assert_eq!(done["state"], "settled", "{done:#}");
    assert_eq!(done["outcome"], "complete");
    assert_eq!(done["exit_code"], 0);
    let all = get(&gale, "/api/runs").await;
    assert_eq!(all["runs"].as_array().unwrap().len(), 1, "{all:#}");
}

#[tokio::test]
async fn a_run_killed_while_gale_is_down_is_lost_with_its_box_removed_and_labels_untouched() {
    let gale = launching().await;
    fake_container_cli(&gale.bin, "podman");
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, STEPS);
    gate(&gale, 12, "ci");
    let run = running(&gale, 12).await;
    let id = run["id"].as_str().unwrap().to_owned();
    let clone = gale.app.data_dir().repos_dir().join("api");

    let gale = gale
        .restart_after(async |root| kill_while_down(root, &id).await)
        .await;
    gale.github.clear_queries();

    let lost = until_run(&gale, 12, "lost", |r| r["live"] == false).await;
    assert_eq!(lost["id"], id.as_str());
    assert_eq!(lost["state"], "lost", "{lost:#}");
    assert!(lost["exit_code"].is_null());
    let expected = format!("podman rm -f {}\n", box_name(&clone, 12));
    for _ in 0..200 {
        if !container_log(&gale.bin).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(container_log(&gale.bin), expected);
    // gale wrote nothing to GitHub: only reads were sent.
    for q in gale.github.queries() {
        assert!(
            ["Poll", "Reach", "Refs"].contains(&q.op.as_str()),
            "gale sent {}",
            q.op
        );
    }
}

#[tokio::test]
async fn a_lost_run_on_docker_has_its_box_removed_with_docker() {
    let gale = launching().await;
    fake_container_cli(&gale.bin, "docker");
    fake_container_cli(&gale.bin, "podman");
    let docker = Spindrift {
        run_input: Some(
            Spindrift::default()
                .run_input
                .unwrap()
                .replace("\"podman\"", "\"docker\""),
        ),
        ..Spindrift::default()
    };
    ready_with(&gale, "api", &docker).await;
    set_dispatch(&gale.bin, STEPS);
    gate(&gale, 13, "ci");
    let run = running(&gale, 13).await;
    let id = run["id"].as_str().unwrap().to_owned();
    let clone = gale.app.data_dir().repos_dir().join("api");

    let gale = gale
        .restart_after(async |root| kill_while_down(root, &id).await)
        .await;

    until_run(&gale, 13, "lost", |r| r["state"] == "lost").await;
    for _ in 0..200 {
        if !container_log(&gale.bin).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        container_log(&gale.bin),
        format!("docker rm -f {}\n", box_name(&clone, 13))
    );
}

#[tokio::test]
async fn a_run_whose_pid_was_reused_is_lost_and_the_new_process_is_never_signalled() {
    let gale = launching().await;
    fake_container_cli(&gale.bin, "podman");
    ready(&gale, "api").await;
    set_dispatch(&gale.bin, STEPS);
    gate(&gale, 14, "ci");
    let run = running(&gale, 14).await;
    let id = run["id"].as_str().unwrap().to_owned();

    // While gale is down the Run dies and its pids go to another process.
    let mut stranger = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = stranger.id();
    let gale = gale
        .restart_after(async |root| {
            kill_while_down(root, &id).await;
            let db = rusqlite::Connection::open(root.join("gale.db")).unwrap();
            db.execute(
                "UPDATE runs SET pid = ?1, wrapper_pid = ?1 WHERE id = ?2",
                rusqlite::params![pid, id],
            )
            .unwrap();
        })
        .await;

    let lost = until_run(&gale, 14, "lost", |r| r["live"] == false).await;
    assert_eq!(lost["state"], "lost", "{lost:#}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        stranger.try_wait().unwrap().is_none(),
        "gale signalled a process that is not its Run"
    );
    stranger.kill().unwrap();
    let _ = stranger.wait();
}

#[test]
fn the_box_name_is_spindrifts() {
    // printf %s /home/u/repo | sha256sum
    assert_eq!(
        gale::spindrift::box_name(Path::new("/home/u/repo"), 7),
        "agent-955a1c43bce1-issue-7"
    );
}
