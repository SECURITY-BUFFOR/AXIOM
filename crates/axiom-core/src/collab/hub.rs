//! Fan-out of collaboration messages to every connected client, in this process and in the
//! other server processes.
//!
//! Every process keeps one in-process broadcast channel that its sessions listen to. With Redis,
//! messages are published to a Redis pub/sub channel (sealed with the application's key ring)
//! and each process forwards what it receives into its own broadcast channel, its own messages
//! included, so all processes see one order. Without Redis (or while the subscription is down)
//! messages go to the local channel directly.
//!
//! Losing a message is never fatal for stored events: sessions notice the gap in the versions
//! and read the missing events from the database.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use axiom_db::Cipher;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast};
use uuid::Uuid;

const CAPACITY: usize = 4096;

/// One message on the bus.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    /// `stream:<id>` for stored events, a channel name (`reporting:<id>`, …) for the rest.
    pub topic: String,
    /// Version of a stored event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    /// The message for clients (`{"type": …}`); `Null` for control signals.
    #[serde(default)]
    pub message: Value,
    /// Control signal: sessions on the topic check their permissions again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recheck: bool,
}

impl Envelope {
    pub fn stream_topic(related_id: Uuid) -> String {
        format!("stream:{related_id}")
    }
}

/// The collaboration bus of one process (cheap to clone).
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

struct Inner {
    local: broadcast::Sender<Arc<Envelope>>,
    redis: Option<RedisBus>,
    /// Per-stream locks inside this process (taken before the database lock, so a process
    /// never has more than one connection waiting for the same stream).
    locks: Mutex<HashMap<Uuid, Weak<RwLock<()>>>>,
    /// How many may hold a stream in the database at the same time.
    holders: Arc<Semaphore>,
}

struct RedisBus {
    conn: redis::aio::ConnectionManager,
    channel: String,
    cipher: Cipher,
    subscribed: AtomicBool,
}

impl Hub {
    /// A bus for this process. With `redis` (URL and an open connection) it also subscribes to
    /// the shared channel in the background. `connections` are those to the database.
    pub fn new(
        cipher: Cipher,
        redis: Option<(String, redis::aio::ConnectionManager)>,
        connections: u32,
    ) -> Hub {
        // Who holds a stream keeps a connection and needs more for what is read and written then.
        let holders = (connections as usize).saturating_sub(2).max(1);
        let (local, _) = broadcast::channel(CAPACITY);
        let bus = redis.as_ref().map(|(url, conn)| RedisBus {
            conn: conn.clone(),
            channel: channel_name(url),
            cipher: cipher.clone(),
            subscribed: AtomicBool::new(false),
        });
        let hub = Hub {
            inner: Arc::new(Inner {
                local,
                redis: bus,
                locks: Mutex::new(HashMap::new()),
                holders: Arc::new(Semaphore::new(holders)),
            }),
        };
        if let Some((url, _)) = redis {
            spawn_subscriber(Arc::downgrade(&hub.inner), url);
        }
        hub
    }

    /// Listen to every message of this process's bus.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Envelope>> {
        self.inner.local.subscribe()
    }

    /// Sends a message to every process.
    pub async fn publish(&self, env: Envelope) {
        if let Some(bus) = &self.inner.redis
            && bus.subscribed.load(Ordering::Acquire)
        {
            match bus.cipher.enc_json(&env) {
                Ok(sealed) => {
                    let mut conn = bus.conn.clone();
                    let sent: redis::RedisResult<i64> = redis::cmd("PUBLISH")
                        .arg(&bus.channel)
                        .arg(sealed)
                        .query_async(&mut conn)
                        .await;
                    match sent {
                        Ok(_) => return,
                        Err(e) => tracing::warn!("collaboration: redis publish failed: {e}"),
                    }
                }
                Err(e) => tracing::warn!("collaboration: cannot seal message: {e}"),
            }
        }
        let _ = self.inner.local.send(Arc::new(env));
    }

    /// Waits until one more may take a connection to hold a stream.
    pub(crate) async fn turn(&self) -> OwnedSemaphorePermit {
        let holders = self.inner.holders.clone();
        holders.acquire_owned().await.expect("never closed")
    }

    /// The in-process lock of a stream.
    pub(crate) fn stream_lock(&self, related_id: Uuid) -> Arc<RwLock<()>> {
        let mut map = self.inner.locks.lock().expect("collab lock map");
        if let Some(l) = map.get(&related_id).and_then(Weak::upgrade) {
            return l;
        }
        if map.len() > 256 {
            map.retain(|_, w| w.strong_count() > 0);
        }
        let l = Arc::new(RwLock::new(()));
        map.insert(related_id, Arc::downgrade(&l));
        l
    }
}

/// Pub/sub channels ignore Redis database numbers: keep instances that share a Redis server
/// but use different databases apart.
fn channel_name(url: &str) -> String {
    let db = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or("0");
    format!("axiom:collab:{db}")
}

fn spawn_subscriber(hub: Weak<Inner>, url: String) {
    tokio::spawn(async move {
        loop {
            let Some(inner) = hub.upgrade() else { return };
            let channel = match &inner.redis {
                Some(b) => b.channel.clone(),
                None => return,
            };
            drop(inner);
            if let Err(e) = listen(&hub, &url, &channel).await {
                tracing::warn!("collaboration: redis subscription: {e}");
            }
            if let Some(inner) = hub.upgrade()
                && let Some(b) = &inner.redis
            {
                b.subscribed.store(false, Ordering::Release);
            } else {
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

async fn listen(hub: &Weak<Inner>, url: &str, channel: &str) -> redis::RedisResult<()> {
    let client = redis::Client::open(url)?;
    let mut pubsub = client.get_async_pubsub().await?;
    pubsub.subscribe(channel).await?;
    {
        let Some(inner) = hub.upgrade() else {
            return Ok(());
        };
        if let Some(b) = &inner.redis {
            b.subscribed.store(true, Ordering::Release);
        }
    }
    let mut messages = pubsub.on_message();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(30), messages.next()).await;
        let Some(inner) = hub.upgrade() else {
            return Ok(());
        };
        let msg = match next {
            Ok(Some(m)) => m,
            Ok(None) => return Ok(()),
            // Idle: only check that the hub still exists.
            Err(_) => continue,
        };
        let Some(bus) = &inner.redis else {
            return Ok(());
        };
        let payload: Vec<u8> = match msg.get_payload() {
            Ok(p) => p,
            Err(_) => continue,
        };
        match bus.cipher.dec_json::<Envelope>(&payload) {
            Ok(env) => {
                let _ = inner.local.send(Arc::new(env));
            }
            Err(e) => tracing::debug!("collaboration: unreadable bus message: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_follow_the_database() {
        assert_eq!(channel_name("redis://127.0.0.1:6379/9"), "axiom:collab:9");
        assert_eq!(channel_name("redis://127.0.0.1:6379"), "axiom:collab:0");
        assert_eq!(channel_name("redis://:pw@host:6379/12"), "axiom:collab:12");
    }
}
