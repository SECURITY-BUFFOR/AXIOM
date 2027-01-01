//! Domain events for plugins (`project.created`, `finding.updated`, …).
//!
//! Emitting never blocks or fails: events go to an in-process broadcast channel that the plugin
//! dispatcher consumes. Only the server has plugins: where nobody listens, as in the worker, events
//! go to the server through Redis, and without Redis they are dropped.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::AppContext;

/// Redis stream with the events of processes without plugins.
const STREAM: &str = "axiom:events";
const GROUP: &str = "plugins";
/// Most events that wait in Redis while the server does not run.
const STREAM_LENGTH: usize = 10_000;

tokio::task_local! {
    static LIVE: ();
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    /// `project.created`, `project.updated`, `project.finished`, `project.archived`,
    /// `project.deleted`, `finding.created`, `finding.updated`, `finding.deleted`,
    /// `section.updated`, `note.created`, `note.updated`, `note.deleted`.
    #[serde(rename = "type")]
    pub kind: String,
    pub project_id: Option<Uuid>,
    /// Finding/section/note id.
    pub object_id: Option<String>,
    pub user_id: Option<Uuid>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// Event specific details (e.g. changed field ids); `live` is true for edits in the live
    /// editor, which come with every few letters.
    pub data: Value,
}

pub const CAPACITY: usize = 4096;

pub fn emit(
    ctx: &AppContext,
    kind: &str,
    project_id: Option<Uuid>,
    object_id: Option<String>,
    user_id: Option<Uuid>,
    data: Value,
) {
    let mut event = Event {
        kind: kind.to_string(),
        project_id,
        object_id,
        user_id,
        timestamp: chrono::Utc::now(),
        data,
    };
    if LIVE.try_with(|_| ()).is_ok() && event.data.is_object() {
        event.data["live"] = Value::Bool(true);
    }
    if let Err(unheard) = ctx.events.send(event)
        && let Some(redis) = ctx.redis.clone()
    {
        ctx.stopping.spawn(hand_over(redis, unheard.0));
    }
}

/// Runs a change that somebody made in the live editor: its events are marked with `live`.
pub async fn live<F: Future>(change: F) -> F::Output {
    LIVE.scope((), change).await
}

/// Gives an event to the server.
async fn hand_over(mut redis: redis::aio::ConnectionManager, event: Event) {
    let sent: redis::RedisResult<String> = redis::cmd("XADD")
        .arg(STREAM)
        .arg("MAXLEN")
        .arg("~")
        .arg(STREAM_LENGTH)
        .arg("*")
        .arg("event")
        .arg(serde_json::json!(event).to_string())
        .query_async(&mut redis)
        .await;
    if let Err(e) = sent {
        tracing::warn!("event {} did not reach the server: {e}", event.kind);
    }
}

/// Entries of a stream: its name, then id and fields of each entry.
type Entries = Vec<(String, Vec<(String, (String, String))>)>;

/// Takes the events of other processes, until this one ends. Each goes to one server only.
pub async fn receive(ctx: AppContext) {
    let Some(url) = ctx.settings.redis_url.clone() else {
        return;
    };
    // Waiting for entries blocks a connection, so this one is not shared.
    let connection = async { redis::aio::ConnectionManager::new(redis::Client::open(url)?).await };
    let mut redis = match connection.await {
        Ok(redis) => redis,
        Err(e) => {
            tracing::error!("events of the worker do not reach plugins: {e}");
            return;
        }
    };
    loop {
        // Fails when the group exists. Repeated, because Redis may have started empty.
        let _: redis::RedisResult<String> = redis::cmd("XGROUP")
            .arg(&["CREATE", STREAM, GROUP, "0", "MKSTREAM"])
            .query_async(&mut redis)
            .await;
        let read: redis::RedisResult<Option<Entries>> = redis::cmd("XREADGROUP")
            .arg(&["GROUP", GROUP, "server", "COUNT", "100", "BLOCK", "5000"])
            .arg(&["NOACK", "STREAMS", STREAM, ">"])
            .query_async(&mut redis)
            .await;
        let entries = match read {
            Ok(entries) => entries.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("events of the worker: {e}");
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        for (_, (_, event)) in entries.into_iter().flat_map(|(_, entries)| entries) {
            match serde_json::from_str::<Event>(&event) {
                Ok(event) => {
                    let _ = ctx.events.send(event);
                }
                Err(e) => tracing::warn!("events of the worker: {e}"),
            }
        }
    }
}
