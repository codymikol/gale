//! The REST API's minimal surface (R-API-3).

mod support;

use axum::http::{StatusCode, header};
use support::{TestGale, body_json, request};

#[tokio::test]
async fn status_reports_gales_version_and_schema() {
    let gale = TestGale::start().await;

    let res = gale.send_authed(request("GET", "/api/status")).await;

    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let body = body_json(res).await;
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        body["schema"],
        gale::store::MIGRATIONS.last().unwrap().version
    );
}

#[tokio::test]
async fn an_unknown_api_path_is_a_json_404() {
    let gale = TestGale::start().await;

    let res = gale.send_authed(request("GET", "/api/nope")).await;

    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let body = body_json(res).await;
    assert_eq!(body["error"]["code"], "not_found");
    assert!(body["error"]["message"].is_string());
}

#[tokio::test]
async fn a_wrong_method_is_a_json_405() {
    let gale = TestGale::start().await;

    let res = gale.send_authed(request("DELETE", "/api/status")).await;

    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(body_json(res).await["error"]["code"], "method_not_allowed");
}
