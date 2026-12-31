//! Password hashing and password rules.
//!
//! New hashes are Argon2id, written in the hasher notation Django uses
//! (`argon2$argon2id$v=19$m=…,t=…,p=…$<salt>$<digest>`), so accounts can move between
//! systems that share it. `pbkdf2_sha256$<iterations>$<salt>$<digest>` hashes (accounts
//! migrated from other installations) are accepted and replaced by an Argon2id hash after the
//! next successful sign-in ([`Check::needs_rehash`]).

use std::num::NonZero;
use std::sync::LazyLock;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use sha2::Sha256;
use tokio::sync::Semaphore;

use crate::ApiError;

const ARGON2_PREFIX: &str = "argon2";
const PBKDF2_PREFIX: &str = "pbkdf2_sha256";

/// Memory (KiB), passes and lanes of new hashes.
const MEMORY_KIB: u32 = 19 * 1024;
const PASSES: u32 = 2;
const LANES: u32 = 1;

pub const MIN_LENGTH: usize = 8;
pub const MAX_LENGTH: usize = 1024;

fn hasher() -> Argon2<'static> {
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(32)).expect("valid parameters");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// Hash a password for storage.
pub fn hash(password: &str) -> String {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    let phc = hasher()
        .hash_password(password.as_bytes(), &salt)
        .expect("hashing with valid parameters cannot fail")
        .to_string();
    format!("{ARGON2_PREFIX}{phc}")
}

/// Result of checking a password against a stored hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub valid: bool,
    /// The hash uses an older scheme or weaker parameters: store a new one.
    pub needs_rehash: bool,
}

const INVALID: Check = Check {
    valid: false,
    needs_rehash: false,
};

/// Check `password` against a stored hash in either supported notation. Unknown notations
/// and unusable hashes never match.
pub fn verify(password: &str, stored: &str) -> Check {
    if password.len() > MAX_LENGTH {
        return INVALID;
    }
    if let Some(phc) = stored.strip_prefix(ARGON2_PREFIX)
        && phc.starts_with('$')
    {
        return verify_argon2(password, phc);
    }
    if let Some(rest) = stored.strip_prefix(PBKDF2_PREFIX)
        && let Some(rest) = rest.strip_prefix('$')
    {
        return verify_pbkdf2(password, rest);
    }
    INVALID
}

fn verify_argon2(password: &str, phc: &str) -> Check {
    let Ok(parsed) = PasswordHash::new(phc) else {
        return INVALID;
    };
    // The verifier takes algorithm, version and parameters from the stored hash.
    let valid = Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok();
    let weaker = match Params::try_from(&parsed) {
        Ok(p) => p.m_cost() < MEMORY_KIB || p.t_cost() < PASSES || p.p_cost() < LANES,
        Err(_) => true,
    };
    let outdated = parsed.algorithm.as_str() != "argon2id"
        || parsed.version.is_some_and(|v| v != Version::V0x13 as u32);
    Check {
        valid,
        needs_rehash: valid && (weaker || outdated),
    }
}

fn verify_pbkdf2(password: &str, rest: &str) -> Check {
    let mut parts = rest.splitn(3, '$');
    let (Some(iterations), Some(salt), Some(expected)) = (parts.next(), parts.next(), parts.next())
    else {
        return INVALID;
    };
    let Ok(iterations) = iterations.parse::<u32>() else {
        return INVALID;
    };
    if iterations == 0 || iterations > 10_000_000 {
        return INVALID;
    }
    let Ok(expected) = base64::engine::general_purpose::STANDARD.decode(expected) else {
        return INVALID;
    };
    if expected.is_empty() || expected.len() > 64 {
        return INVALID;
    }
    let mut derived = vec![0u8; expected.len()];
    pbkdf2::pbkdf2_hmac::<Sha256>(
        password.as_bytes(),
        salt.as_bytes(),
        iterations,
        &mut derived,
    );
    let valid = axiom_crypto::hash::constant_time_eq(&derived, &expected);
    Check {
        valid,
        needs_rehash: valid,
    }
}

static DUMMY: LazyLock<String> = LazyLock::new(|| hash(&axiom_crypto::hash::random_hex(16)));

/// Spend the time of a real check when there is no account to check against, so response
/// times do not reveal whether a username exists.
pub fn verify_dummy(password: &str) {
    let _ = verify(password, &DUMMY);
}

/// Each check needs a processor and [`MEMORY_KIB`], and anybody can ask for one without signing
/// in. More at once would not be faster.
static AT_ONCE: LazyLock<Semaphore> = LazyLock::new(|| {
    let processors = std::thread::available_parallelism().map_or(1, NonZero::get);
    Semaphore::new(processors)
});

/// Works on a password on the blocking thread pool when it is its turn.
async fn in_turn<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    let turn = AT_ONCE.acquire().await.map_err(ApiError::internal)?;
    // The turn is over when the work is, also if nobody waits for it any more.
    let work = move || {
        let _turn = turn;
        work()
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(ApiError::internal)
}

/// [`hash`] on the blocking thread pool.
pub async fn hash_async(password: String) -> Result<String, ApiError> {
    in_turn(move || hash(&password)).await
}

