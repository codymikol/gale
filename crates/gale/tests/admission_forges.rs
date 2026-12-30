//! One Poller and one admission pass per stored Forge (R-FRG-3, R-FRG-4),
//! on the in-memory adapter.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use gale::actor::Actor;
use gale::app::Options;
use gale::capacity::GIB;
use gale::forge::memory::{MemoryForge, Relabel, SeedIssue};
use gale::forge::{Health, RunCredential};
use gale::secrets::{Name, NewSecret, Scope, Secret};
use serde_json::{Value, json};
use support::nix::{Spindrift, set_dispatch};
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

async fn add(gale: &TestGale, name: &str) {
    let repo = format!("acme/{name}");
    gale.git.spindrift_repo(&repo, &Spindrift::default());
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

/// The in-memory Forge `id`, holding `acme/<consumer>`.
fn forge(id: &str, consumer: &str) -> MemoryForge {
    let forge = MemoryForge::new(id);
    forge.add_repo(&format!("acme/{consumer}"));
    forge
}

fn issue(forge: &MemoryForge, consumer: &str, number: u64) {
    let issue = SeedIssue::new(number, &format!("Issue {number}")).label(DISPATCH);
    forge.put_issue(&format!("acme/{consumer}"), issue);
}

/// Stores the Forge `id` and moves `consumer` onto it. Takes effect at the
/// next boot.
async fn store_forge(gale: &TestGale, id: &str, consumer: &str) {
    let (id, consumer) = (id.to_owned(), consumer.to_owned());
    gale.app
        .state()
        .store
        .call(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO forges (name, kind, base_url) \
                 VALUES (?1, 'forgejo', 'https://' || ?1 || '.invalid')",
                [&id],
            )?;
            conn.execute(
                "UPDATE consumers SET forge = ?1 WHERE name = ?2",
                [&id, &consumer],
            )
        })
        .await
        .unwrap();
}

/// gale with a Prepared Consumer on each of the `forges`, `(Consumer,
/// Forge)`, booted with those adapters and then `tune`.
async fn gale_on(forges: &[(&str, &MemoryForge)], tune: impl FnOnce(&mut Options)) -> TestGale {
    use gale::forge::Forge;
    let gale = TestGale::start().await;
    for (consumer, forge) in forges {
        add(&gale, consumer).await;
        store_forge(&gale, forge.name(), consumer).await;
    }
    let mut adapters: Vec<Arc<dyn Forge>> = Vec::new();
    for (_, forge) in forges {
        if adapters.iter().all(|a| a.name() != forge.name()) {
            adapters.push(Arc::new((*forge).clone()));
        }
    }
    gale.restart_tuned(|_, options| {
        options.forges = adapters;
        tune(options);
    })
    .await
}

fn queued(queue: &Value) -> Vec<u64> {
    queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["number"].as_u64().unwrap())
        .collect()
}

#[tokio::test]
async fn each_stored_forge_queues_its_own_consumers() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;

    gale.app.state().poller.poll_now().await;

    assert_eq!(queued(&get(&gale, "/api/consumers/api/queue").await), [1]);
    assert_eq!(queued(&get(&gale, "/api/consumers/web/queue").await), [2]);
}

async fn capacity(gale: &TestGale, gib: u64) {
    let res = gale
        .send_authed(request_json(
            "PUT",
            "/api/settings",
            json!({
                "capacity_bytes": gib * GIB,
                "overhead_bytes": GIB,
                "prepare_reservation_bytes": 2 * GIB,
                "hold_wait_seconds": 600,
                "retention_days": 30
            }),
        ))
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}

async fn poll_and_pass(gale: &TestGale) {
    gale.app.state().poller.poll_now().await;
    gale.app.state().admission.pass().await;
}

/// Every Run keeps going until the test ends.
fn hold_runs_open(gale: &TestGale, issues: &[u64]) {
    set_dispatch(
        &gale.bin,
        r#"
report '{"event":"box","issue":"'$FAKE_ISSUE'","phase":"initial"}'
gate end
report '{"event":"settled","issue":"'$FAKE_ISSUE'","state":"complete"}'
"#,
    );
    for issue in issues {
        std::fs::write(gale.bin.join(format!("gate-{issue}-end")), "").unwrap();
    }
}

