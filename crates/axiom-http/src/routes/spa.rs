//! The web interface: built files under `/static/`, `index.html` for every other page path
//! (with the request's CSP nonce added to its scripts), and JSON errors for unknown API paths.

use axiom_core::{ApiError, AppContext};
use axum::Extension;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::response::{Html, IntoResponse, Response};

use crate::error::HttpError;
use crate::headers::CspNonce;

/// Page shown when the web interface has not been built.
const NOT_BUILT: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>AXIOM</title></head>\
<body><h1>AXIOM</h1><p>The web interface is not built. Run <code>npm ci &amp;&amp; npm run build</code> in <code>web/</code> \
or set FRONTEND_DIR. The API is available under <a href=\"/api/public/utils/swagger-ui/\">/api/</a>.</p></body></html>";

fn with_nonce(html: &str, nonce: &str) -> String {
    html.replace("<script", &format!("<script nonce=\"{nonce}\""))
}

/// Fallback for paths without a route.
pub async fn fallback(
    State(ctx): State<AppContext>,
    nonce: Option<Extension<CspNonce>>,
    req: Request,
) -> Response {
    let path = req.uri().path();
    if path.starts_with("/api/") || path == "/api" || path.starts_with("/static/") {
        return HttpError(ApiError::not_found()).into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return HttpError(ApiError::method_not_allowed()).into_response();
    }
    let index = ctx.settings.frontend_dir.join("index.html");
    let html = tokio::fs::read_to_string(&index)
        .await
        .unwrap_or_else(|_| NOT_BUILT.to_string());
    let nonce = nonce.map(|n| n.0.0).unwrap_or_default();
    let mut res = Html(with_nonce(&html, &nonce)).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    res
}

/// `405` with the API error body (axum's default has an empty body).
pub async fn method_not_allowed() -> Response {
    HttpError(ApiError::method_not_allowed()).into_response()
}
