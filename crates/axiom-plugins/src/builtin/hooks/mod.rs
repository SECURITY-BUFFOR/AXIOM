//! hooks: domain events as signed HTTP callbacks (webhooks).
//!
//! Setting `PLUGIN_HOOKS_ENDPOINTS`: a JSON list of `{"url", "events", "secret"}`. `events`
//! takes event types (`project.created`), prefixes (`finding.*`) or `*`; an empty list means
//! every event. Each matching event is POSTed as `{"event", "timestamp", "data"}` with
//!
//! * `X-Axiom-Signature: sha256=<hex HMAC-SHA256 of the body with the endpoint's secret>`
//!   (only when a secret is set),
//! * `X-Axiom-Event` (the event type) and `X-Axiom-Delivery` (an id, the same for retries).
//!
//! Failed deliveries (no 2xx answer within 10 s) are retried after 2, 10 and 30 seconds. Live
//! edits (`data.live`) are sent at most every 30 seconds per endpoint and object. The last
//! deliveries are kept in the plugin's key-value store and shown on the administration page
//! "Webhooks". Former name: `webhooks` (setting `PLUGIN_WEBHOOKS_WEBHOOKS`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axiom_config::Source;
use axiom_core::events::Event;
use axiom_core::{ApiError, AppContext};
use axiom_fields::FieldType;
use axiom_http::error::ApiResult;
use axiom_http::extract::AuthUser;
use axum::Extension;
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

use super::common;
use crate::kv;
use crate::manifest::Manifest;
use crate::registry::{BoxFuture, BuiltinPlugin, setting_with_legacy};

pub const ID: &str = "1dcc3b0e-f3f4-474c-88ff-63f3a2ee839d";
pub const NAME: &str = "hooks";

pub const ENDPOINTS: &str = "PLUGIN_HOOKS_ENDPOINTS";
const LEGACY_ENDPOINTS: &str = "PLUGIN_WEBHOOKS_WEBHOOKS";
/// Waits before the second, third and fourth attempt.
const RETRY_DELAYS: [u64; 3] = [2, 10, 30];
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
const LIVE_INTERVAL: Duration = Duration::from_secs(30);
const LOG_PREFIX: &str = "delivery:";
const LOG_KEEP: i64 = 200;

/// One configured receiver.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Endpoint {
    pub url: String,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub secret: String,
}

impl Endpoint {
    pub fn wants(&self, event: &str) -> bool {
        self.events.is_empty()
            || self.events.iter().any(|p| {
                p == "*"
                    || p == event
                    || p.strip_suffix('*')
                        .is_some_and(|pre| event.starts_with(pre))
            })
    }
}

/// `sha256=<hex HMAC-SHA256(secret, body)>`.
pub fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={hex}")
}

/// The request body for an event.
pub fn payload(event: &Event) -> Value {
    json!({
        "event": event.kind,
        "timestamp": event.timestamp,
        "data": {
            "project_id": event.project_id,
            "object_id": event.object_id,
            "user_id": event.user_id,
            "details": event.data,
        },
    })
}

/// The configured endpoints and where they come from (`legacy`: the former setting).
fn configured(ctx: &AppContext) -> (Vec<Endpoint>, &'static str) {
    let source = match ctx.config.source(ENDPOINTS) {
        Some(Source::Environment) => "environment",
        Some(Source::Database) => "database",
        _ if ctx
            .config
            .source(LEGACY_ENDPOINTS)
            .is_some_and(|s| s != Source::Default) =>
        {
            "legacy"
        }
        _ => "default",
    };
    let raw = setting_with_legacy(ctx, ENDPOINTS, LEGACY_ENDPOINTS);
    let value = match raw {
        Value::String(s) if s.trim().is_empty() => return (Vec::new(), source),
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    };
    match serde_json::from_value::<Vec<Endpoint>>(value) {
        Ok(list) => (
            list.into_iter()
                .filter(|e| e.url.starts_with("http://") || e.url.starts_with("https://"))
                .collect(),
            source,
        ),
        Err(e) => {
            tracing::warn!(
                plugin = NAME,
                "{ENDPOINTS} is not a valid endpoint list: {e}"
            );
            (Vec::new(), source)
        }
    }
}

