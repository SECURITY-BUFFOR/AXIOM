//! CSRF protection with the reference platform's rule: only requests browsers can send
//! cross-origin without a preflight (form-encoded, multipart, text/plain or no content type)
//! must carry a token. JSON requests are exempt because CORS is never enabled.
//! Double-submit cookie `csrftoken` + header `X-CSRFToken`; `Origin` must match an allowed host
//! when `ALLOWED_HOSTS` is not a wildcard.

use axiom_core::{ApiError, AppContext};
use axum::extract::{Request, State};
use axum::http::{Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use cookie::{Cookie, SameSite};

use crate::error::HttpError;
use crate::session::{cookie_value, set_cookie};

pub const CSRF_COOKIE: &str = "csrftoken";
pub const CSRF_HEADER: &str = "x-csrftoken";

/// Same scheme test as the authentication extractor (case-insensitive `Bearer`).
fn is_bearer(headers: &http::HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_whitespace().next())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
}

fn needs_check(req: &Request) -> bool {
    // API-token requests (`Authorization: Bearer …`) are authenticated by the token alone, never
    // by the session cookie, and browsers never add that header by themselves: a cross-site form
    // cannot set it, and a script on another site cannot send it without CORS, which is never
    // enabled. Other schemes stay checked: browsers do attach `Basic` credentials on their own
    // (an instance behind a password-protected proxy), and those requests use the session.
    if is_bearer(req.headers()) {
        return false;
    }
    if !matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return false;
    }
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        ct.as_str(),
        "" | "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
    ) && *req.method() == Method::POST
}

fn origin_allowed(ctx: &AppContext, req: &Request) -> bool {
    origin_header_allowed(ctx, req.headers())
}

/// Same-origin check on the `Origin` header (absent header passes; browsers always send it on
/// cross-origin requests and websocket handshakes).
pub fn origin_header_allowed(ctx: &AppContext, headers: &http::HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    if origin == "null" {
        return false;
    }
    if ctx.settings.allowed_hosts_wildcard() {
        // Same-origin check against the Host header.
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        return origin
            .split("://")
            .nth(1)
            .is_some_and(|h| h.eq_ignore_ascii_case(host));
    }
    origin
        .split("://")
        .nth(1)
        .is_some_and(|h| ctx.settings.host_allowed(h))
}

pub async fn csrf_middleware(State(ctx): State<AppContext>, req: Request, next: Next) -> Response {
    let cookie = cookie_value(req.headers(), CSRF_COOKIE);
    if needs_check(&req) {
        if !origin_allowed(&ctx, &req) {
            return HttpError(ApiError::permission_denied(
                "CSRF Failed: Origin checking failed.",
            ))
            .into_response();
        }
        let header_token = req
            .headers()
            .get(CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let ok = match (&cookie, &header_token) {
            (Some(c), Some(h)) => {
                !c.is_empty() && axiom_crypto::hash::constant_time_eq(c.as_bytes(), h.as_bytes())
            }
            _ => false,
        };
        if !ok {
            return HttpError(ApiError::permission_denied(
                "CSRF Failed: CSRF token missing or incorrect.",
            ))
            .into_response();
        }
    }
    let mut response = next.run(req).await;
    if cookie.is_none() {
        let token = axiom_crypto::hash::random_string(64, axiom_crypto::hash::ALPHANUMERIC);
        let c = Cookie::build((CSRF_COOKIE, token))
            .path("/")
            .same_site(SameSite::Strict)
            .secure(ctx.settings.secure_cookies)
            .max_age(cookie::time::Duration::days(365));
        set_cookie(&mut response, c.build());
    }
    response
}
