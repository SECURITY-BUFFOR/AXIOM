//! Encryption keys and the key ring.
//!
//! Keys are configured with two settings:
//!
//! * `ENCRYPTION_KEYS`: a JSON list of objects
//!   `{"id": "...", "key": "<base64 of 32 bytes>", "cipher": "AES-GCM", "revoked": false}`.
//!   `cipher` defaults to `AES-GCM` (the only supported value) and `revoked` to `false`.
//! * `DEFAULT_ENCRYPTION_KEY_ID`: the id of the key used for new data.
//!
//! Every configured key can decrypt, including revoked ones (so old data stays readable while
//! it is re-encrypted); only the default key encrypts, and a revoked key never encrypts.
//! `ENCRYPTION_PLAINTEXT_FALLBACK` lets data without the container magic be read as plaintext.
//! A missing, unknown or revoked default key is a startup warning ([`KeyRing::warnings`]), not
//! an error: new data is then written as plaintext when the fallback is on, and writes fail
//! when it is off.
//!
//! Key bytes live in [`Zeroizing`] buffers and are wiped when the last copy is dropped; the
//! base64 text read from the configuration is wiped as soon as it has been decoded.

use std::collections::HashMap;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand::RngCore;
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use crate::CryptoError;

/// The only cipher name the container format and the key configuration use.
pub const CIPHER_NAME: &str = "AES-GCM";

/// Length of an AES-256 key in bytes.
pub const KEY_LEN: usize = 32;

/// One AES-256 key. `Debug` never prints the key bytes.
#[derive(Clone)]
pub struct EncryptionKey {
    pub id: String,
    pub key: Zeroizing<[u8; KEY_LEN]>,
    /// A revoked key still decrypts existing data but never encrypts new data.
    pub revoked: bool,
}

impl EncryptionKey {
    pub fn new(id: impl Into<String>, key: [u8; KEY_LEN]) -> Self {
        Self {
            id: id.into(),
            key: Zeroizing::new(key),
            revoked: false,
        }
    }

    /// A new key with random bytes from the operating system's CSPRNG.
    pub fn generate(id: impl Into<String>) -> Self {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        rand::rngs::OsRng.fill_bytes(bytes.as_mut());
        Self {
            id: id.into(),
            key: bytes,
            revoked: false,
        }
    }

    pub fn revoked(mut self, revoked: bool) -> Self {
        self.revoked = revoked;
        self
    }

    /// The key as an `ENCRYPTION_KEYS` list entry (contains the secret; handle with care).
    pub fn to_config_json(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "key": STANDARD.encode(self.key.as_ref()),
            "cipher": CIPHER_NAME,
            "revoked": self.revoked,
        })
    }
}

impl fmt::Debug for EncryptionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptionKey")
            .field("id", &self.id)
            .field("key", &"<redacted>")
            .field("revoked", &self.revoked)
            .finish()
    }
}

/// All configured keys, the default key for new data and the plaintext fallback switch.
///
/// `KeyRing::default()` has no keys and no fallback: it can neither encrypt nor read plaintext.
#[derive(Clone, Default)]
pub struct KeyRing {
    keys: HashMap<String, EncryptionKey>,
    default_id: Option<String>,
    plaintext_fallback: bool,
}

impl fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut ids: Vec<&str> = self.keys.keys().map(String::as_str).collect();
        ids.sort_unstable();
        f.debug_struct("KeyRing")
            .field("key_ids", &ids)
            .field("default_id", &self.default_id)
            .field("plaintext_fallback", &self.plaintext_fallback)
            .finish()
    }
}

fn config_error(msg: impl Into<String>) -> CryptoError {
    CryptoError::InvalidKeyConfig(msg.into())
}

/// Parse the `ENCRYPTION_KEYS` JSON list. Error messages name the entry and the problem but
/// never repeat key material.
pub fn parse_keys_json(json: &str) -> Result<Vec<EncryptionKey>, CryptoError> {
    let mut value: Value = serde_json::from_str(json).map_err(|e| {
        config_error(format!(
            "ENCRYPTION_KEYS is not valid JSON (line {}, column {})",
            e.line(),
            e.column()
        ))
    })?;
    let result = keys_from_value(&mut value);
    wipe_json(&mut value);
    result
}

