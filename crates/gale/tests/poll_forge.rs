//! The Poller over any Forge (ADR 0015), on the in-memory adapter.

mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use gale::capacity::LocalProbe;
use gale::events::Kind;
use gale::forge::memory::{MemoryForge, SeedIssue};
use gale::forge::{Health, Reach};
use gale::host::local::LocalHost;
use gale::poll::{Item, ItemStatus, PollState, Poller, Queue, QueueKind};
use serde_json::json;
use support::{TestGale, body_json, request, request_json};

/// The dispatch label the fake Consumer flake configures.
const DISPATCH: &str = "agent-ready";

/// gale with a Prepared Consumer `api` of `acme/api`.
async fn gale() -> TestGale {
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
    for _ in 0..400 {
        let res = gale.send_authed(request("GET", "/api/consumers/api")).await;
        let c = body_json(res).await;
        if !c["prepared"].is_null() && c["prepare"].is_null() {
            return gale;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never Prepared");
}

/// A Forge holding `acme/api`, under the id the Consumer is stored with.
fn forge() -> MemoryForge {
    let forge = MemoryForge::new("github");
    forge.add_repo("acme/api");
    forge
}

fn poller(gale: &TestGale, forge: &MemoryForge) -> Poller {
    let data = gale.app.data_dir();
    let host = LocalHost::new(
        data.repos_dir(),
        data.runs_dir(),
        data.askpass_path(),
        std::env::var_os("PATH").unwrap_or_default(),
        Arc::new(LocalProbe::default()),
    )
    .unwrap();
    let state = gale.app.state();
    Poller::new(
        Arc::new(forge.clone()),
        state.consumers.clone(),
        state.events.clone(),
        state.runs.clone(),
        Arc::new(host),
    )
}

fn item(queue: &Queue, number: u64) -> &Item {
    queue
        .items
        .iter()
        .find(|i| i.number == number)
        .unwrap_or_else(|| panic!("no #{number} in {queue:#?}"))
}

fn numbers(queue: &Queue) -> Vec<u64> {
    queue.items.iter().map(|i| i.number).collect()
}

#[tokio::test]
async fn an_issues_labels_say_which_list_it_is_in() {
    let gale = gale().await;
    let forge = forge();
    let issue = |n: u64, label: &str| SeedIssue::new(n, "An issue").label(label);
    forge.put_issue("acme/api", issue(1, DISPATCH));
    forge.put_issue("acme/api", issue(2, "agent-research"));
    forge.put_issue(
        "acme/api",
        issue(3, DISPATCH).label("agent-recover-trigger"),
    );
    forge.put_issue("acme/api", issue(4, "unrelated"));
    forge.put_issue("acme/api", issue(5, DISPATCH).closed());
    // Forges match labels whatever their case.
    forge.put_issue("acme/api", issue(6, DISPATCH).label("Agent-Research"));
    let poller = poller(&gale, &forge);

    poller.poll_now().await;

    let q = poller.queue("api");
    assert_eq!(numbers(&q), [1, 2, 3, 6]);
    assert_eq!(item(&q, 6).kind, QueueKind::Research);
    assert_eq!(item(&q, 1).kind, QueueKind::Dispatch);
    assert_eq!(item(&q, 1).status, ItemStatus::Eligible);
    assert_eq!(item(&q, 2).kind, QueueKind::Research);
    assert_eq!(item(&q, 3).kind, QueueKind::Recover);
    assert_eq!(poller.health().state, PollState::Ok);
}

#[tokio::test]
async fn only_the_consumers_forge_urls_are_body_references() {
    let gale = gale().await;
    let forge = forge();
    forge.put_issue("acme/api", SeedIssue::new(7, "By this Forge's URL"));
    forge.put_issue("acme/api", SeedIssue::new(8, "By GitHub's URL"));
    forge.put_issue("acme/api", SeedIssue::new(9, "By number"));
    forge.put_issue("acme/web", SeedIssue::new(3, "By name"));
    let body = "## Blocked by\n\
                - https://github.invalid/acme/api/issues/7\n\
                - https://github.com/acme/api/issues/8\n\
                - #9\n\
                - acme/web#3\n";
    let issue = SeedIssue::new(1, "Waits").label(DISPATCH).body(body);
    forge.put_issue("acme/api", issue);
    let poller = poller(&gale, &forge);

    poller.poll_now().await;

    let q = poller.queue("api");
    assert_eq!(item(&q, 1).blockers, ["#7", "#9", "acme/web#3"]);
}

#[tokio::test]
async fn a_poller_leaves_another_forges_consumers_alone() {
    let gale = gale().await;
    let forge = MemoryForge::new("other");
    let issue = SeedIssue::new(1, "Not this Forge's").label(DISPATCH);
    forge.put_issue("acme/api", issue);
    let poller = poller(&gale, &forge);
    let (_, mut events) = gale.app.state().events.subscribe(None);

    poller.poll_now().await;
    poller.republish("api").await;

    assert_eq!(poller.health().state, PollState::Idle);
    assert_eq!(poller.queue("api").polled_at, None);
    while let Ok(event) = events.try_recv() {
        assert_ne!(event.kind, Kind::Queue, "{event:?}");
    }
}

#[tokio::test]
async fn health_stays_as_it_was_when_gale_cannot_read_its_own_state() {
    let gale = gale().await;
    let forge = forge();
    let poller = poller(&gale, &forge);
    poller.poll_now().await;
    let before = poller.health();

    forge.set_health(Health::Unknown);
    poller.poll_now().await;

    assert_eq!(poller.health(), before);
}

#[tokio::test]
async fn an_unreachable_consumer_has_an_empty_queue_until_it_is_seen_again() {
    let gale = gale().await;
    let forge = forge();
    let issue = SeedIssue::new(1, "An issue").label(DISPATCH);
    forge.put_issue("acme/api", issue);
    let poller = poller(&gale, &forge);
    let consumers = &gale.app.state().consumers;

    forge.set_reach("acme/api", Some(Reach::Unreachable));
    poller.poll_now().await;
    assert!(consumers.is_unreachable("api"));
    assert!(poller.queue("api").polled_at.is_some());
    assert_eq!(numbers(&poller.queue("api")), [0u64; 0]);

    // Seen by the check, though the read after it got no answer.
    forge.set_reach("acme/api", Some(Reach::Reappeared("no answer".into())));
    poller.recheck_unreachable();
    poller.poll_now().await;
    assert!(!consumers.is_unreachable("api"));

    forge.set_reach("acme/api", None);
    poller.poll_now().await;
    assert_eq!(numbers(&poller.queue("api")), [1]);
}

#[tokio::test]
async fn a_consumer_with_no_installation_gets_an_empty_queue_on_every_poll() {
    let gale = gale().await;
    let forge = forge();
    forge.set_reach("acme/api", Some(Reach::NoInstallation));
    let poller = poller(&gale, &forge);
    poller.poll_now().await;
    // Turning Unreachable relists in the background, which makes the next
    // poll check again.
    for _ in 0..400 {
        if forge.relists() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    poller.poll_now().await;
    let first = poller.queue("api").poll;

    poller.poll_now().await;

    assert!(poller.queue("api").poll > first);
    assert_eq!(forge.relists(), 1);
}

#[tokio::test]
async fn a_consumer_is_fetched_when_the_forges_tip_moves() {
    let gale = gale().await;
    let forge = forge();
    let consumers = &gale.app.state().consumers;
    let tip = gale.git.push("acme/api", "README.md", "more");
    assert_ne!(
        consumers.get("api").await.unwrap().clone.tip,
        Some(tip.clone())
    );
    forge.set_tip("acme/api", &tip);
    let poller = poller(&gale, &forge);

    poller.poll_now().await;

    assert_eq!(consumers.get("api").await.unwrap().clone.tip, Some(tip));
}

#[tokio::test]
async fn the_forges_health_becomes_the_poll_status_in_gales_words() {
    let gale = gale().await;
    let forge = forge();
    let poller = poller(&gale, &forge);
    poller.poll_now().await;
    let ok = poller.health();
    assert_eq!((ok.state, ok.reason), (PollState::Ok, None));

    forge.set_health(Health::Failing("it is down".into()));
    poller.poll_now().await;
    let failing = poller.health();
    assert_eq!(failing.state, PollState::Failing);
    assert_eq!(
        failing.reason.as_deref(),
        Some("The last poll failed: it is down.")
    );
    assert_eq!(failing.polled_at, ok.polled_at);

    forge.set_health(Health::Stopped("rejected (401)".into()));
    poller.poll_now().await;
    let stopped = poller.health();
    assert_eq!(stopped.state, PollState::Stopped);
    assert_eq!(
        stopped.reason.as_deref(),
        Some(
            "Polling stopped for all of gale: the gale credential failed (rejected (401)). \
             Fix it in Settings → Memory."
        )
    );
}
