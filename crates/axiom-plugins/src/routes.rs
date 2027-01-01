//! HTTP surface of plugins.
//!
//! * `/api/plugins/<id>/api/...` — the plugin's API (builtin router, WASM `handle_http` or sidecar)
//! * `/static/plugins/<id>/...` — frontend files
//! * `/api/v1/utils/plugins/` — admin overview

use std::sync::Arc;

use axiom_core::{ApiError, AppContext};
use axiom_http::error::{ApiResult, HttpError};
use axiom_http::extract::{AuthUser, OptionalAuthUser};
use axum::Extension;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use base64::Engine;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::registry::{PluginBackend, PluginRegistry};
use crate::sidecar::{ProxyError, ProxyRequest};
use crate::wasm::CallContext;

pub fn router(registry: Arc<PluginRegistry>) -> Router<AppContext> {
    let mut r = Router::new();
    for p in registry.plugins.iter().filter(|p| p.enabled) {
        if let PluginBackend::Builtin(b) = &p.backend {
            r = r.nest(&format!("/api/plugins/{}/api", p.manifest.id), b.router());
        }
    }
    r.route("/api/plugins/{id}/api", any(plugin_api_root))
        .route("/api/plugins/{id}/api/{*rest}", any(plugin_api_path))
        .route("/static/plugins/{id}/{*path}", get(static_file))
        .route("/api/v1/utils/plugins", get(list))
        .layer(Extension(registry))
}

async fn list(
    Extension(registry): Extension<Arc<PluginRegistry>>,
    auth: AuthUser,
) -> ApiResult<axum::Json<Vec<Value>>> {
    auth.require_admin()?;
    Ok(axum::Json(registry.list_json()))
}

fn error(status: StatusCode, detail: &str) -> Response {
    (status, axum::Json(json!({"detail": detail}))).into_response()
}

#[allow(clippy::too_many_arguments)]
async fn plugin_api_root(
    Extension(registry): Extension<Arc<PluginRegistry>>,
    State(ctx): State<AppContext>,
    auth: OptionalAuthUser,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Response {
    plugin_api(
        registry,
        ctx,
        auth,
        method,
        headers,
        uri,
        id,
        String::new(),
        body,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn plugin_api_path(
    Extension(registry): Extension<Arc<PluginRegistry>>,
    State(ctx): State<AppContext>,
    auth: OptionalAuthUser,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    Path((id, rest)): Path<(Uuid, String)>,
    body: Bytes,
) -> Response {
    plugin_api(registry, ctx, auth, method, headers, uri, id, rest, body).await
}

#[allow(clippy::too_many_arguments)]
async fn plugin_api(
    registry: Arc<PluginRegistry>,
    ctx: AppContext,
    OptionalAuthUser(auth): OptionalAuthUser,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
    id: Uuid,
    rest: String,
    body: Bytes,
) -> Response {
    let Some(plugin) = registry.enabled(id) else {
        return error(StatusCode::NOT_FOUND, "Not found.");
    };
    // Plugin APIs are for logged-in users; plugins decide about finer permissions.
    let Some(auth) = auth else {
        return HttpError(ApiError::not_authenticated()).into_response();
    };
    let user = json!({
        "id": auth.user.id, "username": auth.user.username, "name": auth.user.name(),
        "is_superuser": auth.user.is_superuser, "is_admin": auth.is_admin(),
        "is_project_admin": auth.user.is_project_admin, "is_guest": auth.user.is_guest,
    });
    match &plugin.backend {
        PluginBackend::Wasm(w) => {
            let text = std::str::from_utf8(&body).ok();
            let input = json!({
                "method": method.as_str(),
                "path": format!("/{}", rest.trim_start_matches('/')),
                "query": uri.query().unwrap_or(""),
                "headers": {"content-type": headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())},
                "body": text.map(Value::from).unwrap_or_else(|| Value::from(base64::engine::general_purpose::STANDARD.encode(&body))),
                "body_base64": text.is_none(),
                "user": user,
            });
            let call = CallContext {
                cookie: headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string),
                authorization: headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string),
                csrf: axiom_http::session::cookie_value(&headers, "csrftoken"),
            };
            match w.request(input, call).await {
                Some(Ok(v)) => wasm_response(v),
                Some(Err(e)) => {
                    tracing::warn!(plugin = %plugin.manifest.name, "handle_http failed: {e}");
                    error(StatusCode::BAD_GATEWAY, "Plugin error")
                }
                None => error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "The plugin is busy. Try again in a moment.",
                ),
            }
        }
        PluginBackend::Sidecar(s) => {
            let req = ProxyRequest {
                method,
                path: rest,
                query: uri.query().map(str::to_string),
                content_type: headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string),
                body,
                user: Some(user),
            };
            match s.proxy(&ctx, req).await {
                Ok((status, ct, body)) => {
                    let mut b = Response::builder().status(status);
                    if let Some(ct) = ct {
                        b = b.header(header::CONTENT_TYPE, ct);
                    }
                    b.body(Body::from(body))
                        .unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY, "Plugin error"))
                }
                Err(ProxyError::Refused(why)) => error(StatusCode::BAD_REQUEST, why),
                Err(ProxyError::Failed(e)) => {
                    tracing::warn!(plugin = %plugin.manifest.name, "{e}");
                    error(StatusCode::BAD_GATEWAY, "Plugin unavailable")
                }
            }
        }
        _ => error(StatusCode::NOT_FOUND, "Not found."),
    }
}

