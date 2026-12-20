//! Gale-wide settings (G-3, US-13, R-WEB-5): `GET/PUT /api/settings`, each
//! change an Action, and Capacity in `status` (R-API-1).

mod support;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{StatusCode, header};
use gale::actions::{self, Scope};
use gale::actor::Actor;
use gale::capacity::{GIB, Measurement, MemoryProbe, ProbeFuture, Runtime};
use serde_json::{Value, json};
use support::{TestGale, body_json, request};

async fn put_settings(gale: &TestGale, body: Value) -> axum::http::Response<Body> {
    let mut req = request("PUT", "/api/settings");
    *req.body_mut() = Body::from(body.to_string());
    req.headers_mut()
        .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    gale.send_authed(req).await
}

async fn get_json(gale: &TestGale, uri: &str) -> Value {
    let res = gale.send_authed(request("GET", uri)).await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await
}

fn defaults() -> Value {
    json!({
        "capacity_bytes": null,
        "overhead_bytes": GIB,
        "prepare_reservation_bytes": 2 * GIB,
        "hold_wait_seconds": 600,
        "retention_days": 30,
    })
}

#[tokio::test]
async fn a_fresh_gale_has_the_default_settings() {
    let gale = TestGale::start().await;

    assert_eq!(get_json(&gale, "/api/settings").await, defaults());
}

#[tokio::test]
async fn settings_round_trip_every_field_and_survive_a_restart() {
    let gale = TestGale::start().await;
    let new = json!({
        "capacity_bytes": 24 * GIB,
        "overhead_bytes": GIB + GIB / 2,
        "prepare_reservation_bytes": 3 * GIB,
        "hold_wait_seconds": 300,
        "retention_days": 7,
    });

    let res = put_settings(&gale, new.clone()).await;

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await, new);
    assert_eq!(get_json(&gale, "/api/settings").await, new);

    let again = gale.restart().await;
    assert_eq!(get_json(&again, "/api/settings").await, new);
}

#[tokio::test]
async fn each_changed_setting_is_an_action_by_the_operator() {
    let gale = TestGale::start().await;
    let mut new = defaults();
    new["capacity_bytes"] = json!(24 * GIB);
    new["retention_days"] = json!(14);

    put_settings(&gale, new.clone()).await;

    let store = &gale.app.state().store;
    let acts = settings_actions(store).await;
    let details: Vec<_> = acts.iter().map(|a| a.detail.as_str()).collect();
    assert_eq!(
        details,
        [
            "Set the retention age to 14 days.",
            "Set Capacity to 24 GiB.",
        ]
    );
    assert!(
        acts.iter()
            .all(|a| a.actor == Actor::Operator && a.what == "settings" && a.consumer.is_none())
    );

    // Saving the same values again changes nothing, so records nothing.
    put_settings(&gale, new.clone()).await;
    assert_eq!(settings_actions(store).await.len(), 2);

    new["capacity_bytes"] = Value::Null;
    put_settings(&gale, new).await;
    let latest = &actions::list(store, Scope::GaleWide, 1).await.unwrap()[0];
    assert_eq!(
        latest.detail,
        "Cleared the Capacity figure, so gale uses the measured one."
    );
}

#[tokio::test]
async fn bad_settings_are_a_400_and_change_nothing() {
    let gale = TestGale::start().await;
    for bad in [
        json!({"overhead_bytes": GIB}),
        json!({"capacity_bytes": 0, "overhead_bytes": GIB, "prepare_reservation_bytes": 0, "hold_wait_seconds": 0, "retention_days": 30}),
        json!({"capacity_bytes": null, "overhead_bytes": GIB, "prepare_reservation_bytes": 0, "hold_wait_seconds": 0, "retention_days": 0}),
        json!({"capacity_bytes": null, "overhead_bytes": -1, "prepare_reservation_bytes": 0, "hold_wait_seconds": 0, "retention_days": 3}),
        json!({"capacity_bytes": null, "overhead_bytes": GIB, "prepare_reservation_bytes": 0, "hold_wait_seconds": 0, "retention_days": 3, "extra": 1}),
    ] {
        let res = put_settings(&gale, bad.clone()).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(
            body_json(res).await["error"]["code"],
            "bad_settings",
            "{bad}"
        );
    }
    assert_eq!(get_json(&gale, "/api/settings").await, defaults());
}