/// [`verify`] on the blocking thread pool; `None` as stored hash runs a dummy check.
pub async fn verify_async(password: String, stored: Option<String>) -> Result<Check, ApiError> {
    in_turn(move || match stored {
        Some(s) => verify(&password, &s),
        None => {
            verify_dummy(&password);
            INVALID
        }
    })
    .await
}

/// Very common passwords that are refused outright.
const COMMON: &[&str] = &[
    "password",
    "password1",
    "password123",
    "passw0rd",
    "12345678",
    "123456789",
    "1234567890",
    "qwertyuiop",
    "qwerty123",
    "iloveyou",
    "letmein1",
    "welcome1",
    "admin123",
    "administrator",
    "changeme",
    "trustno1",
    "football",
    "baseball",
    "sunshine",
    "princess",
    "abc12345",
    "11111111",
    "00000000",
    "superman",
    "starwars",
    "whatever",
    "zaq12wsx",
    "1q2w3e4r",
    "1qaz2wsx",
    "qwertyui",
];

/// Rules for a new password. `related` are values the password must not resemble (username,
/// email, names). Returns every rule that is broken.
pub fn problems(password: &str, related: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let chars = password.chars().count();
    if chars < MIN_LENGTH {
        out.push(format!(
            "The password is too short; use at least {MIN_LENGTH} characters."
        ));
    }
    if password.len() > MAX_LENGTH {
        out.push(format!(
            "The password is too long; use at most {MAX_LENGTH} bytes."
        ));
    }
    if !password.is_empty() && password.chars().all(|c| c.is_ascii_digit()) {
        out.push("The password cannot consist of digits only.".into());
    }
    let lower = password.to_lowercase();
    if COMMON.contains(&lower.as_str()) {
        out.push("This password is too common.".into());
    }
    for r in related {
        let r = r.trim().to_lowercase();
        if r.chars().count() >= 4 && (lower == r || lower.contains(&r) || r.contains(&lower)) {
            out.push("The password is too similar to the user's name or email address.".into());
            break;
        }
    }
    out
}

/// [`problems`] as a field error on `field` (`{"password": ["…"]}`).
pub fn validate(password: &str, related: &[&str], field: &str) -> Result<(), ApiError> {
    let p = problems(password, related);
    if p.is_empty() {
        Ok(())
    } else {
        Err(ApiError::field_errors(
            p.into_iter().map(|m| (field.to_string(), m)).collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2_hashes_in_django_notation() {
        let h = hash("correct horse battery staple");
        assert!(
            h.starts_with("argon2$argon2id$v=19$m=19456,t=2,p=1$"),
            "{h}"
        );
        assert_eq!(
            verify("correct horse battery staple", &h),
            Check {
                valid: true,
                needs_rehash: false
            }
        );
        assert!(!verify("wrong", &h).valid);
    }

    #[test]
    fn weaker_argon2_is_upgraded() {
        let params = Params::new(1024, 1, 1, Some(32)).unwrap();
        let weak = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let salt = SaltString::generate(&mut rand::rngs::OsRng);
        let phc = weak.hash_password(b"pw-123456", &salt).unwrap().to_string();
        let c = verify("pw-123456", &format!("argon2{phc}"));
        assert!(c.valid && c.needs_rehash);
    }

    #[test]
    fn pbkdf2_sha256_is_accepted_and_flagged() {
        // Built here with the pbkdf2 crate: 1000 iterations, salt "saltsalt".
        let mut dk = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(b"legacy-pass", b"saltsalt", 1000, &mut dk);
        let stored = format!(
            "pbkdf2_sha256$1000$saltsalt${}",
            base64::engine::general_purpose::STANDARD.encode(dk)
        );
        assert_eq!(
            verify("legacy-pass", &stored),
            Check {
                valid: true,
                needs_rehash: true
            }
        );
        assert!(!verify("other", &stored).valid);
        assert!(!verify("legacy-pass", "pbkdf2_sha256$x$y$z").valid);
        assert!(!verify("legacy-pass", "!unusable").valid);
    }

    /// Each check takes 19 MiB, and everything that reads a file waits for the same threads.
    #[test]
    fn many_checks_leave_room_for_other_work() {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .max_blocking_threads(processors + 2)
            .build()
            .unwrap();
        runtime.block_on(async {
            const ALL: usize = 300;
            let mut checks = tokio::task::JoinSet::new();
            for _ in 0..ALL {
                checks.spawn(verify_async("wrong".into(), None));
            }
            // All of them have begun to wait.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            tokio::task::spawn_blocking(|| ()).await.unwrap();
            let mut done = 0;
            while checks.try_join_next().is_some() {
                done += 1;
            }
            assert!(done < ALL / 2, "{done}");
            checks.join_all().await;
        });
    }

    #[test]
    fn rules() {
        assert!(!problems("short", &[]).is_empty());
        assert!(!problems("1234567890123", &[]).is_empty());
        assert!(!problems("Password", &[]).is_empty());
        assert!(!problems("alice.smith-2026", &["alice.smith"]).is_empty());
        assert!(problems("Another-Strong-Passphrase-42!", &["bob"]).is_empty());
    }
}
