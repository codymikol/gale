//! The No Linux builder Host precondition (R-PRE-7, ADR 0004, R-WEB-9),
//! against a fake `nix` whose builder check fails while
//! `<bin>/no-linux-builder` exists.

mod support;

use std::path::Path;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::nix::{Spindrift, log};
use support::{TestGale, body_json, request, request_json};

const MISSING: &str = "no-linux-builder";

async fn status(gale: &TestGale) -> Value {
    body_json(gale.send_authed(request("GET", "/api/status")).await).await
}

fn no_linux_builder(status: &Value) -> Option<Value> {
    status["hosts"][0]["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "no_linux_builder")
        .cloned()
}

/// Polls `status` until `done` holds.
async fn until_status(gale: &TestGale, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..400 {
        last = status(gale).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("status never got {what}: {last:#}");
}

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
    body_json(
        gale.send_authed(request("GET", &format!("/api/consumers/{name}")))
            .await,
    )
    .await
}

async fn until(gale: &TestGale, name: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..400 {
        last = get(gale, name).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{name} never got {what}: {last:#}");
}

fn builder_missing(bin: &Path) {
    std::fs::write(bin.join(MISSING), "").unwrap();
}

fn builder_back(bin: &Path) {
    std::fs::remove_file(bin.join(MISSING)).unwrap();
}

/// How many Linux builder checks the fake `nix` has seen.
fn checks(bin: &Path) -> usize {
    log(bin)
        .lines()
        .filter(|l| l.starts_with("builder "))
        .count()
}

#[tokio::test]
async fn a_host_without_a_linux_builder_shows_the_condition_from_startup() {
    let gale = TestGale::start_tuned(|bin, _| builder_missing(bin)).await;
    let s = until_status(&gale, "No Linux builder", |s| no_linux_builder(s).is_some()).await;
    let cond = no_linux_builder(&s).unwrap();
    let sentence = cond["sentence"].as_str().unwrap();
    assert!(sentence.contains("Linux"), "{sentence}");
    assert!(checks(&gale.bin) > 0, "{}", log(&gale.bin));
}

#[tokio::test]
async fn a_host_with_a_linux_builder_has_no_such_condition() {
    let gale = TestGale::start().await;
    for _ in 0..40 {
        if checks(&gale.bin) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(checks(&gale.bin) > 0, "never checked");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(no_linux_builder(&status(&gale).await).is_none());
}

#[tokio::test]
async fn without_a_linux_builder_nothing_prepares_and_restoring_it_resumes() {
    let gale = TestGale::start_tuned(|bin, o| {
        builder_missing(bin);
        o.builder_recheck = Duration::from_millis(100);
    })
    .await;
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    let c = until(&gale, "api", "a queued Prepare", |c| {
        c["prepare"]["state"] == "queued"
    })
    .await;
    assert!(no_linux_builder(&status(&gale).await).is_some());
    tokio::time::sleep(Duration::from_millis(400)).await;
    let c2 = get(&gale, "api").await;
    assert_eq!(c2["prepare"]["state"], "queued", "{c2:#}");
    assert_eq!(c2["prepare"]["attempts"], 0, "{c2:#}");
    assert_eq!(c2["prepare"]["sha"], c["prepare"]["sha"]);
    assert!(
        !log(&gale.bin).contains("release-start"),
        "{}",
        log(&gale.bin)
    );

    builder_back(&gale.bin);
    until_status(&gale, "the condition cleared", |s| {
        no_linux_builder(s).is_none()
    })
    .await;
    until(&gale, "api", "a Prepared revision", |c| {
        !c["prepared"].is_null() && c["prepare"].is_null()
    })
    .await;
}

#[tokio::test]
async fn gale_checks_before_each_prepare() {
    // The periodic check would not come round again during this test.
    let gale = TestGale::start().await;
    until_status(&gale, "a first check", |_| checks(&gale.bin) > 0).await;
    builder_missing(&gale.bin);
    gale.forge.consumer_repo("acme/api");
    add(&gale, "acme/api").await;
    until_status(&gale, "No Linux builder", |s| no_linux_builder(s).is_some()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let c = get(&gale, "api").await;
    assert_eq!(c["prepare"]["state"], "queued", "{c:#}");
    assert!(!log(&gale.bin).contains("release-start"));
}

#[tokio::test]
async fn a_failed_attempt_waiting_to_retry_keeps_its_count_while_the_builder_is_missing() {
    let gale = TestGale::start().await;
    let failing = Spindrift {
        build_exit: 1,
        hold_build: Some("build-gate".into()),
        ..Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &failing);
    let gate = gale.bin.join("build-gate");
    std::fs::write(&gate, "").unwrap();
    add(&gale, "acme/api").await;
    until(&gale, "api", "a building Prepare", |c| {
        c["prepare"]["state"] == "building"
    })
    .await;
    // The builder goes away mid-build: the build is left to finish.
    builder_missing(&gale.bin);
    std::fs::remove_file(&gate).unwrap();
    until(&gale, "api", "one failed attempt", |c| {
        c["prepare"]["attempts"] == 1
    })
    .await;
    until_status(&gale, "No Linux builder", |s| no_linux_builder(s).is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let c = get(&gale, "api").await;
    assert_eq!(c["prepare"]["attempts"], 1, "{c:#}");
    assert_eq!(c["prepare"]["state"], "queued", "{c:#}");
    assert_eq!(log(&gale.bin).matches("build-start").count(), 1);
}

#[tokio::test]
async fn the_check_builds_a_new_trivial_derivation_for_the_hosts_linux_system() {
    let gale = TestGale::start_tuned(|_, o| o.builder_recheck = Duration::from_millis(50)).await;
    until_status(&gale, "two checks", |_| checks(&gale.bin) >= 2).await;
    let log = log(&gale.bin);
    let checks: Vec<&str> = log.lines().filter(|l| l.starts_with("builder ")).collect();
    let system = format!("system = \"{}-linux\"", std::env::consts::ARCH);
    for line in &checks[..2] {
        assert!(
            line.contains(" build --no-link --expr derivation "),
            "{line}"
        );
        assert!(line.contains(&system), "{line}");
    }
    assert_ne!(checks[0], checks[1], "the second check must not be cached");
}

#[test]
fn gale_checks_again_every_five_minutes() {
    assert_eq!(gale::linux_builder::RECHECK_EVERY, Duration::from_secs(300));
}
