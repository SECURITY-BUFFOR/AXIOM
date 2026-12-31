//! Limits on repeated attempts: password logins and password-reset emails.
//!
//! Counted in Redis when it is configured (shared by every instance), otherwise in this process.
//! Subjects (usernames, addresses) are stored only as hashes. An attempt is counted before it is
//! checked, in one atomic step, so parallel requests cannot slip past the limit. A Redis failure
//! lets the attempt through rather than locking everybody out.

use std::collections::HashMap;
use std::net::IpAddr;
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

/// Wrong passwords per client address, whatever the username is: each costs time and memory. A
/// whole company can have one address, so there are many, and right ones do not count.
pub const LOGIN_CLIENT: Limit = Limit {
    scope: "login-client",
    max: 200,
    window: Duration::from_secs(15 * 60),
};

/// Password resets per client address, whatever the email address is.
pub const RESET_CLIENT: Limit = Limit {
    scope: "reset-client",
    max: 20,
    window: Duration::from_secs(60 * 60),
};

/// Password-reset emails per address.
pub const RESET_EMAIL: Limit = Limit {
    scope: "reset-email",
    max: 5,
    window: Duration::from_secs(60 * 60),
};

static LOCAL: LazyLock<Mutex<Counters>> = LazyLock::new(|| Mutex::new(Counters::new(50_000)));

/// In-process counters: key -> (attempts, window end).
struct Counters {
    all: HashMap<String, (u32, Instant)>,
    /// So many are kept.
    max: usize,
}

impl Counters {
    fn new(max: usize) -> Self {
        let all = HashMap::new();
        Self { all, max }
    }

    /// Takes away a tenth when there are too many: those with the fewest attempts. Whoever makes
    /// up one name after another loses these, and names that are really tried out stay.
    fn make_room(&mut self) {
        if self.all.len() < self.max {
            return;
        }
        let count = self.max / 10;
        let mut all: Vec<_> = self.all.iter().map(|(key, seen)| (*seen, key)).collect();
        all.select_nth_unstable(count);
        let gone: Vec<String> = all[..=count]
            .iter()
            .map(|(_, key)| (*key).clone())
            .collect();
        for key in gone {
            self.all.remove(&key);
        }
    }

    /// Counts one attempt. Returns how many there were, and how long they count.
    fn add(&mut self, key: String, window: Duration, now: Instant) -> (u32, Duration) {
        if self.all.len() >= self.max {
            self.all.retain(|_, (_, until)| *until > now);
            self.make_room();
        }
        let entry = self.all.entry(key).or_insert((0, now + window));
        if entry.1 <= now {
            *entry = (0, now + window);
        }
        entry.0 = entry.0.saturating_add(1);
        (entry.0, entry.1.duration_since(now))
    }
}

fn key(limit: &Limit, subject: &str) -> String {
    let digest = axiom_crypto::hash::sha3_256_hex(subject.trim().to_lowercase().as_bytes());
    format!("axiom:throttle:{}:{digest}", limit.scope)
}

/// What counts as one client: an IPv4 address, or the network of an IPv6 address. Whoever has one
/// of these has all its addresses.
pub fn client(address: &str) -> String {
    match address.parse::<IpAddr>().map(|a| a.to_canonical()) {
        Ok(IpAddr::V6(a)) => {
            let [a, b, c, d, ..] = a.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
        Ok(a) => a.to_string(),
        Err(_) => address.into(),
    }
}

/// Count one attempt for `subject`; fails with 429 when that goes over the limit of the window.
pub async fn attempt(ctx: &AppContext, limit: &Limit, subject: &str) -> Result<(), ApiError> {
    let key = key(limit, subject);
    let (count, wait) = match &ctx.redis {
        Some(cm) => {
            let mut cm = cm.clone();
            // The window starts with the first attempt and is not extended by later ones
            // (SET NX creates the counter with its expiry; INCR keeps the expiry).
            let res: redis::RedisResult<(Option<String>, i64, i64)> = redis::pipe()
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
            let mut local = LOCAL.lock().expect("throttle map");
            let (count, left) = local.add(key, limit.window, Instant::now());
            (count.into(), left.as_secs().max(1))
        }
    };
    if count > i64::from(limit.max) {
        return Err(ApiError::throttled(wait));
    }
    Ok(())
}

/// Take back one attempt of `subject` that was none.
pub async fn give_back(ctx: &AppContext, limit: &Limit, subject: &str) {
    let key = key(limit, subject);
    match &ctx.redis {
        Some(cm) => {
            let mut cm = cm.clone();
            // As in `attempt`: a counter without an end would stay for good.
            let res: redis::RedisResult<(Option<String>, i64)> = redis::pipe()
                .atomic()
                .cmd("SET")
                .arg(&key)
                .arg(0)
                .arg("EX")
                .arg(limit.window.as_secs())
                .arg("NX")
                .cmd("DECR")
                .arg(&key)
                .query_async(&mut cm)
                .await;
            if let Err(e) = res {
                tracing::warn!("throttle update failed: {e}");
            }
        }
        None => {
            let mut local = LOCAL.lock().expect("throttle map");
            if let Some((count, _)) = local.all.get_mut(&key) {
                *count = count.saturating_sub(1);
            }
        }
    }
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
            LOCAL.lock().expect("throttle map").all.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv6_network_is_one_client() {
        for (address, counts_as) in [
            ("192.0.2.1", "192.0.2.1"),
            ("::ffff:192.0.2.1", "192.0.2.1"),
            ("2001:db8:0:1:2:3:4:5", "2001:db8:0:1::/64"),
            ("::1", "0:0:0:0::/64"),
            ("unknown", "unknown"),
        ] {
            assert_eq!(client(address), counts_as);
        }
    }

    #[test]
    fn made_up_names_do_not_fill_the_memory() {
        let window = Duration::from_secs(60);
        let start = Instant::now();
        let mut counters = Counters::new(100);
        for _ in 0..9 {
            counters.add("guessed".into(), window, start);
        }
        for n in 0..1000 {
            counters.add(format!("made up {n}"), window, start);
            assert!(counters.all.len() <= 100, "{n}");
        }
        // Whoever is really being tried out is still known.
        let (count, left) = counters.add("guessed".into(), window, start);
        assert_eq!((count, left), (10, window));

        // Those whose time is over go first.
        let later = start + window;
        for n in 0..100 {
            let new = counters.add(format!("new {n}"), window, later);
            assert_eq!(new, (1, window));
        }
        assert_eq!(counters.all.len(), 100);
        assert!(counters.all.values().all(|(_, until)| *until > later));
    }
}
