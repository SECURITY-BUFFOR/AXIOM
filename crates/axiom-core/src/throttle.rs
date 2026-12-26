//! Limits on repeated attempts: password logins and password-reset emails.
//!
//! Counted in Redis when it is configured (shared by every instance), otherwise in this process.
//! Subjects (usernames, addresses) are stored only as hashes. An attempt is counted before it is
//! checked, in one atomic step, so parallel requests cannot slip past the limit. A Redis failure
//! lets the attempt through rather than locking everybody out.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::{ApiError, AppContext};

pub struct Limit {
    scope: &'static str,
    max: u32,
    window: Duration,
}

/// Password logins per username and client address. Someone guessing from one address is
/// stopped without locking the account owner out of their own address.
pub const LOGIN: Limit = Limit {
    scope: "login",
    max: 10,
    window: Duration::from_secs(15 * 60),
};

/// Password logins per username from all addresses together: bounds guessing spread over many
/// addresses. Each address adds at most [`LOGIN`]`.max` attempts to it.
pub const LOGIN_ACCOUNT: Limit = Limit {
    scope: "login-account",
    max: 100,
    window: Duration::from_secs(15 * 60),
};

/// Password-reset emails per address.
pub const RESET_EMAIL: Limit = Limit {
    scope: "reset-email",
    max: 5,
    window: Duration::from_secs(60 * 60),
};

/// In-process counters: key -> (attempts, window end).
static LOCAL: LazyLock<Mutex<HashMap<String, (u32, Instant)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
const LOCAL_MAX_KEYS: usize = 50_000;

fn key(limit: &Limit, subject: &str) -> String {
    let digest = axiom_crypto::hash::sha3_256_hex(subject.trim().to_lowercase().as_bytes());
    format!("axiom:throttle:{}:{digest}", limit.scope)
}

/// Count one attempt for `subject`; fails with 429 when that goes over the limit of the window.
pub async fn attempt(ctx: &AppContext, limit: &Limit, subject: &str) -> Result<(), ApiError> {
    let key = key(limit, subject);
    let (count, wait) = match &ctx.redis {
        Some(cm) => {
            let mut cm = cm.clone();
            // The window starts with the first attempt and is not extended by later ones
            // (SET NX creates the counter with its expiry; INCR keeps the expiry).
            let res: redis::RedisResult<(Option<String>, u32, i64)> = redis::pipe()
                .atomic()
                .cmd("SET")
                .arg(&key)
                .arg(0)
                .arg("EX")
                .arg(limit.window.as_secs())
                .arg("NX")
                .cmd("INCR")
                .arg(&key)
                .cmd("TTL")
                .arg(&key)
                .query_async(&mut cm)
                .await;
            match res {
                Ok((_, count, ttl)) => (count, ttl.max(1) as u64),
                Err(e) => {
                    tracing::warn!("throttle update failed: {e}");
                    return Ok(());
                }
            }
        }
        None => {
            let now = Instant::now();
            let mut map = LOCAL.lock().expect("throttle map");
            if map.len() >= LOCAL_MAX_KEYS {
                map.retain(|_, (_, until)| *until > now);
            }
            let entry = map.entry(key).or_insert((0, now + limit.window));
            if entry.1 <= now {
                *entry = (0, now + limit.window);
            }
            entry.0 = entry.0.saturating_add(1);
            (entry.0, entry.1.duration_since(now).as_secs().max(1))
        }
    };
    if count > limit.max {
        return Err(ApiError::throttled(wait));
    }
    Ok(())
}

/// Forget the attempts of `subject` (after a successful login).
pub async fn clear(ctx: &AppContext, limit: &Limit, subject: &str) {
    let key = key(limit, subject);
    match &ctx.redis {
        Some(cm) => {
            let mut cm = cm.clone();
            let res: redis::RedisResult<i64> =
                redis::cmd("DEL").arg(&key).query_async(&mut cm).await;
            if let Err(e) = res {
                tracing::warn!("throttle reset failed: {e}");
            }
        }
        None => {
            LOCAL.lock().expect("throttle map").remove(&key);
        }
    }
}