fn keys_from_value(value: &mut Value) -> Result<Vec<EncryptionKey>, CryptoError> {
    let entries = value
        .as_array_mut()
        .ok_or_else(|| config_error("ENCRYPTION_KEYS must be a JSON list of key objects"))?;
    let mut keys = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter_mut().enumerate() {
        let n = index + 1;
        let obj = entry
            .as_object_mut()
            .ok_or_else(|| config_error(format!("ENCRYPTION_KEYS entry {n} is not an object")))?;

        let id = match obj.get("id") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            Some(Value::Number(num)) => num.to_string(),
            Some(_) => {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS entry {n}: \"id\" must be a non-empty string"
                )));
            }
            None => {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS entry {n}: \"id\" is missing"
                )));
            }
        };

        match obj.get("cipher") {
            None | Some(Value::Null) => {}
            Some(Value::String(c)) if c == CIPHER_NAME => {}
            Some(_) => {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS key {id}: unsupported \"cipher\" (only \"{CIPHER_NAME}\" is supported)"
                )));
            }
        }

        let revoked = match obj.get("revoked") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS key {id}: \"revoked\" must be true or false"
                )));
            }
        };

        let encoded = match obj.get_mut("key").map(Value::take) {
            Some(Value::String(s)) => Zeroizing::new(s),
            Some(mut other) => {
                wipe_json(&mut other);
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS key {id}: \"key\" must be a base64 string"
                )));
            }
            None => {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS key {id}: \"key\" is missing"
                )));
            }
        };
        let decoded = Zeroizing::new(STANDARD.decode(encoded.trim().as_bytes()).map_err(|_| {
            config_error(format!(
                "ENCRYPTION_KEYS key {id}: \"key\" is not valid base64"
            ))
        })?);
        if decoded.len() != KEY_LEN {
            return Err(config_error(format!(
                "ENCRYPTION_KEYS key {id}: \"key\" must decode to {KEY_LEN} bytes (AES-256), got {}",
                decoded.len()
            )));
        }
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        bytes.copy_from_slice(&decoded);
        keys.push(EncryptionKey {
            id,
            key: bytes,
            revoked,
        });
    }
    Ok(keys)
}

/// Overwrite every string in a parsed configuration value before it is dropped.
fn wipe_json(value: &mut Value) {
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe_json),
        Value::Object(map) => map.values_mut().for_each(wipe_json),
        _ => {}
    }
}