/// `(consumer, issue)` of each live Run.
async fn live(gale: &TestGale) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = get(gale, "/api/runs").await["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["live"] == true)
        .map(|r| {
            (
                r["consumer"].as_str().unwrap().to_owned(),
                r["issue"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// `(consumer#issue, position, verdict)` of each candidate in `status`.
async fn walked(gale: &TestGale) -> Vec<(String, u64, String)> {
    let status = get(gale, "/api/status").await;
    let mut out: Vec<(String, u64, String)> = status["hosts"][0]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                format!("{}#{}", c["consumer"].as_str().unwrap(), c["issue"]),
                c["position"].as_u64().unwrap(),
                c["verdict"]["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
async fn each_forge_walks_only_its_consumers_and_status_shows_every_walk() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    capacity(&gale, 30).await;
    hold_runs_open(&gale, &[1, 2]);

    poll_and_pass(&gale).await;

    assert_eq!(
        walked(&gale).await,
        [
            ("api#1".into(), 1, "launch".into()),
            ("web#2".into(), 1, "launch".into()),
        ]
    );
    for name in ["api", "web"] {
        let q = get(&gale, &format!("/api/consumers/{name}/queue")).await;
        assert!(!q["items"][0]["run"].is_null(), "{q:#}");
    }
}

#[tokio::test]
async fn passes_of_two_forges_never_over_admit_capacity() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    // Room for one 7 GiB Run.
    capacity(&gale, 13).await;
    hold_runs_open(&gale, &[1, 2]);

    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await.len(), 1);
    let mut verdicts: Vec<String> = walked(&gale).await.into_iter().map(|c| c.2).collect();
    verdicts.sort();
    assert_eq!(verdicts, ["capacity", "launch"]);
}

#[tokio::test]
async fn a_forge_slow_to_give_a_secret_does_not_delay_anothers_pass() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    capacity(&gale, 30).await;
    hold_runs_open(&gale, &[1, 2]);
    let asked = gale.bin.join("api-asked");
    let command = format!("touch '{}'; sleep 20; echo token", asked.display());
    set_command(&gale, "api", &command).await;
    gale.app.state().poller.poll_now().await;

    let admission = gale.app.state().admission.clone();
    tokio::spawn(async move { admission.pass().await });

    until(&gale, "/api/runs", "web's Run", |r| {
        r["runs"][0]["consumer"] == "web"
    })
    .await;
    appears(&asked).await;
}

async fn set_command(gale: &TestGale, consumer: &str, command: &str) {
    set_scoped_command(gale, &Scope::Consumer(consumer.into()), command).await;
}

async fn set_scoped_command(gale: &TestGale, scope: &Scope, command: &str) {
    gale.app
        .state()
        .secrets
        .set(
            scope,
            &Name::parse("CLAUDE_CODE_OAUTH_TOKEN").unwrap(),
            NewSecret::Command(command.into()),
            Actor::Operator,
        )
        .await
        .unwrap();
}

async fn set_clone_state(gale: &TestGale, consumer: &'static str, state: &'static str) {
    gale.app
        .state()
        .store
        .call(move |conn| {
            conn.execute(
                "UPDATE clones SET state = ?1 WHERE consumer = ?2",
                [state, consumer],
            )
        })
        .await
        .unwrap();
}

async fn set_revision_state(gale: &TestGale, consumer: &'static str, state: &'static str) {
    gale.app
        .state()
        .store
        .call(move |conn| {
            conn.execute(
                "UPDATE revisions SET state = ?1 WHERE consumer = ?2",
                [state, consumer],
            )
        })
        .await
        .unwrap();
}

async fn appears(path: &Path) {
    for _ in 0..400 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{} never appeared", path.display());
}

/// Gives `marker` a Secret Command that shows a pass has resolved it, and
/// zed one that hangs until its gate opens: `[marker asked, zed asked, gate]`.
async fn marked_and_gated(gale: &TestGale, marker: &str) -> [PathBuf; 3] {
    let [listed, asked, gate] =
        ["marker-asked", "zed-asked", "zed-gate"].map(|name| gale.bin.join(name));
    let command = format!("touch '{}'; echo token", listed.display());
    set_command(gale, marker, &command).await;
    let command = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; echo token",
        asked.display(),
        gate.display()
    );
    set_command(gale, "zed", &command).await;
    [listed, asked, gate]
}

/// The launch lock stays free while zed's Secret Command runs, and zed's Run
/// launches once it returns.
async fn zed_launches_without_holding_up_the_lock(gale: &TestGale, asked: &Path, gate: &Path) {
    appears(asked).await;
    let runs = gale.app.state().runs.clone();
    let free = tokio::time::timeout(Duration::from_secs(5), runs.hold_launches())
        .await
        .is_ok();
    std::fs::write(gate, "").unwrap();
    assert!(free, "zed's Secret Command ran under the launch lock");

    until(gale, "/api/runs", "zed's Run", |r| {
        r["runs"][0]["consumer"] == "zed"
    })
    .await;
    assert_eq!(gale.app.state().consumers.secrets_unavailable("zed"), None);
}

#[tokio::test]
async fn a_consumer_cloned_during_a_pass_has_its_secrets_resolved_outside_the_launch_lock() {
    let a = forge("a", "api");
    a.add_repo("acme/zed");
    issue(&a, "zed", 1);
    let gale = gale_on(&[("api", &a), ("zed", &a)], |_| {}).await;
    capacity(&gale, 30).await;
    hold_runs_open(&gale, &[1]);
    gale.app.state().poller.poll_now().await;
    let [listed, asked, gate] = marked_and_gated(&gale, "api").await;
    set_clone_state(&gale, "zed", "cloning").await;
    let runs = gale.app.state().runs.clone();
    let admission = gale.app.state().admission.clone();

    // Holds the pass between resolving Secrets and walking its Consumers.
    let launching = runs.hold_launches().await;
    admission.kick();
    admission.start();
    appears(&listed).await;
    set_clone_state(&gale, "zed", "cloned").await;
    drop(launching);

    zed_launches_without_holding_up_the_lock(&gale, &asked, &gate).await;
}

#[tokio::test]
async fn a_revision_prepared_during_a_pass_has_its_secrets_resolved_outside_the_launch_lock() {
    let a = forge("a", "zed");
    a.add_repo("acme/zzz");
    issue(&a, "zed", 1);
    // Consumers resolve in name order: zzz's Command shows zed's turn is over.
    let gale = gale_on(&[("zed", &a), ("zzz", &a)], |_| {}).await;
    capacity(&gale, 30).await;
    hold_runs_open(&gale, &[1]);
    gale.app.state().poller.poll_now().await;
    let [listed, asked, gate] = marked_and_gated(&gale, "zzz").await;
    set_revision_state(&gale, "zed", "preparing").await;
    let runs = gale.app.state().runs.clone();
    let admission = gale.app.state().admission.clone();

    let launching = runs.hold_launches().await;
    admission.kick();
    admission.start();
    appears(&listed).await;
    set_revision_state(&gale, "zed", "prepared").await;
    drop(launching);

    zed_launches_without_holding_up_the_lock(&gale, &asked, &gate).await;
}

/// zed's token starts in `before`; while a pass holds what it resolved, the
/// Operator gives zed its own. The Run gets the new one.
async fn zed_gets_the_token_set_during_a_pass(before: Option<Scope>) {
    let a = forge("a", "zed");
    a.add_repo("acme/zzz");
    issue(&a, "zed", 1);
    // Consumers resolve in name order: zzz's Command shows zed's turn is over.
    let gale = gale_on(&[("zed", &a), ("zzz", &a)], |_| {}).await;
    capacity(&gale, 30).await;
    set_dispatch(
        &gale.bin,
        "printf %s \"$CLAUDE_CODE_OAUTH_TOKEN\" > \"$FAKE_BIN/token\"\n",
    );
    gale.app.state().poller.poll_now().await;
    let [listed, asked, gate] =
        ["marker-asked", "zed-asked", "zed-gate"].map(|name| gale.bin.join(name));
    if let Some(scope) = before {
        set_scoped_command(&gale, &scope, "echo old-token").await;
    }
    let command = format!("touch '{}'; echo token", listed.display());
    set_command(&gale, "zzz", &command).await;
    let runs = gale.app.state().runs.clone();
    let admission = gale.app.state().admission.clone();

    let launching = runs.hold_launches().await;
    admission.kick();
    admission.start();
    appears(&listed).await;
    let command = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; echo new-token",
        asked.display(),
        gate.display()
    );
    set_command(&gale, "zed", &command).await;
    drop(launching);

    zed_launches_without_holding_up_the_lock(&gale, &asked, &gate).await;
    until(&gale, "/api/runs", "an ended Run", |r| {
        r["runs"][0]["live"] == false
    })
    .await;
    let given = std::fs::read_to_string(gale.bin.join("token")).unwrap();
    assert_eq!(given, "new-token");
}

#[tokio::test]
async fn a_secret_replaced_during_a_pass_is_resolved_again_outside_the_launch_lock() {
    zed_gets_the_token_set_during_a_pass(Some(Scope::Consumer("zed".into()))).await;
}

#[tokio::test]
async fn a_nearer_secret_added_during_a_pass_is_resolved_outside_the_launch_lock() {
    zed_gets_the_token_set_during_a_pass(Some(Scope::Gale)).await;
}

#[tokio::test]
async fn a_secret_first_set_during_a_pass_is_resolved_outside_the_launch_lock() {
    zed_gets_the_token_set_during_a_pass(None).await;
}

#[tokio::test]
async fn secrets_gale_cannot_check_launch_nothing_and_are_not_called_unresolved() {
    let a = forge("a", "api");
    issue(&a, "api", 1);
    let gale = gale_on(&[("api", &a)], |_| {}).await;
    capacity(&gale, 30).await;
    // A Command that is not UTF-8 makes reading the entry a store error.
    gale.app
        .state()
        .store
        .call(|conn| {
            conn.execute(
                "INSERT INTO secrets (scope, name, command) VALUES \
                 ('consumer:api', 'CLAUDE_CODE_OAUTH_TOKEN', CAST(x'ff' AS TEXT))",
                [],
            )
        })
        .await
        .unwrap();

    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, []);
    let status = get(&gale, "/api/status").await;
    let verdict = &status["hosts"][0]["candidates"][0]["verdict"];
    let sentence = verdict["sentence"].as_str().unwrap();
    assert!(sentence.contains("could not check"), "{verdict:#}");
}