/// Endpoint URL, event type and object of a live edit.
type LiveKey = (String, String, String);

#[derive(Clone)]
pub struct Hooks {
    client: reqwest::Client,
    /// Last live-edit delivery per (endpoint, event type, object).
    live: Arc<Mutex<HashMap<LiveKey, Instant>>>,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("http client"),
            live: Default::default(),
        }
    }
}

impl Hooks {
    /// Live edits: at most one delivery per endpoint and object every [`LIVE_INTERVAL`].
    fn live_allowed(&self, url: &str, event: &Event) -> bool {
        if event.data.get("live").and_then(Value::as_bool) != Some(true) {
            return true;
        }
        let key = (
            url.to_string(),
            event.kind.clone(),
            event.object_id.clone().unwrap_or_default(),
        );
        let mut map = self.live.lock().expect("live map");
        let now = Instant::now();
        if map
            .get(&key)
            .is_some_and(|t| now.duration_since(*t) < LIVE_INTERVAL)
        {
            return false;
        }
        map.retain(|_, t| now.duration_since(*t) < LIVE_INTERVAL);
        map.insert(key, now);
        true
    }

    /// Sends `body` to `endpoint` with retries, recording each attempt in the delivery log.
    async fn deliver(&self, ctx: AppContext, endpoint: Endpoint, event: String, body: Vec<u8>) {
        let delivery = Uuid::new_v4();
        let started = chrono::Utc::now();
        let log_key = format!(
            "{LOG_PREFIX}{:020}:{delivery}",
            started.timestamp_micros().max(0)
        );
        let plugin = common::uuid(ID);
        let mut entry = json!({
            "id": delivery, "event": event, "url": endpoint.url, "created": started,
            "status": "pending", "attempts": 0, "response_status": null, "error": null,
        });
        for attempt in 0..=RETRY_DELAYS.len() {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(RETRY_DELAYS[attempt - 1])).await;
            }
            let mut req = self
                .client
                .post(&endpoint.url)
                .timeout(ATTEMPT_TIMEOUT)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header("x-axiom-event", &event)
                .header("x-axiom-delivery", delivery.to_string())
                .body(body.clone());
            if !endpoint.secret.is_empty() {
                req = req.header("x-axiom-signature", signature(&endpoint.secret, &body));
            }
            let result = req.send().await;
            entry["attempts"] = json!(attempt + 1);
            entry["updated"] = json!(chrono::Utc::now());
            let done = match result {
                Ok(res) if res.status().is_success() => {
                    entry["status"] = json!("delivered");
                    entry["response_status"] = json!(res.status().as_u16());
                    entry["error"] = Value::Null;
                    true
                }
                Ok(res) => {
                    entry["response_status"] = json!(res.status().as_u16());
                    entry["error"] = json!(format!("HTTP {}", res.status()));
                    false
                }
                Err(e) => {
                    entry["response_status"] = Value::Null;
                    entry["error"] = json!(if e.is_timeout() {
                        "timed out".to_string()
                    } else {
                        e.to_string()
                    });
                    false
                }
            };
            let last = attempt == RETRY_DELAYS.len();
            if !done {
                entry["status"] = json!(if last { "failed" } else { "retrying" });
            }
            if let Err(e) = kv::set(&ctx, plugin, &log_key, &entry).await {
                tracing::warn!(plugin = NAME, "delivery log: {}", e.message());
            }
            if done || last {
                if !done {
                    tracing::warn!(plugin = NAME, url = %endpoint.url, "webhook delivery failed: {}", entry["error"]);
                }
                break;
            }
        }
        let _ = kv::trim(&ctx, plugin, LOG_PREFIX, LOG_KEEP).await;
    }

    /// Queues deliveries of `event` to every endpoint that wants it; returns how many.
    fn dispatch(&self, ctx: &AppContext, event: &Event, all: bool) -> usize {
        let (endpoints, _) = configured(ctx);
        let body = payload(event).to_string().into_bytes();
        let mut n = 0;
        for endpoint in endpoints {
            if !all && (!endpoint.wants(&event.kind) || !self.live_allowed(&endpoint.url, event)) {
                continue;
            }
            n += 1;
            let this = self.clone();
            let (ctx, body, kind) = (ctx.clone(), body.clone(), event.kind.clone());
            tokio::spawn(async move { this.deliver(ctx, endpoint, kind, body).await });
        }
        n
    }
}

