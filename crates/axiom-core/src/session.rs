use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

pub const AUTH_USER_KEY: &str = "_auth_user_id";
pub const ADMIN_ENABLED_KEY: &str = "admin_permissions_enabled";
pub const LOGIN_STATE_KEY: &str = "login_state";
pub const AUTHENTICATION_INFO_KEY: &str = "authentication_info";
pub const MFA_REGISTER_KEY: &str = "mfa_register";
/// Pending OpenID Connect sign-in (state, nonce, PKCE verifier).
pub const OIDC_LOGIN_KEY: &str = "oidc_login";
/// Pending OpenPGP key registration (key and digest of the verification text).
pub const PUBLIC_KEY_REGISTER_KEY: &str = "public_key_register";

/// Digest under which a session is stored: the cookie value itself is never written to the
/// database.
pub fn lookup_digest(secret_key: &str, session_key: &str) -> Vec<u8> {
    axiom_crypto::hash::hmac_sha3_256(secret_key.as_bytes(), session_key.as_bytes())
}

/// In-memory view of a server-side session. Persistence is the transport layer's job.
#[derive(Clone, Debug, Default)]
pub struct SessionData {
    /// Current session key (None for a fresh, unsaved session).
    pub key: Option<String>,
    pub data: Map<String, Value>,
    pub expire_date: Option<DateTime<Utc>>,
    pub modified: bool,
    /// Rotate the key on save (keeps the data).
    pub cycle: bool,
    /// Delete the session on save.
    pub destroyed: bool,
}

impl SessionData {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.data.get(key).and_then(Value::as_str)
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.data.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn get_object(&self, key: &str) -> Map<String, Value> {
        self.data
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.data.insert(key.to_string(), value);
        self.modified = true;
    }

    /// Merge keys into an object-valued entry (creates it if missing).
    pub fn merge_object(&mut self, key: &str, values: Map<String, Value>) {
        let mut obj = self.get_object(key);
        obj.extend(values);
        self.set(key, Value::Object(obj));
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let v = self.data.remove(key);
        if v.is_some() {
            self.modified = true;
        }
        v
    }

    pub fn cycle_key(&mut self) {
        self.cycle = true;
        self.modified = true;
    }

    /// Drop all data and start a fresh key (Django `flush`).
    pub fn flush(&mut self) {
        self.data.clear();
        self.cycle = true;
        self.modified = true;
    }

    pub fn destroy(&mut self) {
        self.data.clear();
        self.destroyed = true;
        self.modified = true;
    }

    pub fn user_id(&self) -> Option<Uuid> {
        self.get_str(AUTH_USER_KEY)
            .and_then(|s| Uuid::parse_str(s).ok())
    }

    pub fn admin_enabled(&self) -> bool {
        self.get_bool(ADMIN_ENABLED_KEY)
    }

    pub fn login_time(&self) -> Option<DateTime<Utc>> {
        self.get_object(AUTHENTICATION_INFO_KEY)
            .get("login_time")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
    }

    pub fn reauth_time(&self) -> Option<DateTime<Utc>> {
        self.get_object(AUTHENTICATION_INFO_KEY)
            .get("reauth_time")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
    }
}