#[tokio::test]
async fn a_forge_whose_credential_fails_stops_polling_and_launching_only_its_consumers() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    capacity(&gale, 30).await;
    hold_runs_open(&gale, &[1, 2]);
    gale.app.state().poller.poll_now().await;

    a.set_health(Health::Stopped("rejected (401)".into()));
    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, [("web".into(), 2)]);
    assert_eq!(
        walked(&gale).await,
        [
            ("api#1".into(), 1, "credential_failing".into()),
            ("web#2".into(), 1, "launch".into()),
        ]
    );
    let forge = gale.forge("a").await;
    assert_eq!(forge["poll"]["state"], "stopped");
    assert_eq!(
        forge["poll"]["reason"],
        "Polling stopped for the a Forge's Consumers: the gale credential failed (rejected \
         (401)). Fix it in Settings → Forges."
    );

    a.set_health(Health::Ok);
    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, [("api".into(), 1), ("web".into(), 2)]);
}

/// Boots two Forges that poll and admit on their own, `a` set up by `break_a`,
/// and waits for `b`'s Consumer to launch.
async fn b_launches_whatever_a_does(break_a: impl FnOnce(&MemoryForge)) {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    issue(&b, "web", 2);
    break_a(&a);
    let gale = gale_on(&[("api", &a), ("web", &b)], |options| {
        options.poll_every = Some(Duration::from_secs(60));
        options.admit = true;
    })
    .await;

    until(&gale, "/api/runs", "web's Run", |r| {
        r["runs"][0]["consumer"] == "web"
    })
    .await;
}

