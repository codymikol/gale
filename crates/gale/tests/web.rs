//! The embedded web app shell (R-WEB-7, R-WEB-8).

mod support;

use axum::http::{StatusCode, header};
use support::{TestGale, body_bytes, body_text, request};

async fn get(gale: &TestGale, path: &str) -> (StatusCode, String, Vec<u8>) {
    let res = gale.send_authed(request("GET", path)).await;
    let status = res.status();
    let ty = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (status, ty, body_bytes(res).await)
}

#[tokio::test]
async fn the_root_serves_the_app_shell() {
    let gale = TestGale::start().await;

    let res = gale.send_authed(request("GET", "/")).await;

    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let html = body_text(res).await;
    assert!(html.contains("<gale-app"), "{html}");
    assert!(html.contains(r#"type="module""#), "{html}");
}

#[tokio::test]
async fn the_app_element_draws_the_header() {
    let gale = TestGale::start().await;

    let (status, ty, js) = get(&gale, "/components/gale-app.js").await;

    assert_eq!(status, StatusCode::OK);
    assert!(ty.contains("javascript"), "{ty}");
    let js = String::from_utf8(js).unwrap();
    for part in [
        "customElements.define('gale-app'",
        "wordmark",
        "gale-capacity",
        "Settings",
        "Add Consumer",
        "extends GaleElement",
    ] {
        assert!(js.contains(part), "gale-app.js lacks {part}");
    }
}

#[tokio::test]
async fn every_gale_element_adopts_the_shared_token_sheet() {
    let gale = TestGale::start().await;

    let (status, _, js) = get(&gale, "/components/base.js").await;

    assert_eq!(status, StatusCode::OK);
    let js = String::from_utf8(js).unwrap();
    assert!(js.contains("import { tokens } from '../tokens.js'"));
    assert!(js.contains("adoptedStyleSheets"));
}

#[tokio::test]
async fn the_shared_token_sheet_has_both_palettes_and_follows_the_system_live() {
    let gale = TestGale::start().await;

    let (status, _, js) = get(&gale, "/tokens.js").await;

    assert_eq!(status, StatusCode::OK);
    let js = String::from_utf8(js).unwrap();
    // Light is palette H, Dark is palette L ("dim"); their backgrounds.
    assert!(js.contains("#FCFCFD"), "Light (H) palette missing");
    assert!(js.contains("#22211F"), "Dark (L) palette missing");
    assert!(js.contains("prefers-color-scheme: dark"));
    assert!(js.contains("new CSSStyleSheet"));
}

#[tokio::test]
async fn fonts_are_served_from_the_binary() {
    let gale = TestGale::start().await;

    for font in ["/fonts/geist.woff2", "/fonts/bricolage-grotesque.woff2"] {
        let (status, ty, bytes) = get(&gale, font).await;
        assert_eq!(status, StatusCode::OK, "{font}");
        assert_eq!(ty, "font/woff2", "{font}");
        assert_eq!(&bytes[..4], b"wOF2", "{font} is not a woff2 file");
    }
    let (status, ty, css) = get(&gale, "/fonts.css").await;
    assert_eq!(status, StatusCode::OK);
    assert!(ty.starts_with("text/css"));
    let css = String::from_utf8(css).unwrap();
    assert!(css.contains("Bricolage Grotesque") && css.contains("Geist"));
}

#[tokio::test]
async fn nothing_in_the_web_app_is_fetched_from_another_origin() {
    let gale = TestGale::start().await;

    for path in [
        "/",
        "/fonts.css",
        "/tokens.js",
        "/main.js",
        "/components/gale-app.js",
    ] {
        let (status, _, body) = get(&gale, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        let text = String::from_utf8(body).unwrap();
        assert!(
            !text.contains("http://") && !text.contains("https://") && !text.contains("//fonts."),
            "{path} references another origin"
        );
    }
}

#[tokio::test]
async fn settings_routes_to_a_secrets_tab_in_the_panel() {
    let gale = TestGale::start().await;
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();

    let main = text(get(&gale, "/main.js").await.2);
    for c in ["gale-panel", "gale-settings", "gale-secrets-settings"] {
        assert!(
            main.contains(&format!("./components/{c}.js")),
            "main.js lacks {c}"
        );
        let (status, _, _) = get(&gale, &format!("/components/{c}.js")).await;
        assert_eq!(status, StatusCode::OK, "{c}");
    }
    let app = text(get(&gale, "/components/gale-app.js").await.2);
    assert!(app.contains("<gale-panel>"));
    let settings = text(get(&gale, "/components/gale-settings.js").await.2);
    assert!(settings.contains("secrets: 'gale-secrets-settings'"));
    let tab = text(get(&gale, "/components/gale-secrets-settings.js").await.2);
    for part in [
        "Save changes",
        "Test",
        "Delete",
        "Add a gale-wide Secret",
        "type=\"password\"",
    ] {
        assert!(tab.contains(part), "the Secrets tab lacks {part}");
    }
}

#[tokio::test]
async fn the_forges_tab_and_the_first_run_screen_are_served() {
    let gale = TestGale::start().await;
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();

    let main = text(get(&gale, "/main.js").await.2);
    for c in ["gale-forges", "gale-first-run"] {
        assert!(
            main.contains(&format!("./components/{c}.js")),
            "main.js lacks {c}"
        );
    }
    let settings = text(get(&gale, "/components/gale-settings.js").await.2);
    assert!(settings.contains("forges: 'gale-forges'"));
    let tab = text(get(&gale, "/components/gale-forges.js").await.2);
    for part in [
        "Save changes",
        "Test",
        "RATE_LIMIT_WARNING",
        "type=\"password\"",
        // The App (R-WEB-5, AC 14).
        "value=\"app\"",
        "Refresh installations",
        "Requests left this hour",
        "Owners with no installation",
        "Runs push as",
    ] {
        assert!(tab.contains(part), "the Forges tab lacks {part}");
    }
    let app = text(get(&gale, "/components/gale-app.js").await.2);
    assert!(app.contains("<gale-first-run>"));
    for module in ["/credential.js", "/forges.js"] {
        let (status, _, _) = get(&gale, module).await;
        assert_eq!(status, StatusCode::OK, "{module}");
    }
}

#[tokio::test]
async fn the_browser_tab_and_the_tab_signals_are_served() {
    let gale = TestGale::start().await;
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();

    let main = text(get(&gale, "/main.js").await.2);
    assert!(main.contains("./components/gale-browser-settings.js"));
    let settings = text(get(&gale, "/components/gale-settings.js").await.2);
    assert!(settings.contains("browser: 'gale-browser-settings'"));
    let tab = text(get(&gale, "/components/gale-browser-settings.js").await.2);
    for part in [
        "Save changes",
        "Light",
        "Dark",
        "System",
        "Allow notifications",
        "name=\"problems\"",
        "name=\"endings\"",
    ] {
        assert!(tab.contains(part), "This browser lacks {part}");
    }
    let app = text(get(&gale, "/components/gale-app.js").await.2);
    assert!(app.contains("document.title = titleText("));
    assert!(app.contains("notifier.onSnapshot"));
    let html = text(get(&gale, "/").await.2);
    assert!(html.contains(r#"rel="icon""#), "{html}");
    let (status, ty, _) = get(&gale, "/favicon.svg").await;
    assert_eq!(status, StatusCode::OK);
    assert!(ty.starts_with("image/svg+xml"), "{ty}");
    let (status, _, _) = get(&gale, "/notices.js").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_unknown_asset_is_a_404() {
    let gale = TestGale::start().await;
    let (status, _, _) = get(&gale, "/no-such-file.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