/// `GET …/deliveries`: the delivery log, newest first (administrators).
async fn deliveries(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let mut list: Vec<Value> = kv::list(&ctx, common::uuid(ID), LOG_PREFIX)
        .await?
        .into_iter()
        .map(|e| e["value"].clone())
        .collect();
    list.reverse();
    Ok(Json(json!(list)))
}

/// `GET …/endpoints`: the endpoints in effect and where they come from (administrators).
async fn endpoints(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let (list, source) = configured(&ctx);
    Ok(Json(json!({
        "setting": ENDPOINTS,
        "source": source,
        "read_only": source == "environment",
        "endpoints": list,
    })))
}

/// `POST …/test`: sends a `ping` event to every endpoint (administrators).
async fn test(
    State(ctx): State<AppContext>,
    Extension(hooks): Extension<Hooks>,
    auth: AuthUser,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let event = Event {
        kind: "ping".into(),
        project_id: None,
        object_id: None,
        user_id: Some(auth.user.id),
        timestamp: chrono::Utc::now(),
        data: json!({"message": "Test delivery from AXIOM"}),
    };
    let sent = hooks.dispatch(&ctx, &event, true);
    if sent == 0 {
        return Err(ApiError::bad_request("No webhook endpoints are configured.").into());
    }
    Ok(Json(json!({"sent": sent})))
}

impl BuiltinPlugin for Hooks {
    fn manifest(&self) -> Manifest {
        let mut endpoints = common::setting(
            ENDPOINTS,
            FieldType::Json,
            "Webhook endpoints",
            json!("[]"),
            "Receivers of event callbacks: a JSON list of objects with url, events (event types such as project.created, prefixes such as finding.* or *; empty for all) and secret (key of the X-Axiom-Signature HMAC).",
        );
        endpoints.schema = Some(json!({
            "type": "array",
            "items": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": {"type": "string", "pattern": "^https?://"},
                    "events": {"type": "array", "items": {"type": "string"}},
                    "secret": {"type": "string"},
                },
            },
        }));
        common::manifest(
            ID,
            NAME,
            "Sends project, finding and section events to HTTP endpoints, signed with HMAC",
            vec![
                endpoints,
                common::legacy_setting(LEGACY_ENDPOINTS, FieldType::Json, ENDPOINTS),
            ],
            &["*"],
            true,
        )
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["webhooks"]
    }

    fn router(&self) -> Router<AppContext> {
        Router::new()
            .route("/deliveries", get(deliveries))
            .route("/endpoints", get(endpoints))
            .route("/test", post(test))
            .layer(Extension(self.clone()))
    }

    fn on_event(&self, ctx: AppContext, event: Event) -> BoxFuture {
        let this = self.clone();
        Box::pin(async move {
            this.dispatch(&ctx, &event, false);
        })
    }

    fn static_files(&self) -> &'static [(&'static str, &'static [u8])] {
        &[
            ("plugin.js", include_bytes!("static/plugin.js")),
            ("index.html", include_bytes!("static/index.html")),
            ("index.js", include_bytes!("static/index.js")),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_and_signature() {
        let e = Endpoint {
            url: "https://x".into(),
            events: vec!["finding.*".into(), "project.created".into()],
            secret: String::new(),
        };
        assert!(e.wants("finding.updated") && e.wants("project.created"));
        assert!(!e.wants("project.deleted"));
        assert!(Endpoint::default().wants("anything"));
        // RFC 4231 test case 2.
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