#[tokio::test]
async fn a_forge_that_never_answers_delays_no_other_forges_poll_or_pass() {
    b_launches_whatever_a_does(|a| a.set_delay(Duration::from_secs(3600))).await;
}

#[tokio::test]
async fn a_failing_forge_delays_no_other_forges_poll_or_pass() {
    b_launches_whatever_a_does(|a| a.set_health(Health::Failing("it is down".into()))).await;
}

#[tokio::test]
async fn a_consumer_moved_to_a_forge_whose_poll_has_the_same_number_still_launches() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    issue(&a, "api", 1);
    b.add_repo("acme/api");
    issue(&b, "api", 1);
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    capacity(&gale, 30).await;
    let poller = gale.app.state().poller.clone();
    let on_api = async || poller.of("api").await.unwrap().clone();

    on_api().await.poll_now().await;
    let polled = poller.queue("api").await.poll;
    gale.app.state().admission.pass().await;
    until(&gale, "/api/runs", "a finished Run", |r| {
        r["runs"][0]["live"] == false
    })
    .await;

    gale.app
        .state()
        .store
        .call(|conn| conn.execute("UPDATE consumers SET forge = 'b' WHERE name = 'api'", []))
        .await
        .unwrap();
    on_api().await.poll_now().await;
    assert_eq!(poller.queue("api").await.poll, polled, "the collision");
    gale.app.state().admission.pass().await;

    until(&gale, "/api/runs", "a second Run", |r| {
        r["runs"].as_array().unwrap().len() == 2
    })
    .await;
}