fn non_blank(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl KeyRing {
    /// Build a key ring. Fails on duplicate or empty key ids. A missing, unknown or revoked
    /// default key is only reported by [`KeyRing::warnings`]: writes then produce plaintext when
    /// plaintext fallback is on and fail otherwise (see [`KeyRing::encryption_key`]).
    pub fn new(
        keys: Vec<EncryptionKey>,
        default_id: Option<String>,
        plaintext_fallback: bool,
    ) -> Result<Self, CryptoError> {
        let mut map = HashMap::with_capacity(keys.len());
        for key in keys {
            if key.id.trim().is_empty() {
                return Err(config_error("encryption key ids must not be empty"));
            }
            let id = key.id.clone();
            if map.insert(id.clone(), key).is_some() {
                return Err(config_error(format!(
                    "ENCRYPTION_KEYS contains the key id {id} more than once"
                )));
            }
        }
        // A missing, unknown or revoked default key is not an error: see `warnings()` and
        // `encryption_key()` (plaintext writes with fallback, failing writes without).
        let default_id = non_blank(default_id);
        Ok(Self {
            keys: map,
            default_id,
            plaintext_fallback,
        })
    }

    /// Build the key ring from the raw setting values (`ENCRYPTION_KEYS`,
    /// `DEFAULT_ENCRYPTION_KEY_ID`, `ENCRYPTION_PLAINTEXT_FALLBACK`). A missing or blank
    /// `ENCRYPTION_KEYS` means no keys.
    pub fn from_env(
        keys_json: Option<&str>,
        default_id: Option<String>,
        plaintext_fallback: bool,
    ) -> Result<Self, CryptoError> {
        let keys = match keys_json.map(str::trim).filter(|s| !s.is_empty()) {
            Some(json) => parse_keys_json(json)?,
            None => Vec::new(),
        };
        Self::new(keys, default_id, plaintext_fallback)
    }

    /// Builder for tests and tools: add (or replace) a key, optionally making it the default.
    /// Unlike [`KeyRing::new`] this does not check for duplicate ids.
    pub fn with_key(mut self, key: EncryptionKey, make_default: bool) -> Self {
        if make_default {
            self.default_id = Some(key.id.clone());
        }
        self.keys.insert(key.id.clone(), key);
        self
    }

    pub fn with_plaintext_fallback(mut self, enabled: bool) -> Self {
        self.plaintext_fallback = enabled;
        self
    }

    /// Look up a key by id (revoked keys included).
    pub fn key(&self, id: &str) -> Option<&EncryptionKey> {
        self.keys.get(id)
    }

    pub fn default_key_id(&self) -> Option<&str> {
        self.default_id.as_deref()
    }

    /// The key for new data, or `None` when new data is written as plaintext (fallback
    /// enabled) or cannot be written at all.
    pub fn encryption_key(&self) -> Result<Option<&EncryptionKey>, CryptoError> {
        match self.default_id.as_deref().and_then(|id| self.keys.get(id)) {
            Some(k) if !k.revoked => Ok(Some(k)),
            _ if self.plaintext_fallback => Ok(None),
            Some(k) => Err(CryptoError::RevokedKeyEncrypt(k.id.clone())),
            None => Err(CryptoError::NoKeyForEncryption),
        }
    }

    pub fn plaintext_fallback(&self) -> bool {
        self.plaintext_fallback
    }

    /// True when new data will be encrypted.
    pub fn encrypts(&self) -> bool {
        matches!(self.encryption_key(), Ok(Some(_)))
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Ids of all keys, sorted.
    pub fn key_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.keys.keys().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }

    /// Configuration problems worth logging at startup (not fatal).
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        let consequence = if self.plaintext_fallback {
            "new data is stored as plaintext (ENCRYPTION_PLAINTEXT_FALLBACK is on)"
        } else {
            "storing encrypted data will fail (ENCRYPTION_PLAINTEXT_FALLBACK is off)"
        };
        if self.keys.is_empty() {
            out.push(format!("No ENCRYPTION_KEYS configured: {consequence}."));
        } else {
            match self.default_id.as_deref() {
                None => out.push(format!(
                    "ENCRYPTION_KEYS is set but DEFAULT_ENCRYPTION_KEY_ID is not: {consequence}."
                )),
                Some(id) => match self.keys.get(id) {
                    None => out.push(format!(
                        "DEFAULT_ENCRYPTION_KEY_ID={id} does not name a key in ENCRYPTION_KEYS: \
                         {consequence}."
                    )),
                    Some(k) if k.revoked => out.push(format!(
                        "DEFAULT_ENCRYPTION_KEY_ID={id} names a revoked key, which cannot encrypt: \
                         {consequence}."
                    )),
                    Some(_) => {}
                },
            }
            if self.plaintext_fallback {
                out.push(
                    "ENCRYPTION_PLAINTEXT_FALLBACK is on: unencrypted data is accepted when reading."
                        .into(),
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        STANDARD.encode(bytes)
    }

    fn err(r: Result<impl fmt::Debug, CryptoError>) -> String {
        match r {
            Err(CryptoError::InvalidKeyConfig(m)) => m,
            other => panic!("expected InvalidKeyConfig, got {other:?}"),
        }
    }

    #[test]
    fn parses_full_and_minimal_entries() {
        let json = format!(
            r#"[{{"id": "a", "key": "{}", "cipher": "AES-GCM", "revoked": true}},
                {{"id": "b", "key": "{}"}}]"#,
            b64(&[1u8; 32]),
            b64(&[2u8; 32])
        );
        let ring = KeyRing::from_env(Some(&json), Some("b".into()), false).unwrap();
        assert_eq!(ring.key_ids(), vec!["a", "b"]);
        assert!(ring.key("a").unwrap().revoked);
        assert_eq!(*ring.key("b").unwrap().key, [2u8; 32]);
        assert_eq!(ring.encryption_key().unwrap().unwrap().id, "b");
        assert!(ring.warnings().is_empty());
    }

    #[test]
    fn missing_or_blank_keys_mean_empty_ring() {
        for v in [None, Some(""), Some("   ")] {
            let ring = KeyRing::from_env(v, None, true).unwrap();
            assert!(ring.is_empty());
            assert!(ring.encryption_key().unwrap().is_none());
            assert!(!ring.encrypts());
        }
        let ring = KeyRing::from_env(None, None, false).unwrap();
        assert!(matches!(
            ring.encryption_key(),
            Err(CryptoError::NoKeyForEncryption)
        ));
        assert_eq!(ring.warnings().len(), 1);
    }

    #[test]
    fn configuration_errors_are_clear_and_do_not_leak_keys() {
        let secret = b64(&[9u8; 32]);
        let short = b64(&[9u8; 16]);
        let cases = [
            ("not json".to_string(), "not valid JSON"),
            (r#"{"id": "a"}"#.to_string(), "must be a JSON list"),
            ("[1]".to_string(), "entry 1 is not an object"),
            (format!(r#"[{{"key": "{secret}"}}]"#), "\"id\" is missing"),
            (format!(r#"[{{"id": "", "key": "{secret}"}}]"#), "non-empty"),
            (r#"[{"id": "a"}]"#.to_string(), "\"key\" is missing"),
            (r#"[{"id": "a", "key": 5}]"#.to_string(), "base64 string"),
            (
                r#"[{"id": "a", "key": "%%%"}]"#.to_string(),
                "not valid base64",
            ),
            (format!(r#"[{{"id": "a", "key": "{short}"}}]"#), "32 bytes"),
            (
                format!(r#"[{{"id": "a", "key": "{secret}", "cipher": "ChaCha"}}]"#),
                "unsupported \"cipher\"",
            ),
            (
                format!(r#"[{{"id": "a", "key": "{secret}", "revoked": "no"}}]"#),
                "true or false",
            ),
            (
                format!(r#"[{{"id": "a", "key": "{secret}"}}, {{"id": "a", "key": "{secret}"}}]"#),
                "more than once",
            ),
        ];
        for (json, expected) in cases {
            let msg = err(KeyRing::from_env(Some(&json), Some("a".into()), false));
            assert!(msg.contains(expected), "{json}: {msg}");
            assert!(!msg.contains(&secret) && !msg.contains(&short), "{msg}");
        }
    }

    #[test]
    fn default_key_problems_are_warnings() {
        let json = format!(
            r#"[{{"id": "old", "key": "{}", "revoked": true}}, {{"id": 7, "key": "{}"}}]"#,
            b64(&[1u8; 32]),
            b64(&[2u8; 32])
        );
        for (default, warning) in [
            (Some("nope"), "does not name a key"),
            (Some("old"), "revoked key"),
            (None, "DEFAULT_ENCRYPTION_KEY_ID is not"),
            (Some("  "), "DEFAULT_ENCRYPTION_KEY_ID is not"),
        ] {
            let default = default.map(str::to_string);
            // Fallback off: the ring loads, warns, and writes fail.
            let ring = KeyRing::from_env(Some(&json), default.clone(), false).unwrap();
            assert!(
                ring.warnings()
                    .iter()
                    .any(|w| w.contains(warning) && w.contains("will fail")),
                "{default:?}: {:?}",
                ring.warnings()
            );
            assert!(ring.encryption_key().is_err());
            // Fallback on: writes produce plaintext.
            let ring = KeyRing::from_env(Some(&json), default.clone(), true).unwrap();
            assert!(
                ring.warnings()
                    .iter()
                    .any(|w| w.contains(warning) && w.contains("plaintext"))
            );
            assert!(ring.encryption_key().unwrap().is_none());
        }
        let ring = KeyRing::from_env(Some(&json), Some("old".into()), false).unwrap();
        assert!(matches!(
            ring.encryption_key(),
            Err(CryptoError::RevokedKeyEncrypt(id)) if id == "old"
        ));
        // Numeric ids are accepted and used as strings.
        let ring = KeyRing::from_env(Some(&json), Some("7".into()), false).unwrap();
        assert_eq!(ring.encryption_key().unwrap().unwrap().id, "7");
        assert!(ring.warnings().is_empty());
    }

    #[test]
    fn debug_output_is_redacted() {
        let key = EncryptionKey::new("k", [0xAB; 32]);
        let ring = KeyRing::default().with_key(key.clone(), true);
        let text = format!("{key:?} {ring:?}");
        assert!(text.contains("redacted"));
        assert!(!text.contains("171") && !text.to_lowercase().contains("abab"));
    }

    #[test]
    fn config_json_round_trip() {
        let key = EncryptionKey::generate("gen").revoked(true);
        let json = Value::Array(vec![key.to_config_json()]).to_string();
        let parsed = parse_keys_json(&json).unwrap();
        assert_eq!(parsed[0].id, "gen");
        assert!(parsed[0].revoked);
        assert_eq!(*parsed[0].key, *key.key);
    }
}