fn local(status: &Value) -> &Value {
    let hosts = status["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0]["name"], "local");
    &hosts[0]
}

#[tokio::test]
async fn status_has_the_measured_capacity_per_host() {
    let gale = TestGale::start().await; // measures podman with 32 GiB

    let status = get_json(&gale, "/api/status").await;
    let host = local(&status);

    assert_eq!(host["runtime"], "podman");
    assert_eq!(host["measured_bytes"], 32 * GIB - 512 * 1024 * 1024);
    assert_eq!(host["capacity_bytes"], 32 * GIB - 512 * 1024 * 1024);
    assert_eq!(host["capacity_source"], "measured");
    assert_eq!(host["used_bytes"], 0);
    assert_eq!(host["runs"], json!([]));
    assert_eq!(host["conditions"], json!([]));
}

#[tokio::test]
async fn a_capacity_figure_overrides_the_measured_one_and_clearing_it_reverts() {
    let gale = TestGale::start().await;
    let measured = 32 * GIB - 512 * 1024 * 1024;
    let mut new = defaults();
    new["capacity_bytes"] = json!(12 * GIB);

    put_settings(&gale, new.clone()).await;
    let host = local(&get_json(&gale, "/api/status").await).clone();
    assert_eq!(host["capacity_bytes"], 12 * GIB);
    assert_eq!(host["measured_bytes"], measured);
    assert_eq!(host["capacity_source"], "operator");

    new["capacity_bytes"] = Value::Null;
    put_settings(&gale, new).await;
    let host = local(&get_json(&gale, "/api/status").await).clone();
    assert_eq!(host["capacity_bytes"], measured);
    assert_eq!(host["capacity_source"], "measured");
}

#[tokio::test]
async fn saving_a_capacity_figure_publishes_status_on_the_stream() {
    let gale = TestGale::start().await;
    let (_, mut rx) = gale.app.state().events.subscribe(None);
    let mut new = defaults();
    new["capacity_bytes"] = json!(20 * GIB);

    put_settings(&gale, new).await;

    let event = rx.try_recv().expect("a status event");
    assert_eq!(event.kind, gale::events::Kind::Status);
    let status: Value = serde_json::from_str(&event.data).unwrap();
    assert_eq!(local(&status)["capacity_bytes"], 20 * GIB);
}

#[tokio::test]
async fn a_host_with_no_container_runtime_has_a_condition_sentence() {
    let gale =
        TestGale::start_with_probe(Arc::new(gale::capacity::FixedProbe(Measurement::NoRuntime)))
            .await;

    let status = get_json(&gale, "/api/status").await;
    let host = local(&status);

    assert_eq!(host["runtime"], Value::Null);
    assert_eq!(host["measured_bytes"], Value::Null);
    assert_eq!(host["capacity_bytes"], Value::Null);
    let conditions = host["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1);
    assert_eq!(conditions[0]["code"], "no_container_runtime");
    assert!(
        conditions[0]["sentence"]
            .as_str()
            .unwrap()
            .contains("container runtime")
    );
}

/// A probe the test can change between measurements.
struct Dial(Mutex<Measurement>);

impl MemoryProbe for Dial {
    fn measure(&self) -> ProbeFuture<'_> {
        let m = *self.0.lock().unwrap();
        Box::pin(async move { m })
    }
}

#[tokio::test]
async fn gale_measures_again_and_publishes_a_changed_capacity() {
    let dial = Arc::new(Dial(Mutex::new(Measurement::Runtime {
        runtime: Runtime::PodmanMachine,
        total_bytes: 8 * GIB,
    })));
    let gale = TestGale::start_with_probe(dial.clone()).await;
    let (_, mut rx) = gale.app.state().events.subscribe(None);
    tokio::time::pause();
    tokio::task::yield_now().await; // let gale's measuring task start waiting

    *dial.0.lock().unwrap() = Measurement::Runtime {
        runtime: Runtime::PodmanMachine,
        total_bytes: 16 * GIB,
    };
    tokio::time::advance(gale::capacity::REMEASURE_EVERY + std::time::Duration::from_secs(1)).await;
    // Real time again, so gale's database thread can answer in time.
    tokio::time::resume();

    let event = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("a status event")
        .unwrap();
    let status: Value = serde_json::from_str(&event.data).unwrap();
    assert_eq!(
        local(&status)["measured_bytes"],
        16 * GIB - 512 * 1024 * 1024
    );
    assert_eq!(local(&status)["runtime"], "podman_machine");
}

/// The gale-wide Actions about settings, newest first (the first start's
/// credential Actions left out).
async fn settings_actions(store: &gale::store::Store) -> Vec<actions::Action> {
    actions::list(store, Scope::GaleWide, 50)
        .await
        .unwrap()
        .into_iter()
        .filter(|a| a.what == "settings")
        .collect()
}
