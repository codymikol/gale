//! The token login and request checks (R-AUTH-1..3, ADR 0009).

mod support;

use axum::http::{StatusCode, header};
use support::{HOST, TestGale, body_json, request};

#[tokio::test]
async fn the_login_url_sets_a_strict_http_only_cookie_and_lands_in_the_app() {
    let gale = TestGale::start().await;

    let res = gale.send(request("GET", &gale.login_path())).await;

    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()[header::LOCATION], "/");
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Strict"), "{cookie}");
    assert!(cookie.contains("Path=/"), "{cookie}");
    assert!(
        !cookie.contains(gale.app.token().secret()),
        "the cookie must hold a hash of the token, not the token"
    );
}

#[tokio::test]
async fn the_login_url_names_the_loopback_port() {
    let gale = TestGale::start().await;
    let url = gale.app.login_url();
    assert!(
        url.starts_with(&format!("http://{HOST}/login?token=")),
        "{url}"
    );
}

#[tokio::test]
async fn a_wrong_token_does_not_log_in() {
    let gale = TestGale::start().await;

    let res = gale.send(request("GET", "/login?token=nope")).await;

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn requests_without_the_cookie_are_rejected() {
    let gale = TestGale::start().await;

    for path in ["/", "/api/status", "/app.js", "/fonts/geist.woff2"] {
        let res = gale.send(request("GET", path)).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let res = gale.send(request("GET", "/api/status")).await;
    let body = body_json(res).await;
    assert_eq!(body["error"]["code"], "unauthenticated");
}

#[tokio::test]
async fn a_forged_cookie_is_rejected() {
    let gale = TestGale::start().await;
    let mut req = request("GET", "/api/status");
    req.headers_mut()
        .insert(header::COOKIE, "gale_session=deadbeef".parse().unwrap());

    let res = gale.send(req).await;

    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_cookie_admits_later_requests() {
    let gale = TestGale::start().await;

    let res = gale.send_authed(request("GET", "/api/status")).await;

    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_host_not_on_the_allowlist_is_rejected_even_with_the_cookie() {
    let gale = TestGale::start().await;
    let cookie = gale.login().await;

    for host in ["evil.example:7314", "127.0.0.1:9999", "attacker.test"] {
        let mut req = request("GET", "/api/status");
        req.headers_mut()
            .insert(header::HOST, host.parse().unwrap());
        req.headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        let res = gale.send(req).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{host}");
        assert_eq!(body_json(res).await["error"]["code"], "host_not_allowed");
    }
}

#[tokio::test]
async fn a_host_not_on_the_allowlist_cannot_log_in() {
    let gale = TestGale::start().await;
    let mut req = request("GET", &gale.login_path());
    req.headers_mut()
        .insert(header::HOST, "rebound.example:7314".parse().unwrap());

    let res = gale.send(req).await;

    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(res.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn loopback_names_are_allowed_hosts() {
    let gale = TestGale::start().await;
    let cookie = gale.login().await;

    for host in ["127.0.0.1:7314", "localhost:7314", "[::1]:7314"] {
        let mut req = request("GET", "/api/status");
        req.headers_mut()
            .insert(header::HOST, host.parse().unwrap());
        req.headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        assert_eq!(gale.send(req).await.status(), StatusCode::OK, "{host}");
    }
}

#[tokio::test]
async fn a_non_get_with_a_foreign_origin_is_rejected() {
    let gale = TestGale::start().await;
    let cookie = gale.login().await;

    for origin in [Some("http://evil.example"), Some("null"), None] {
        let mut req = request("POST", "/api/status");
        req.headers_mut().remove(header::ORIGIN);
        if let Some(o) = origin {
            req.headers_mut().insert(header::ORIGIN, o.parse().unwrap());
        }
        req.headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        let res = gale.send(req).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(body_json(res).await["error"]["code"], "origin_not_allowed");
    }
}

#[tokio::test]
async fn a_non_get_with_a_matching_origin_passes_the_checks() {
    let gale = TestGale::start().await;

    // /api/status is GET-only; reaching the router's 405 proves the
    // Host, Origin and cookie checks all passed.
    let res = gale.send_authed(request("POST", "/api/status")).await;

    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
}