#[tokio::test]
async fn a_forges_pass_orders_and_caps_its_candidates() {
    let a = forge("a", "api");
    issue(&a, "api", 1);
    a.put_issue(
        "acme/api",
        SeedIssue::new(2, "Look into it").label("agent-research"),
    );
    let gale = gale_on(&[("api", &a)], |_| {}).await;
    // Room for one Run.
    capacity(&gale, 7).await;
    hold_runs_open(&gale, &[2]);

    poll_and_pass(&gale).await;

    assert_eq!(live(&gale).await, [("api".into(), 2)]);
    assert_eq!(
        walked(&gale).await,
        [
            ("api#1".into(), 2, "capacity".into()),
            ("api#2".into(), 1, "launch".into()),
        ]
    );
}

/// Launches `web`'s #4 on `b` into a Startup failure, and waits for it to end.
async fn startup_failure_on(b: &MemoryForge, gale: &TestGale) -> String {
    set_dispatch(
        &gale.bin,
        "echo \"error: flake 'git+file:///x' does not provide attribute 'apps.x86_64-linux.default'\" >&2\nexit 1\n",
    );
    issue(b, "web", 4);
    poll_and_pass(gale).await;
    let runs = until(gale, "/api/runs", "an ended Run", |r| {
        r["runs"][0]["state"] == "startup_failed"
    })
    .await;
    runs["runs"][0]["id"].as_str().unwrap().to_owned()
}

async fn relabelled(forge: &MemoryForge, n: usize) -> Vec<Relabel> {
    for _ in 0..400 {
        if forge.relabels().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    forge.relabels()
}

#[tokio::test]
async fn a_startup_failure_is_labelled_on_the_consumers_forge() {
    let b = forge("b", "web");
    let gale = gale_on(&[("web", &b)], |_| {}).await;

    startup_failure_on(&b, &gale).await;

    let done = relabelled(&b, 1).await;
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0].add, "agent-startup-failed");
    assert!(done[0].create);
    assert!(gale.github.labels_of("acme/web", 4).is_empty());
}

#[tokio::test]
async fn retry_relabels_on_the_consumers_forge() {
    let b = forge("b", "web");
    let gale = gale_on(&[("web", &b)], |_| {}).await;
    let id = startup_failure_on(&b, &gale).await;
    relabelled(&b, 1).await;

    let res = gale
        .send_authed(request("POST", &format!("/api/runs/{id}/retry")))
        .await;

    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let done = relabelled(&b, 2).await;
    assert_eq!(done[1].add, DISPATCH);
    assert!(!done[1].create);
    assert!(done[1].remove.contains(&"agent-startup-failed".to_owned()));
}

