//! Sidecar plugins: separate HTTP services in any language.
//!
//! Requests to `/api/plugins/<id>/api/<path>` are forwarded to `<url>/<path>` with the caller's
//! identity in signed headers; events are POSTed to `<url>/events`, which users cannot reach.
//! `X-Axiom-Signature-V2` is [`sign_v2`]: it covers the whole request. `X-Axiom-Signature` is
//! [`sign`], without query and body, for sidecars written before. The secret is derived from
//! `SECRET_KEY` and the plugin id (`axiom plugin secret <name>` prints it); sidecars must reject
//! requests with a wrong signature or a timestamp older than a few minutes.

use std::time::Duration;

use axiom_core::AppContext;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub struct SidecarPlugin {
    pub id: Uuid,
    pub url: String,
    pub timeout: Duration,
    client: reqwest::Client,
}

/// Shared secret between AXIOM and one sidecar.
pub fn secret(ctx: &AppContext, plugin_id: Uuid) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(ctx.settings.secret_key.as_bytes()).expect("any key length");
    mac.update(format!("axiom-plugin-secret|{plugin_id}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The first signature: `hex(HMAC-SHA256(secret, timestamp \n request_id \n method \n path \n
/// user))`. `user` is the `X-Axiom-User` header value (base64 JSON, empty for events).
pub fn sign(
    secret: &str,
    timestamp: &str,
    request_id: &str,
    method: &str,
    path: &str,
    user: &str,
) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{timestamp}\n{request_id}\n{method}\n{path}\n{user}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// The parts of a request that both signatures or only the second one cover.
struct Signed<'a> {
    method: &'a str,
    /// Percent-decoded, starting with `/`, without the path of the sidecar's own URL.
    path: &'a str,
    /// As sent, without `?`; empty when there is none.
    query: &'a str,
    body: &'a [u8],
    user: &'a str,
}

/// `hex(HMAC-SHA256(secret, "v2" \n timestamp \n request_id \n method \n path \n query \n
/// hex(SHA-256(body)) \n user))`.
fn sign_v2(secret: &str, timestamp: &str, request_id: &str, r: &Signed) -> String {
    let body = hex(&Sha256::digest(r.body));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(
        [
            "v2", timestamp, request_id, r.method, r.path, r.query, &body, r.user,
        ]
        .join("\n")
        .as_bytes(),
    );
    hex(&mac.finalize().into_bytes())
}

/// Why a request did not get an answer from the sidecar.
#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    /// The path is not one that users may call.
    #[error("{0}")]
    Refused(&'static str),
    #[error("{0}")]
    Failed(String),
}

/// Checks the (percent-decoded) path of a user's request. HTTP clients and servers resolve or
/// rewrite some paths, so the sidecar could act on another path than the signed one.
fn check_path(path: &str) -> Result<(), ProxyError> {
    if path.chars().any(|c| c.is_control() || c == '\\')
        || path.split('/').any(|s| s == "." || s == "..")
    {
        return Err(ProxyError::Refused("Invalid path."));
    }
    // Many servers ignore case and extra slashes.
    if path.trim_matches('/').eq_ignore_ascii_case("events") {
        return Err(ProxyError::Refused("This path is reserved for events."));
    }
    Ok(())
}

pub struct ProxyRequest {
    pub method: http::Method,
    pub path: String,
    pub query: Option<String>,
    pub content_type: Option<String>,
    pub body: bytes::Bytes,
    pub user: Option<Value>,
}

impl SidecarPlugin {
    pub fn new(id: Uuid, url: &str, timeout_ms: Option<u64>) -> Self {
        Self {
            id,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_millis(timeout_ms.unwrap_or(30_000)),
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("http client"),
        }
    }

    fn headers(&self, ctx: &AppContext, r: &Signed) -> Vec<(&'static str, String)> {
        let ts = chrono::Utc::now().timestamp().to_string();
        let rid = Uuid::new_v4().to_string();
        let secret = secret(ctx, self.id);
        let sig = sign(&secret, &ts, &rid, r.method, r.path, r.user);
        let sig_v2 = sign_v2(&secret, &ts, &rid, r);
        vec![
            ("x-axiom-plugin", self.id.to_string()),
            ("x-axiom-timestamp", ts),
            ("x-axiom-request-id", rid),
            ("x-axiom-user", r.user.to_string()),
            ("x-axiom-signature", sig),
            ("x-axiom-signature-v2", sig_v2),
        ]
    }

    /// Forward a request; returns status, content type and body.
    pub async fn proxy(
        &self,
        ctx: &AppContext,
        r: ProxyRequest,
    ) -> Result<(u16, Option<String>, bytes::Bytes), ProxyError> {
        let failed = ProxyError::Failed;
        let user = r
            .user
            .map(|u| base64::engine::general_purpose::STANDARD.encode(u.to_string()))
            .unwrap_or_default();
        let path = format!("/{}", r.path.trim_start_matches('/'));
        check_path(&path)?;
        let mut url = reqwest::Url::parse(&self.url)
            .map_err(|e| failed(format!("invalid sidecar url: {e}")))?;
        // Every segment is encoded, so `?`, `#` and `%` stay part of the path.
        url.path_segments_mut()
            .map_err(|()| failed("invalid sidecar url".into()))?
            .pop_if_empty()
            .extend(path[1..].split('/'));
        url.set_query(r.query.as_deref().filter(|q| !q.is_empty()));
        let method = reqwest::Method::from_bytes(r.method.as_str().as_bytes())
            .map_err(|e| failed(e.to_string()))?;
        let headers = self.headers(
            ctx,
            &Signed {
                method: r.method.as_str(),
                path: &path,
                query: url.query().unwrap_or(""),
                body: &r.body,
                user: &user,
            },
        );
        let mut req = self
            .client
            .request(method, url)
            .timeout(self.timeout)
            .body(r.body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        if let Some(ct) = r.content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        let res = req
            .send()
            .await
            .map_err(|e| failed(format!("sidecar unreachable: {e}")))?;
        let status = res.status().as_u16();
        let ct = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = res.bytes().await.map_err(|e| failed(e.to_string()))?;
        Ok((status, ct, body))
    }

    pub async fn send_event(&self, ctx: &AppContext, event: &Value) {
        let body = json!({"event": event}).to_string();
        let headers = self.headers(
            ctx,
            &Signed {
                method: "POST",
                path: "/events",
                query: "",
                body: body.as_bytes(),
                user: "",
            },
        );
        let mut req = self
            .client
            .post(format!("{}/events", self.url))
            .timeout(self.timeout)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        if let Err(e) = req.send().await.and_then(|r| r.error_for_status()) {
            tracing::warn!(plugin = %self.id, "event delivery failed: {e}");
        }
    }
}
