//! Polling GitHub and the Queue (US-5; R-POL-1 to R-POL-5, R-CON-4,
//! R-RUN-1), against a fake GitHub and a fake forge.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use gale::github::{GitHub, Lists, PollTarget, Polled};
use gale::secrets::Secret;
use serde_json::{Value, json};
use support::github::{FakeGitHub, FakeIssue, TOKEN};
use support::{TestGale, body_json, request, request_json};

async fn add(gale: &TestGale, repo: &str) {
    gale.forge.consumer_repo(repo);
    gale.github.repo(repo);
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": repo }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn a_dispatch_issue_off_the_consumers_issue_route_is_not_in_its_queue() {
    let gale = TestGale::start().await;
    let mut doc: Value =
        serde_json::from_str(&support::nix::Spindrift::default().run_input.unwrap()).unwrap();
    doc["settings"]["ISSUE_ROUTE"] = "label=team-b".into();
    let spindrift = support::nix::Spindrift {
        run_input: Some(doc.to_string()),
        ..support::nix::Spindrift::default()
    };
    gale.forge.spindrift_repo("acme/api", &spindrift);
    gale.github.repo("acme/api");
    let res = gale
        .send_authed(request_json(
            "POST",
            "/api/consumers",
            json!({ "repo": "acme/api" }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let c = prepared(&gale, "api").await;
    assert_eq!(c["prepared"]["labels"]["route"], json!(["team-b"]));
    gale.github.issue(
        "acme/api",
        FakeIssue::new(1, "On route")
            .label(DISPATCH)
            .label("team-b"),
    );
    gale.github
        .issue("acme/api", FakeIssue::new(2, "Off route").label(DISPATCH));
    gale.github.issue(
        "acme/api",
        FakeIssue::new(3, "Research ignores the route").label("agent-research"),
    );

    poll(&gale).await;

    // spindrift dispatches an off-route issue under `--yes`, so gale must
    // never pick it.
    assert_eq!(numbers(&queue(&gale, "api").await), vec![1, 3]);
}

/// The dispatch label the fake Consumer flake configures (`LABEL`), read by
/// Prepare: gale never assumes `ready-for-agent` (R-CON-8).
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

async fn prepared(gale: &TestGale, name: &str) -> Value {
    until(
        gale,
        &format!("/api/consumers/{name}"),
        "a Prepared revision",
        |c| !c["prepared"].is_null() && c["prepare"].is_null(),
    )
    .await
}

async fn poll(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
}

async fn queue(gale: &TestGale, name: &str) -> Value {
    get(gale, &format!("/api/consumers/{name}/queue")).await
}

fn item(queue: &Value, number: u64) -> Value {
    queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == number)
        .cloned()
        .unwrap_or_else(|| panic!("no #{number} in {queue:#}"))
}

fn numbers(queue: &Value) -> Vec<u64> {
    let mut n: Vec<u64> = queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["number"].as_u64().unwrap())
        .collect();
    n.sort();
    n
}

#[tokio::test]
async fn a_consumers_dispatch_labelled_issues_appear_as_queued() {
    let gale = TestGale::start().await;
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    let gh = &gale.github;
    gh.issue(
        "acme/api",
        FakeIssue::new(1, "Add a health check").label(DISPATCH),
    );
    gh.issue(
        "acme/api",
        FakeIssue::new(2, "Should we cache?").label("agent-research"),
    );
    gh.issue(
        "acme/api",
        FakeIssue::new(3, "Adopt the PR").label("agent-recover-trigger"),
    );
    gh.issue("acme/api", FakeIssue::new(4, "Not for agents"));
    gh.issue(
        "acme/api",
        FakeIssue::new(5, "Already done").label(DISPATCH).closed(),
    );

    poll(&gale).await;

    let q = queue(&gale, "api").await;
    assert_eq!(q["consumer"], "api");
    assert!(q["polled_at"].is_string(), "{q:#}");
    assert_eq!(numbers(&q), vec![1, 2, 3]);
    let one = item(&q, 1);
    assert_eq!(one["title"], "Add a health check");
    assert_eq!(one["kind"], "dispatch");
    assert_eq!(one["status"], "eligible");
    assert_eq!(one["updated_at"], "2026-12-20T10:00:00Z");
    assert!(one["reason"].as_str().unwrap().len() > 3);
    assert_eq!(item(&q, 2)["kind"], "research");
    assert_eq!(item(&q, 2)["status"], "eligible");
    assert_eq!(item(&q, 3)["kind"], "recover");
    assert_eq!(item(&q, 3)["status"], "recover");

    // The same snapshot is on the state stream, keyed by the Consumer.
    let (backlog, _rx) = gale.app.state().events.subscribe(None);
    let on_stream = backlog
        .iter()
        .filter_map(|i| match i {
            gale::events::Item::Event(e) => Some(e),
            gale::events::Item::Reset => None,
        })
        .find(|e| e.kind.as_str() == "queue" && e.key == "api")
        .expect("a queue snapshot on the stream");
    let streamed: Value = serde_json::from_str(&on_stream.data).unwrap();
    assert_eq!(streamed, q);
    assert_eq!(status_poll(&gale).await["state"], "ok");
}

async fn status_poll(gale: &TestGale) -> Value {
    get(gale, "/api/status").await["poll"].clone()
}

#[tokio::test]
async fn an_issue_with_an_open_native_or_body_blocker_is_blocked_naming_it() {
    let gale = TestGale::start().await;
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    let gh = &gale.github;
    let ready = |n, t| FakeIssue::new(n, t).label(DISPATCH);
    gh.issue("acme/api", FakeIssue::new(10, "Open blocker"));
    gh.issue("acme/api", FakeIssue::new(11, "Closed blocker").closed());
    gh.issue(
        "acme/api",
        ready(1, "Native, open").blocked_by("acme/api", 10),
    );
    gh.issue(
        "acme/api",
        ready(2, "Native, closed").blocked_by("acme/api", 11),
    );
    gh.issue("acme/api", ready(3, "Body, open").body("Depends on #10."));
    gh.issue("acme/api", ready(4, "Body, closed").body("Blocked by #11"));
    gh.repo("acme/web");
    gh.issue("acme/web", FakeIssue::new(7, "Elsewhere"));
    gh.issue(
        "acme/api",
        ready(5, "Body, cross-repo").body("## Blocked by\n- acme/web#7\n"),
    );
    // Native links win: the body is not read when there are any.
    gh.issue(
        "acme/api",
        ready(6, "Native closed, body open")
            .blocked_by("acme/api", 11)
            .body("depends on #10"),
    );

    poll(&gale).await;

    let q = queue(&gale, "api").await;
    for (n, status) in [
        (1, "blocked"),
        (2, "eligible"),
        (3, "blocked"),
        (4, "eligible"),
        (5, "blocked"),
        (6, "eligible"),
    ] {
        assert_eq!(item(&q, n)["status"], status, "#{n}: {q:#}");
    }
    assert_eq!(item(&q, 1)["blockers"], json!(["#10"]));
    assert!(item(&q, 1)["reason"].as_str().unwrap().contains("#10"));
    assert_eq!(item(&q, 3)["blockers"], json!(["#10"]));
    assert!(item(&q, 3)["reason"].as_str().unwrap().contains("#10"));
    assert_eq!(item(&q, 5)["blockers"], json!(["acme/web#7"]));

    // One Poll and one Refs query resolve it all (and one Touches query
    // reads the touch-sets, R-RUN-2).
    let ops: Vec<String> = gh.queries().into_iter().map(|q| q.op).collect();
    assert_eq!(ops, vec!["Poll", "Refs", "Touches"]);

    // Closing the blocker frees its dependents on the next poll.
    gh.issue("acme/api", FakeIssue::new(10, "Open blocker").closed());
    poll(&gale).await;
    let q = queue(&gale, "api").await;
    assert_eq!(item(&q, 1)["status"], "eligible");
    assert_eq!(item(&q, 3)["status"], "eligible");
}

#[tokio::test]
async fn pushing_to_the_default_branch_fetches_and_prepares_the_new_tip() {
    let gale = TestGale::start().await;
    add(&gale, "acme/api").await;
    let first = prepared(&gale, "api").await["prepared"]["sha"]
        .as_str()
        .unwrap()
        .to_owned();
    gale.github.set_oid("acme/api", &first);
    poll(&gale).await;
    assert_eq!(
        get(&gale, "/api/consumers/api").await["clone"]["tip"],
        first
    );

    let next = gale.forge.push("acme/api", "CHANGELOG", "more\n");
    gale.github.set_oid("acme/api", &next);
    poll(&gale).await;

    let c = until(&gale, "/api/consumers/api", "the new tip Prepared", |c| {
        c["prepared"]["sha"] == next.as_str()
    })
    .await;
    assert_eq!(c["clone"]["tip"], next);
    // The Clone's working tree is untouched: gale only ever fetches.
    let clone = gale.app.data_dir().root().join("repos").join("api");
    assert!(!clone.join("CHANGELOG").exists());
}

#[tokio::test]
async fn a_consumer_the_credential_cannot_see_is_unreachable_and_not_polled() {
    let gale = TestGale::start().await;
    add(&gale, "acme/api").await;
    add(&gale, "acme/web").await;
    prepared(&gale, "api").await;
    prepared(&gale, "web").await;
    gale.github
        .issue("acme/api", FakeIssue::new(1, "Ready").label(DISPATCH));
    gale.github.set_hidden("acme/api", true);

    poll(&gale).await;
    let c = get(&gale, "/api/consumers/api").await;
    assert_eq!(c["conditions"][0]["code"], "unreachable", "{c:#}");
    assert_eq!(queue(&gale, "api").await["items"], json!([]));
    assert_eq!(
        get(&gale, "/api/consumers/web").await["conditions"],
        json!([])
    );

    gale.github.clear_queries();
    poll(&gale).await;
    let polled: Vec<String> = gale
        .github
        .queries()
        .iter()
        .filter(|q| q.op == "Poll")
        .flat_map(|q| q.repos())
        .collect();
    assert_eq!(polled, vec!["acme/web"]);

    // It clears on its own once the credential can see it again.
    gale.github.set_hidden("acme/api", false);
    gale.app.state().poller.recheck_unreachable();
    poll(&gale).await;
    poll(&gale).await;
    let c = get(&gale, "/api/consumers/api").await;
    assert_eq!(c["conditions"], json!([]), "{c:#}");
    assert_eq!(numbers(&queue(&gale, "api").await), vec![1]);
}

#[tokio::test]
async fn a_failing_gale_credential_stops_all_polling_and_status_says_why() {
    let gale = TestGale::start().await;
    add(&gale, "acme/api").await;
    prepared(&gale, "api").await;
    gale.github.reject(TOKEN);

    poll(&gale).await;
    let p = status_poll(&gale).await;
    assert_eq!(p["state"], "stopped", "{p:#}");
    assert!(
        p["reason"].as_str().unwrap().contains("credential"),
        "{p:#}"
    );

    gale.github.clear_queries();
    poll(&gale).await;
    assert!(gale.github.queries().is_empty());
}

#[tokio::test]
async fn the_queue_of_an_unknown_consumer_is_not_found() {
    let gale = TestGale::start().await;
    let res = gale
        .send_authed(request("GET", "/api/consumers/nope/queue"))
        .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

fn targets(n: usize) -> Vec<PollTarget> {
    (0..n)
        .map(|i| PollTarget {
            repo: format!("acme/r{i}"),
            lists: Some(Lists {
                dispatch: vec!["ready-for-agent".into()],
                research: vec!["agent-research".into()],
                recover: vec!["agent-recover-trigger".into()],
                failed: vec!["agent-failed".into()],
                in_progress: vec!["agent-in-progress".into()],
            }),
        })
        .collect()
}

#[tokio::test]
async fn one_poll_query_per_fifty_consumers() {
    let gh = FakeGitHub::start().await;
    for i in 0..101 {
        gh.repo(&format!("acme/r{i}"));
    }
    let client = GitHub::new(&gh.url);
    let token = Secret::new(TOKEN);
    for (n, queries) in [(1, 1), (50, 1), (51, 2), (100, 2), (101, 3)] {
        gh.clear_queries();
        let polled = client.poll(&token, &targets(n)).await.unwrap();
        assert_eq!(polled.len(), n);
        assert!(polled.iter().all(|p| matches!(p, Polled::Repo(_))));
        let qs = gh.queries();
        assert_eq!(qs.len(), queries, "{n} Consumers");
        let asked: Vec<String> = qs.iter().flat_map(|q| q.repos()).collect();
        assert_eq!(asked.len(), n);
        assert!(qs.iter().all(|q| q.repos().len() <= 50));
    }
}