#[tokio::test]
async fn retry_names_the_forge_whose_credential_stopped() {
    let b = forge("b", "web");
    let gale = gale_on(&[("web", &b)], |_| {}).await;
    let id = startup_failure_on(&b, &gale).await;
    relabelled(&b, 1).await;
    b.set_health(Health::Stopped("it was revoked".into()));

    let res = gale
        .send_authed(request("POST", &format!("/api/runs/{id}/retry")))
        .await;

    let body = body_json(res).await;
    assert!(
        body.to_string()
            .contains("gale has no working Memory credential to re-label #4: it was revoked"),
        "{body}"
    );
}

#[tokio::test]
async fn adding_a_consumer_relists_through_the_github_forge() {
    let github = MemoryForge::new("github");
    let adapter: Arc<dyn gale::forge::Forge> = Arc::new(github.clone());
    let gale = TestGale::start_tuned(|_, options| options.forges = vec![adapter]).await;

    let body = json!({ "repo": "acme/api" });
    let res = gale
        .send_authed(request_json("POST", "/api/consumers", body))
        .await;

    assert_eq!(res.status(), StatusCode::ACCEPTED);
    assert_eq!(github.relists(), 1);
}

#[tokio::test]
async fn a_run_gets_its_own_forges_credential() {
    let b = forge("b", "web");
    b.set_run_credential(RunCredential::Minted(Ok(Secret::new("forge-b-token"))));
    let gale = gale_on(&[("web", &b)], |_| {}).await;
    set_dispatch(&gale.bin, "printf %s \"$GH_TOKEN\" > \"$FAKE_BIN/token\"\n");
    issue(&b, "web", 4);

    poll_and_pass(&gale).await;

    until(&gale, "/api/runs", "an ended Run", |r| {
        r["runs"][0]["live"] == false
    })
    .await;
    let given = std::fs::read_to_string(gale.bin.join("token")).unwrap();
    assert_eq!(given, "forge-b-token");
}

#[tokio::test]
async fn a_fetch_takes_the_credential_of_the_consumers_forge() {
    let b = forge("b", "web");
    let gale = gale_on(&[("web", &b)], |o| o.admit = false).await;
    let secrets = &gale.app.state().secrets;
    let broken = Name::parse("BROKEN").unwrap();
    let command = NewSecret::Command("exit 1".into());
    secrets
        .set(&Scope::Gale, &broken, command, Actor::Operator)
        .await
        .unwrap();
    let failure = secrets.resolve(&Scope::Gale, &broken).await.unwrap().err();
    b.set_run_credential(RunCredential::Minted(Err(failure.unwrap())));
    b.set_tip("acme/web", "0123456789012345678901234567890123456789");

    gale.app.state().poller.poll_now().await;

    let why = gale.app.state().consumers.secrets_unavailable("web");
    let why = why.expect("web is Secrets unavailable");
    assert!(why.starts_with("the Forge credential, "), "{why}");
}

#[tokio::test]
async fn a_forge_slow_to_relabel_delays_no_other_forges_startup_failure_label() {
    let (a, b) = (forge("a", "api"), forge("b", "web"));
    let gale = gale_on(&[("api", &a), ("web", &b)], |_| {}).await;
    capacity(&gale, 30).await;
    set_dispatch(
        &gale.bin,
        "echo \"error: flake 'git+file:///x' does not provide attribute 'apps.x86_64-linux.default'\" >&2\nexit 1\n",
    );
    a.set_relabel_delay(Duration::from_secs(3600));
    issue(&a, "api", 1);
    poll_and_pass(&gale).await;
    until(&gale, "/api/runs", "an ended Run", |r| {
        r["runs"][0]["state"] == "startup_failed"
    })
    .await;

    issue(&b, "web", 4);
    poll_and_pass(&gale).await;

    assert_eq!(relabelled(&b, 1).await.len(), 1);
}
