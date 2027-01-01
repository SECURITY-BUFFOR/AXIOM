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
//! Failed deliveries (no 2xx answer within 10 s) are retried after 2, 10 and 30 seconds. Each
//! endpoint has a queue, which sends one delivery after the other in the order of the events, and
//! which is stored, so that a restart loses nothing. The last deliveries are kept in the plugin's
//! key-value store and shown on the administration page "Webhooks", without the path of the
//! address: for many receivers it is the password. Former name: `webhooks` (setting `PLUGIN_WEBHOOKS_WEBHOOKS`).

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

use super::common;
use crate::RETRY_DELAYS;
use crate::kv;
use crate::manifest::Manifest;
use crate::registry::{BoxFuture, BuiltinPlugin, setting_with_legacy};

pub const ID: &str = "1dcc3b0e-f3f4-474c-88ff-63f3a2ee839d";
pub const NAME: &str = "hooks";

pub const ENDPOINTS: &str = "PLUGIN_HOOKS_ENDPOINTS";
const LEGACY_ENDPOINTS: &str = "PLUGIN_WEBHOOKS_WEBHOOKS";
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
/// Most deliveries that wait for one endpoint.
const QUEUE: usize = 10_000;
const WAITING_PREFIX: &str = "waiting:";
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

    /// Names the endpoint in the database, where its address does not belong.
    fn key(&self) -> String {
        let digest = Sha256::digest(self.url.as_bytes());
        digest[..16].iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Scheme and host of an address. Its path is often a password, as is everything behind it.
fn host(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(url) => url.origin().ascii_serialization(),
        Err(_) => "invalid address".into(),
    }
}

/// What went wrong with a request, without its address.
fn reason(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out".into();
    }
    let e = e.without_url();
    let mut cause: &dyn Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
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

/// An event on its way to an endpoint, stored until it has arrived or was given up.
#[derive(Clone, Serialize, Deserialize)]
struct Delivery {
    id: Uuid,
    /// When the event came, in microseconds; no two have the same.
    at: i64,
    /// [`Endpoint::key`].
    endpoint: String,
    host: String,
    event: String,
    body: String,
    attempts: usize,
}

impl Delivery {
    fn key(&self, prefix: &str) -> String {
        format!("{prefix}{:020}:{}", self.at, self.id)
    }

    fn log_entry(&self, status: &str, answer: Option<u16>, error: Option<String>) -> Value {
        json!({
            "id": self.id, "event": self.event, "url": self.host,
            "created": chrono::DateTime::from_timestamp_micros(self.at),
            "updated": chrono::Utc::now(), "status": status, "attempts": self.attempts,
            "response_status": answer, "error": error,
        })
    }

    async fn log(&self, ctx: &AppContext, entry: Value) {
        if let Err(e) = kv::set(ctx, common::uuid(ID), &self.key(LOG_PREFIX), &entry).await {
            tracing::warn!(plugin = NAME, "delivery log: {}", e.message());
        }
    }

    /// Stores that this one still waits, or (`done`) that it does not.
    async fn store(&self, ctx: &AppContext, done: bool) {
        let (plugin, key) = (common::uuid(ID), self.key(WAITING_PREFIX));
        let stored = match done {
            true => kv::delete(ctx, plugin, &key).await,
            false => kv::set(ctx, plugin, &key, &json!(self)).await,
        };
        if let Err(e) = stored {
            tracing::warn!(plugin = NAME, "waiting deliveries: {}", e.message());
        }
    }

    async fn give_up(&self, ctx: &AppContext, answer: Option<u16>, why: String) {
        tracing::warn!(plugin = NAME, url = %self.host, "webhook delivery failed: {why}");
        self.log(ctx, self.log_entry("failed", answer, Some(why)))
            .await;
        self.store(ctx, true).await;
    }
}

#[derive(Clone)]
pub struct Hooks {
    client: reqwest::Client,
    /// The queue of each endpoint, by its key.
    queues: Arc<Mutex<HashMap<String, mpsc::Sender<Delivery>>>>,
    /// Time of the last delivery.
    last: Arc<Mutex<i64>>,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("http client"),
            queues: Default::default(),
            last: Default::default(),
        }
    }
}

impl Hooks {
    /// The current time, later than all before.
    fn now(&self) -> i64 {
        let mut last = self.last.lock().expect("clock");
        *last = chrono::Utc::now().timestamp_micros().max(*last + 1);
        *last
    }

    /// Queues deliveries of `event` to every endpoint that wants it; returns how many.
    async fn dispatch(&self, ctx: &AppContext, event: &Event, all: bool) -> usize {
        let body = payload(event).to_string();
        let (mut endpoints, _) = configured(ctx);
        endpoints.retain(|e| all || e.wants(&event.kind));
        for endpoint in &endpoints {
            let delivery = Delivery {
                id: Uuid::new_v4(),
                at: self.now(),
                endpoint: endpoint.key(),
                host: host(&endpoint.url),
                event: event.kind.clone(),
                body: body.clone(),
                attempts: 0,
            };
            delivery.store(ctx, false).await;
            self.queue(ctx, delivery).await;
        }
        endpoints.len()
    }

    async fn queue(&self, ctx: &AppContext, delivery: Delivery) {
        let queue = {
            let mut queues = self.queues.lock().expect("queues");
            let queue = queues.entry(delivery.endpoint.clone()).or_insert_with(|| {
                let (queue, waiting) = mpsc::channel(QUEUE);
                tokio::spawn(self.clone().work(ctx.clone(), waiting));
                queue
            });
            queue.clone()
        };
        if let Err(e) = queue.try_send(delivery) {
            let why = "Too many deliveries wait for this endpoint.";
            e.into_inner().give_up(ctx, None, why.into()).await;
        }
    }

