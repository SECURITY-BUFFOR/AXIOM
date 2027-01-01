//! Security headers: CSP with a per-request nonce, Permissions-Policy, framing, referrer, caching.

use axiom_core::AppContext;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;

/// Per-request CSP nonce; the SPA index handler injects it into `<script>` tags.
#[derive(Clone, Debug)]
pub struct CspNonce(pub String);

const PERMISSIONS_POLICY: &str = "publickey-credentials-get=(self), clipboard-write=(self), accelerometer=(), autoplay=(), camera=(), cross-origin-isolated=(), display-capture=(), encrypted-media=(), fullscreen=(), geolocation=(), gyroscope=(), keyboard-map=(), magnetometer=(), microphone=(), midi=(), payment=(), picture-in-picture=(), screen-wake-lock=(), sync-xhr=(), usb=(), unload=(), xr-spatial-tracking=(), clipboard-read=(), gamepad=()";

pub async fn security_headers_middleware(
    State(ctx): State<AppContext>,
    mut req: Request,
    next: Next,
) -> Response {
    let nonce =
        base64::engine::general_purpose::STANDARD.encode(axiom_crypto::hash::random_bytes(16));
    req.extensions_mut().insert(CspNonce(nonce.clone()));
    let path = req.uri().path().to_string();
    let mut res = next.run(req).await;
    // What a browser hears about a file that did not change replaces what it knew before.
    let success = res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED;
    let h = res.headers_mut();

    let csp = format!(
        "default-src 'none'; img-src 'self' data:; font-src 'self' data:; worker-src 'self'; connect-src 'self' data:; frame-ancestors 'self'; form-action 'self'; frame-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'nonce-{nonce}'"
    );
    set_if_absent(h, header::CONTENT_SECURITY_POLICY, &csp);
    set_if_absent(h, header::X_FRAME_OPTIONS, "SAMEORIGIN");
    set_if_absent(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set_if_absent(h, header::REFERRER_POLICY, "same-origin");
    set_if_absent(
        h,
        header::HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );
    set_if_absent(
        h,
        header::HeaderName::from_static("permissions-policy"),
        PERMISSIONS_POLICY,
    );
    if ctx.settings.secure_cookies {
        // Without includeSubDomains: other services may answer below this name without TLS.
        set_if_absent(h, header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }

    if !h.contains_key(header::CACHE_CONTROL) {
        let value = if path.starts_with("/static/") && success && !ctx.settings.debug {
            if path.contains("/assets/") && !path.ends_with(".html") && !path.ends_with(".json") {
                "public, max-age=604800, immutable"
            } else {
                "public, max-age=60"
            }
        } else {
            "max-age=0, no-cache, no-store, must-revalidate, private"
        };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    res
}

fn set_if_absent(h: &mut header::HeaderMap, name: header::HeaderName, value: &str) {
    if !h.contains_key(&name)
        && let Ok(v) = HeaderValue::from_str(value)
    {
        h.insert(name, v);
    }
}
