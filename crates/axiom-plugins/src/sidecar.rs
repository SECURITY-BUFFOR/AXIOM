//! Sidecar plugins: separate HTTP services in any language.
//!
//! Requests to `/api/plugins/<id>/api/<path>` are forwarded to `<url>/<path>` with the caller's
//! identity in signed headers; events are POSTed to `<url>/events`. Signatures are
//! `hex(HMAC-SHA256(secret, timestamp \n request_id \n method \n path \n user))` where `user` is
//! the `X-Axiom-User` header value (base64 JSON, empty for events). The secret is derived from
//! `SECRET_KEY` and the plugin id (`axiom plugin secret <name>` prints it); sidecars must reject
//! requests with a wrong signature or a timestamp older than a few minutes.

use std::time::Duration;

use axiom_core::AppContext;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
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

    fn headers(
        &self,
        ctx: &AppContext,
        method: &str,
        path: &str,
        user: &str,
    ) -> Vec<(&'static str, String)> {
        let ts = chrono::Utc::now().timestamp().to_string();
        let rid = Uuid::new_v4().to_string();
        let sig = sign(&secret(ctx, self.id), &ts, &rid, method, path, user);
        vec![
            ("x-axiom-plugin", self.id.to_string()),
            ("x-axiom-timestamp", ts),
            ("x-axiom-request-id", rid),
            ("x-axiom-user", user.to_string()),
            ("x-axiom-signature", sig),
        ]
    }

    /// Forward a request; returns status, content type and body.
    pub async fn proxy(
        &self,
        ctx: &AppContext,
        r: ProxyRequest,
    ) -> Result<(u16, Option<String>, bytes::Bytes), String> {
        let user = r
            .user
            .map(|u| base64::engine::general_purpose::STANDARD.encode(u.to_string()))
            .unwrap_or_default();
        let path = format!("/{}", r.path.trim_start_matches('/'));
        let mut url = format!("{}{path}", self.url);
        if let Some(q) = r.query.filter(|q| !q.is_empty()) {
            url = format!("{url}?{q}");
        }
        let method =
            reqwest::Method::from_bytes(r.method.as_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut req = self
            .client
            .request(method, &url)
            .timeout(self.timeout)
            .body(r.body);
        for (k, v) in self.headers(ctx, r.method.as_str(), &path, &user) {
            req = req.header(k, v);
        }
        if let Some(ct) = r.content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        let res = req
            .send()
            .await
            .map_err(|e| format!("sidecar unreachable: {e}"))?;
        let status = res.status().as_u16();
        let ct = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = res.bytes().await.map_err(|e| e.to_string())?;
        Ok((status, ct, body))
    }

    pub async fn send_event(&self, ctx: &AppContext, event: &Value) {
        let mut req = self
            .client
            .post(format!("{}/events", self.url))
            .timeout(self.timeout)
            .json(&json!({"event": event}));
        for (k, v) in self.headers(ctx, "POST", "/events", "") {
            req = req.header(k, v);
        }
        if let Err(e) = req.send().await.and_then(|r| r.error_for_status()) {
            tracing::warn!(plugin = %self.id, "event delivery failed: {e}");
        }
    }
}