/// Headers of an answer that a plugin may set.
const PLUGIN_HEADERS: [&str; 5] = [
    "content-type",
    "content-disposition",
    "content-language",
    "etag",
    "location",
];

/// `{status, headers, body, body_base64}` from a WASM plugin.
fn wasm_response(v: Value) -> Response {
    let status = match &v["status"] {
        Value::Null => Some(StatusCode::OK),
        s => s
            .as_u64()
            .and_then(|s| StatusCode::from_u16(s.try_into().ok()?).ok()),
    };
    let Some(status) = status else {
        return error(StatusCode::BAD_GATEWAY, "Plugin error");
    };
    let mut b = Response::builder().status(status);
    let mut has_ct = false;
    if let Some(h) = v["headers"].as_object() {
        for (k, val) in h {
            // All others, for example cookies and those for security, are AXIOM's.
            let lk = k.to_lowercase();
            if !PLUGIN_HEADERS.contains(&lk.as_str()) {
                continue;
            }
            if let Some(s) = val.as_str() {
                has_ct |= lk == "content-type";
                b = b.header(k.as_str(), s);
            }
        }
    }
    let body = match &v["body"] {
        Value::String(s) if v["body_base64"].as_bool().unwrap_or(false) => {
            base64::engine::general_purpose::STANDARD
                .decode(s)
                .unwrap_or_default()
        }
        Value::String(s) => s.clone().into_bytes(),
        Value::Null => Vec::new(),
        other => {
            if !has_ct {
                b = b.header(header::CONTENT_TYPE, "application/json");
                has_ct = true;
            }
            other.to_string().into_bytes()
        }
    };
    if !has_ct {
        b = b.header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
    }
    b.body(Body::from(body))
        .unwrap_or_else(|_| error(StatusCode::BAD_GATEWAY, "Plugin error"))
}

async fn static_file(
    Extension(registry): Extension<Arc<PluginRegistry>>,
    Path((id, path)): Path<(Uuid, String)>,
) -> Response {
    let Some(plugin) = registry.enabled(id) else {
        return error(StatusCode::NOT_FOUND, "Not found.");
    };
    let path = if path.is_empty() || path.ends_with('/') {
        format!("{path}index.html")
    } else {
        path
    };
    if path
        .split('/')
        .any(|seg| seg == ".." || seg.starts_with('.'))
        || path.contains('\\')
    {
        return error(StatusCode::NOT_FOUND, "Not found.");
    }
    let data: Option<Vec<u8>> = match &plugin.backend {
        PluginBackend::Builtin(b) => b
            .static_files()
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, d)| d.to_vec()),
        _ => match plugin.static_dir() {
            Some(dir) => {
                let full = dir.join(&path);
                // Resolve symlinks and make sure we stay inside the static directory.
                match (full.canonicalize(), dir.canonicalize()) {
                    (Ok(f), Ok(d)) if f.starts_with(&d) && f.is_file() => {
                        tokio::fs::read(f).await.ok()
                    }
                    _ => None,
                }
            }
            None => None,
        },
    };
    let Some(data) = data else {
        return error(StatusCode::NOT_FOUND, "Not found.");
    };
    let ct = mime_guess::from_path(&path)
        .first_or_octet_stream()
        .to_string();
    Response::builder()
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(data))
        .unwrap_or_else(|_| error(StatusCode::NOT_FOUND, "Not found."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_set_only_headers_about_their_content() {
        let res = wasm_response(json!({
            "status": 201,
            "headers": {
                "Content-Type": "text/csv", "Location": "/x", "X-Frame-Options": "ALLOWALL",
                "Referrer-Policy": "unsafe-url", "Set-Cookie": "a=b", "Cache-Control": "public",
            },
            "body": "a,b",
        }));
        assert_eq!(res.status(), StatusCode::CREATED);
        let mut names: Vec<&str> = res.headers().keys().map(|k| k.as_str()).collect();
        names.sort();
        assert_eq!(names, ["content-type", "location"]);
        // 65736 is 200 in 16 bits.
        for wrong in [json!(65736), json!(7), json!("x")] {
            let res = wasm_response(json!({"status": wrong}));
            assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
        }
        assert_eq!(wasm_response(Value::Null).status(), StatusCode::OK);
    }
}
