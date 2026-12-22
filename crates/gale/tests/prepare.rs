//! Preparing a Consumer revision (US-4; R-PRE-1 to R-PRE-6, R-CON-2,
//! R-CON-3, R-CON-8, R-WEB-4; ADR 0004, ADR 0011), against a fake `nix`.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::nix::{Spindrift, log, push_to_clone, push_to_clone_removing};
use support::{TestGale, body_json, request, request_json};

async fn add(gale: &TestGale, repo: &str) {
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
}

async fn get(gale: &TestGale, name: &str) -> Value {
    let res = gale
        .send_authed(request("GET", &format!("/api/consumers/{name}")))
        .await;
    body_json(res).await
}

async fn status(gale: &TestGale) -> Value {
    body_json(gale.send_authed(request("GET", "/api/status")).await).await
}

/// Polls the Consumer until `done` holds.
async fn until(gale: &TestGale, name: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..1200 {
        last = get(gale, name).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{name} never got {what}: {last:#}");
}

async fn prepared(gale: &TestGale, name: &str) -> Value {
    until(gale, name, "a Prepared revision", |c| {
        !c["prepared"].is_null() && c["prepare"].is_null()
    })
    .await
}

/// Waits until the fake `nix` log has `line`.
async fn logged(gale: &TestGale, line: &str) {
    for _ in 0..1200 {
        if log(&gale.bin).contains(line) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nix never logged {line:?}:\n{}", log(&gale.bin));
}

fn clone_dir(gale: &TestGale, name: &str) -> std::path::PathBuf {
    gale.app.data_dir().root().join("repos").join(name)
}

fn gate(gale: &TestGale, name: &str) -> std::path::PathBuf {
    let path = gale.bin.join(name);
    std::fs::write(&path, "").unwrap();
    path
}

#[tokio::test]
async fn adding_a_valid_consumer_goes_preparing_then_prepared_with_its_spindrift_release() {
    let gale = TestGale::start().await;
    let held = Spindrift {
        hold_build: Some("build-gate".into()),
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &held);
    let gate = gate(&gale, "build-gate");
    add(&gale, "acme/api").await;

    let building = until(&gale, "api", "a building Prepare", |c| {
        c["prepare"]["state"] == "building"
    })
    .await;
    assert_eq!(
        building["conditions"][0]["code"], "preparing",
        "{building:#}"
    );
    assert!(
        building["conditions"][0]["sentence"]
            .as_str()
            .unwrap()
            .starts_with("Waiting for its first Prepared revision: gale is Preparing"),
        "{building:#}"
    );
    std::fs::remove_file(gate).unwrap();

    let c = prepared(&gale, "api").await;
    let tip = c["clone"]["tip"].as_str().unwrap();
    let p = &c["prepared"];
    assert_eq!(p["sha"], tip);
    assert_eq!(p["release"], "v0.39.1");
    assert_eq!(p["untested"], false);
    assert_eq!(
        p["spindrift_rev"],
        "99acc6e390204b10a25f1dc84399e9b47623bced"
    );
    assert_eq!(p["memory_limit_bytes"], 6u64 << 30);
    assert_eq!(p["memory_limit_assumed"], false);
    assert_eq!(
        p["footprint_bytes"],
        7u64 << 30,
        "6g plus the 1 GiB overhead"
    );
    assert_eq!(p["driver"], "claude");
    assert_eq!(p["runtime"], "podman");
    assert_eq!(p["image_tag"], "spindrift:7l049c94qn1nnl8zkd9bgwi1w11dm4dd");
    assert_eq!(p["labels"]["dispatch"], "agent-ready");
    assert_eq!(p["labels"]["verdicts"][0]["label"], "research-go");
    assert_eq!(c["conditions"], json!([]), "a ready Consumer");
}

#[tokio::test]
async fn every_child_runs_from_the_clone_root_on_the_pinned_flakeref_and_eval_comes_first() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let c = prepared(&gale, "api").await;
    let tip = c["clone"]["tip"].as_str().unwrap();
    let clone = std::fs::canonicalize(clone_dir(&gale, "api")).unwrap();
    let flakeref = format!("git+file://{}?rev={tip}&allRefs=1", clone.display());

    let log = log(&gale.bin);
    let steps: Vec<&str> = log.lines().filter(|l| l.contains("-start ")).collect();
    assert_eq!(
        steps,
        [
            format!("release-start {tip} {}", clone.display()),
            format!("input-start {tip} {}", clone.display()),
            format!("build-start {tip} {}", clone.display()),
        ],
        "{log}"
    );
    let args: Vec<&str> = log.lines().filter(|l| l.starts_with("args ")).collect();
    assert_eq!(args.len(), 3, "{log}");
    for line in &args {
        assert!(line.contains(&flakeref), "{line}");
    }
    assert!(
        args[2].ends_with(&format!("run {flakeref}# -- build")),
        "{}",
        args[2]
    );
}

#[tokio::test]
async fn a_repo_locking_spindrift_below_the_floor_fails_prepare_and_the_add_with_that_reason() {
    let gale = TestGale::start().await;
    gale.forge
        .spindrift_repo("acme/api", &Spindrift::release("0.38.2"));
    add(&gale, "acme/api").await;

    let c = until(&gale, "api", "a failed Prepare", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    assert!(c["prepared"].is_null());
    assert_eq!(c["conditions"][0]["code"], "add_failed", "{c:#}");
    let sentence = c["conditions"][0]["sentence"].as_str().unwrap();
    assert!(
        sentence.contains("spindrift v0.38.2 is older than the minimum v0.39.1"),
        "{sentence}"
    );
    let log = log(&gale.bin);
    assert_eq!(
        log.matches("release-start").count(),
        1,
        "a revision's own content is not retried: {log}"
    );
    assert!(!log.contains("input-start"), "{log}");
    assert!(!log.contains("build-start"), "{log}");
}

#[tokio::test]
async fn a_run_input_gale_cannot_read_fails_prepare_with_why_after_retries() {
    let gale = TestGale::start().await;
    let unwritten = format!(
        "exec launcher --input {}/store/{}-launcher-run-input.json",
        gale.bin.display(),
        "0".repeat(32)
    );
    let wrapper = |script: &str| Spindrift {
        extra: vec![(".fake/wrapper".into(), script.into())],
        ..Spindrift::default()
    };
    let document = |run_input: Option<&str>| Spindrift {
        run_input: run_input.map(str::to_owned),
        ..Spindrift::default()
    };
    for (name, spindrift, why) in [
        (
            "build-fails",
            document(None),
            "error: attribute 'spindrift' missing",
        ),
        (
            "no-input",
            wrapper("exec launcher"),
            "the spindrift wrapper names no run input document.",
        ),
        (
            "no-wrapper",
            wrapper(""),
            "could not read the spindrift wrapper: ",
        ),
        (
            "no-document",
            wrapper(&unwritten),
            "could not read the run input document: ",
        ),
        (
            "not-json",
            document(Some("not json")),
            "the run input document is not JSON: ",
        ),
    ] {
        let repo = format!("acme/{name}");
        gale.forge.spindrift_repo(&repo, &spindrift);
        add(&gale, &repo).await;
        let c = until(&gale, name, "a failed Prepare", |c| {
            c["prepare"]["state"] == "failed"
        })
        .await;
        let reason = c["prepare"]["reason"].as_str().unwrap();
        assert!(
            reason.contains(&format!("Evaluating the Consumer flake failed: {why}")),
            "{name}: {reason}"
        );
        assert_eq!(c["prepare"]["attempts"], 4, "{name}: {c:#}");
    }
}

#[tokio::test]
async fn a_run_input_without_settings_fails_prepare_without_retries() {
    let gale = TestGale::start().await;
    let spindrift = Spindrift {
        run_input: Some("{}".into()),
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &spindrift);
    add(&gale, "acme/api").await;

    let c = until(&gale, "api", "a failed Prepare", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    let reason = c["prepare"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("Its run input document has no settings."),
        "{reason}"
    );
    assert_eq!(c["prepare"]["attempts"], 1, "{c:#}");
}

#[tokio::test]
async fn a_release_newer_than_tested_prepares_without_a_warning() {
    let gale = TestGale::start().await;
    gale.forge
        .spindrift_repo("acme/api", &Spindrift::release("0.41.0"));
    add(&gale, "acme/api").await;
    let c = prepared(&gale, "api").await;
    assert_eq!(c["prepared"]["release"], "v0.41.0");
    assert_eq!(c["prepared"]["untested"], true);
    assert_eq!(c["conditions"], json!([]), "{c:#}");
}

#[tokio::test]
async fn a_harness_env_at_the_clone_root_fails_prepare() {
    let gale = TestGale::start().await;
    let s = Spindrift {
        extra: vec![("harness.claude.env".into(), "X=1\n".into())],
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &s);
    add(&gale, "acme/api").await;
    let c = until(&gale, "api", "a failed Prepare", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    assert!(
        c["prepare"]["reason"]
            .as_str()
            .unwrap()
            .contains("harness.claude.env"),
        "{c:#}"
    );
}

#[tokio::test]
async fn a_tip_without_a_root_flake_fails_prepare() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;

    let mut files = Spindrift::default().files();
    files.retain(|(p, _)| p != "flake.nix");
    let sha = push_to_clone_removing(&clone_dir(&gale, "api"), &files, &["flake.nix"]);
    gale.app
        .state()
        .consumers
        .tip_moved("api", &sha)
        .await
        .unwrap();
    let c = until(&gale, "api", "a failed tip", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    assert!(
        c["prepare"]["reason"]
            .as_str()
            .unwrap()
            .contains("has no flake.nix at its root"),
        "{c:#}"
    );
}

#[tokio::test]
async fn a_tip_that_fails_prepare_keeps_the_previous_revision_and_offers_retry_prepare() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let first = prepared(&gale, "api").await["prepared"]["sha"]
        .as_str()
        .unwrap()
        .to_owned();

    // Nothing to retry yet.
    let res = gale
        .send_authed(request("POST", "/api/consumers/api/retry-prepare"))
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(res).await["error"]["code"], "not_failed");

    let broken = Spindrift {
        build_out: "error: builder for '/nix/store/x-agent-image.drv' failed\n".into(),
        build_exit: 1,
        ..Spindrift::default()
    };
    let tip = push_to_clone(&clone_dir(&gale, "api"), &broken.files());
    gale.app
        .state()
        .consumers
        .tip_moved("api", &tip)
        .await
        .unwrap();

    let c = until(&gale, "api", "a failed tip", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    assert_eq!(
        c["prepared"]["sha"], first,
        "Runs keep the previous revision"
    );
    assert_eq!(c["prepare"]["sha"], tip);
    assert_eq!(c["prepare"]["attempts"], 4, "the first and 3 retries");
    assert_eq!(c["conditions"][0]["code"], "tip_failed", "{c:#}");
    let sentence = c["conditions"][0]["sentence"].as_str().unwrap();
    assert!(sentence.contains("builder for"), "{sentence}");
    assert!(sentence.contains(&first[..12]), "{sentence}");
    assert_eq!(
        log(&gale.bin)
            .matches(&format!("build-start {tip}"))
            .count(),
        4
    );

    let res = gale
        .send_authed(request("POST", "/api/consumers/api/retry-prepare"))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let retried = body_json(res).await;
    assert_ne!(retried["prepare"]["state"], "failed", "{retried:#}");
    let actions = body_json(
        gale.send_authed(request("GET", "/api/activity?consumer=api"))
            .await,
    )
    .await;
    assert_eq!(actions["actions"][0]["what"], "retry_prepare");
    assert_eq!(actions["actions"][0]["actor"], "operator");
    until(&gale, "api", "the retry to fail again", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    assert_eq!(
        log(&gale.bin)
            .matches(&format!("build-start {tip}"))
            .count(),
        8
    );
}

#[tokio::test]
async fn only_one_prepare_runs_per_host_and_it_holds_the_reservation() {
    let gale = TestGale::start().await;
    let held = Spindrift {
        hold_build: Some("api-gate".into()),
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &held);
    gale.forge.consumer_repo("acme/web");
    let gate = gate(&gale, "api-gate");
    add(&gale, "acme/api").await;
    until(&gale, "api", "a building Prepare", |c| {
        c["prepare"]["state"] == "building"
    })
    .await;
    add(&gale, "acme/web").await;
    let web = until(&gale, "web", "a queued Prepare", |c| {
        c["prepare"]["state"] == "queued"
    })
    .await;
    let tip = web["clone"]["tip"].as_str().unwrap().to_owned();

    let s = status(&gale).await;
    let local = &s["hosts"][0];
    assert_eq!(local["prepare"]["consumer"], "api", "{s:#}");
    assert_eq!(local["prepare"]["reservation_bytes"], 2u64 << 30);
    assert_eq!(local["used_bytes"], 2u64 << 30);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!log(&gale.bin).contains(&format!("release-start {tip}")));

    std::fs::remove_file(gate).unwrap();
    prepared(&gale, "api").await;
    prepared(&gale, "web").await;
    let log = log(&gale.bin);
    let api_end = log.find("build-end").unwrap();
    let web_start = log.find(&format!("release-start {tip}")).unwrap();
    assert!(api_end < web_start, "{log}");
    let s = status(&gale).await;
    assert!(s["hosts"][0]["prepare"].is_null(), "{s:#}");
    assert_eq!(s["hosts"][0]["used_bytes"], 0);
}

#[tokio::test]
async fn a_newer_tip_replaces_an_evaluating_prepare() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    let clone = clone_dir(&gale, "api");

    let gate = gate(&gale, "eval-gate");
    let slow = Spindrift {
        hold_input: Some("eval-gate".into()),
        ..Spindrift::default()
    };
    let old = push_to_clone(&clone, &slow.files());
    gale.app
        .state()
        .consumers
        .tip_moved("api", &old)
        .await
        .unwrap();
    logged(&gale, &format!("input-start {old}")).await;

    let new = push_to_clone(&clone, &Spindrift::default().files());
    gale.app
        .state()
        .consumers
        .tip_moved("api", &new)
        .await
        .unwrap();
    let c = prepared(&gale, "api").await;
    assert_eq!(c["prepared"]["sha"], new);
    let log = log(&gale.bin);
    assert!(!log.contains(&format!("input-end {old}")), "killed: {log}");
    assert!(!log.contains(&format!("build-start {old}")), "{log}");
    drop(gate);
}

#[tokio::test]
async fn a_started_build_is_never_cancelled_and_the_newer_tip_waits_behind_it() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    let clone = clone_dir(&gale, "api");

    let gate = gate(&gale, "build-gate");
    let slow = Spindrift {
        hold_build: Some("build-gate".into()),
        ..Spindrift::default()
    };
    let old = push_to_clone(&clone, &slow.files());
    gale.app
        .state()
        .consumers
        .tip_moved("api", &old)
        .await
        .unwrap();
    logged(&gale, &format!("build-start {old}")).await;

    let new = push_to_clone(&clone, &Spindrift::default().files());
    let c = gale
        .app
        .state()
        .consumers
        .tip_moved("api", &new)
        .await
        .unwrap();
    assert_eq!(c.prepare.unwrap().sha, new);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!log(&gale.bin).contains(&format!("release-start {new}")));

    std::fs::remove_file(gate).unwrap();
    let c = until(&gale, "api", "the new tip Prepared", |c| {
        c["prepared"]["sha"] == new.as_str()
    })
    .await;
    assert!(c["prepare"].is_null());
    let log = log(&gale.bin);
    assert!(log.contains(&format!("build-end {old}")), "{log}");
}

#[tokio::test]
async fn a_container_build_fallback_is_killed_and_fails_prepare() {
    let gale = TestGale::start().await;
    let s = Spindrift {
        build_out: std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/spindrift/build-oci-container-fallback.txt"),
        )
        .unwrap(),
        hang: true,
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &s);
    add(&gale, "acme/api").await;
    let c = until(&gale, "api", "a failed Prepare", |c| {
        c["prepare"]["state"] == "failed"
    })
    .await;
    let reason = c["prepare"]["reason"].as_str().unwrap();
    assert!(reason.contains("inside a container"), "{reason}");
    assert!(
        !log(&gale.bin).contains("build-end"),
        "the build was killed"
    );
}

