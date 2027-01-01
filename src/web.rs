//! The built interface (run `npm run build` in web/ first), and the headers and
//! checks that apply to every request.
use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "web/dist"]
pub struct Files;

async fn file(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        path => path,
    };
    match Files::get(path) {
        Some(file) => (
            [(header::CONTENT_TYPE, file.metadata.mimetype().to_owned())],
            file.data,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Whether a request may change data: it must not come from another website open
/// in the same browser.
fn same_origin(method: &Method, headers: &HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    let text = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    if let Some(site) = text("sec-fetch-site") {
        return site == "same-origin" || site == "none";
    }
    match text("origin") {
        // Not a browser.
        None => true,
        Some(origin) => origin.split_once("://").map(|(_, host)| host) == text("host"),
    }
}

async fn guard(request: Request, next: Next) -> Response {
    // Your files may be anything: nothing in them runs as part of this site.
    let path = request.uri().path();
    // A picture from a chat never changes, so the browser may keep it.
    let picture = path.starts_with("/api/inbox/media/");
    let file = picture
        || path.starts_with("/dav")
        || path == "/api/files/raw"
        || (path.starts_with("/api/workspace/") && path.ends_with("/file"));
    // These have their content's hash in their name.
    let asset = path.starts_with("/assets/");
    let mut response = if same_origin(request.method(), request.headers()) {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "cross-origin request refused").into_response()
    };
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            // The terminal styles its own cells; scripts stay ours alone.
            if file {
                "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'"
            } else {
                "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'"
            },
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CACHE_CONTROL,
            match response.status().is_success() {
                true if picture => "private, max-age=86400",
                true if asset => "public, max-age=31536000, immutable",
                _ => "no-cache",
            },
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

pub fn wrap(api: Router) -> Router {
    api.fallback(file).layer(from_fn(guard))
}