    /// Sends the deliveries to one endpoint, always the one that is due first.
    async fn work(self, ctx: AppContext, mut waiting: mpsc::Receiver<Delivery>) {
        let mut due: BTreeMap<(Instant, i64), Delivery> = BTreeMap::new();
        let mut done = 0u64;
        loop {
            let next = due.keys().next().map(|(at, _)| *at);
            tokio::select! {
                biased;
                delivery = waiting.recv(), if due.len() < QUEUE => match delivery {
                    Some(d) => drop(due.insert((Instant::now(), d.at), d)),
                    None => return,
                },
                () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                    let Some((_, mut delivery)) = due.pop_first() else { continue };
                    if let Some(wait) = self.attempt(&ctx, &mut delivery).await {
                        due.insert((Instant::now() + wait, delivery.at), delivery);
                    }
                    done += 1;
                    if due.is_empty() || done.is_multiple_of(100) {
                        let _ = kv::trim(&ctx, common::uuid(ID), LOG_PREFIX, LOG_KEEP).await;
                    }
                }
            }
        }
    }

    /// Sends a delivery once; returns how long to wait for the next attempt when it needs one.
    async fn attempt(&self, ctx: &AppContext, delivery: &mut Delivery) -> Option<Duration> {
        let (endpoints, _) = configured(ctx);
        let Some(endpoint) = endpoints.iter().find(|e| e.key() == delivery.endpoint) else {
            let why = "The endpoint is no longer in the settings.";
            delivery.give_up(ctx, None, why.into()).await;
            return None;
        };
        let mut req = self
            .client
            .post(&endpoint.url)
            .timeout(ATTEMPT_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("x-axiom-event", &delivery.event)
            .header("x-axiom-delivery", delivery.id.to_string())
            .body(delivery.body.clone());
        if !endpoint.secret.is_empty() {
            let signature = signature(&endpoint.secret, delivery.body.as_bytes());
            req = req.header("x-axiom-signature", signature);
        }
        let result = req.send().await;
        delivery.attempts += 1;
        let (answer, why) = match result {
            Ok(res) if res.status().is_success() => {
                let answer = Some(res.status().as_u16());
                let entry = delivery.log_entry("delivered", answer, None);
                delivery.log(ctx, entry).await;
                delivery.store(ctx, true).await;
                return None;
            }
            Ok(res) => (
                Some(res.status().as_u16()),
                format!("HTTP {}", res.status()),
            ),
            Err(e) => (None, reason(e)),
        };
        let Some(wait) = RETRY_DELAYS.get(delivery.attempts - 1) else {
            delivery.give_up(ctx, answer, why).await;
            return None;
        };
        let entry = delivery.log_entry("retrying", answer, Some(why));
        delivery.log(ctx, entry).await;
        delivery.store(ctx, false).await;
        Some(*wait)
    }

    /// Goes on with the deliveries that waited when AXIOM was stopped.
    async fn resume(&self, ctx: &AppContext) -> Result<(), ApiError> {
        let plugin = common::uuid(ID);
        let waiting: Vec<Delivery> = kv::list(ctx, plugin, WAITING_PREFIX)
            .await?
            .into_iter()
            .filter_map(|e| serde_json::from_value(e["value"].clone()).ok())
            .collect();
        let ids: HashSet<String> = waiting.iter().map(|d| d.id.to_string()).collect();
        // Entries of versions that stored no queue, and wrote down the whole address.
        for entry in kv::list(ctx, plugin, LOG_PREFIX).await? {
            let mut value = entry["value"].clone();
            let url = value["url"].as_str().unwrap_or_default();
            let (short, url) = (host(url), url.to_string());
            if short != url {
                let error = value["error"].as_str().map(|e| e.replace(&url, &short));
                value["error"] = json!(error);
                value["url"] = json!(short);
            }
            let open = matches!(value["status"].as_str(), Some("pending" | "retrying"));
            if open && !ids.contains(value["id"].as_str().unwrap_or_default()) {
                value["status"] = json!("failed");
            }
            if value != entry["value"] {
                let key = entry["key"].as_str().unwrap_or_default();
                kv::set(ctx, plugin, key, &value).await?;
            }
        }
        for delivery in waiting {
            self.queue(ctx, delivery).await;
        }
        Ok(())
    }
}

/// `GET …/deliveries`: the delivery log, newest first (administrators).
async fn deliveries(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let plugin = common::uuid(ID);
    let log = kv::list(&ctx, plugin, LOG_PREFIX).await?.into_iter();
    // Those that were tried already are in the log.
    let waiting = kv::list(&ctx, plugin, WAITING_PREFIX).await?.into_iter();
    let waiting = waiting
        .filter_map(|e| serde_json::from_value::<Delivery>(e["value"].clone()).ok())
        .filter(|d| d.attempts == 0)
        .map(|d| json!({"key": d.key(LOG_PREFIX), "value": d.log_entry("pending", None, None)}));
    let mut list: Vec<Value> = log.chain(waiting).collect();
    list.sort_by_key(|e| Reverse(e["key"].as_str().map(str::to_string)));
    let list = list.iter().take(LOG_KEEP as usize).map(|e| &e["value"]);
    let list: Vec<&Value> = list.collect();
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
    let sent = hooks.dispatch(&ctx, &event, true).await;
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

    fn on_start(&self, ctx: AppContext) -> BoxFuture {
        let this = self.clone();
        Box::pin(async move {
            if let Err(e) = this.resume(&ctx).await {
                tracing::warn!(plugin = NAME, "waiting deliveries: {}", e.message());
            }
        })
    }

    fn on_event(&self, ctx: AppContext, event: Event) -> BoxFuture {
        let this = self.clone();
        Box::pin(async move {
            this.dispatch(&ctx, &event, false).await;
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
