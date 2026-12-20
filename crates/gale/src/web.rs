//! The embedded web app (PRD §2.3, R-WEB-7, R-WEB-8): plain Custom Elements,
//! Shadow DOM and ES modules from `crates/gale/web/`, compiled into the
//! binary. Fonts are served from here too, never from a CDN.

use axum::Router;
use axum::body::Body;
use axum::http::{Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

use crate::error::ApiError;

#[derive(Embed)]
#[folder = "web/"]
struct Assets;

/// Serves `/` as `index.html` and every other path as the embedded file of
/// that name.
pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().fallback(serve)
}

async fn serve(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        p => p,
    };
    let Some(file) = Assets::get(path) else {
        return ApiError::not_found().into_response();
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // The shell is small and changes with every gale release; let the browser
    // revalidate rather than pin a stale copy across an upgrade.
    let cache = if path.starts_with("fonts/") {
        "public, max-age=604800"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_ref().to_owned()),
            (header::CACHE_CONTROL, cache.to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        Body::from(file.data),
    )
        .into_response()
}