#[tokio::test]
async fn a_bwrap_revision_records_its_generation_and_closure_paths() {
    let gale = TestGale::start().await;
    gale.forge.spindrift_repo("acme/api", &Spindrift::bwrap());
    add(&gale, "acme/api").await;
    let c = prepared(&gale, "api").await;
    let p = &c["prepared"];
    assert_eq!(p["runtime"], "bwrap");
    assert_eq!(
        p["generation"],
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-agent-closure"
    );
    assert!(p["image_tag"].is_null());
    assert_eq!(p["memory_limit_assumed"], true);
    assert_eq!(p["memory_limit_bytes"], 5u64 << 30);
    assert_eq!(p["footprint_bytes"], 6u64 << 30);

    let rev = gale
        .app
        .state()
        .prepares
        .prepared("api")
        .await
        .unwrap()
        .unwrap();
    assert!(!rev.nix_in_box);
    assert_eq!(rev.closure_paths.len(), 5);
    assert_eq!(rev.labels.verdicts.len(), 3);
}

#[tokio::test]
async fn removing_a_consumer_forgets_its_revisions() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    let res = gale
        .send_authed(request("DELETE", "/api/consumers/api"))
        .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(
        gale.app
            .state()
            .prepares
            .prepared("api")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_restart_keeps_the_prepared_revision_and_prepares_nothing_again() {
    let gale = TestGale::start().await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let before = prepared(&gale, "api").await;
    let gale = gale.restart().await;
    let after = get(&gale, "api").await;
    assert_eq!(after["prepared"], before["prepared"]);
    assert!(after["prepare"].is_null());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log(&gale.bin).matches("build-start").count(), 1);
}
