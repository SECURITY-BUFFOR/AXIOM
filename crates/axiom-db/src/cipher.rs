//! Sealed columns: values stored as encryption containers (S09) made with the key ring.
//!
//! With no encryption key configured and plaintext fallback enabled, values are stored as
//! plaintext bytes and read back unchanged; the column type (`bytea`) stays the same.

use std::sync::Arc;

use axiom_crypto::KeyRing;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{DbError, DbResult};

/// Seals and opens column values with the configured key ring. Cheap to clone.
#[derive(Clone)]
pub struct Cipher {
    ring: Arc<KeyRing>,
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cipher")
            .field("default_key", &self.ring.default_key_id())
            .finish()
    }
}

impl Cipher {
    pub fn new(ring: KeyRing) -> Self {
        Self {
            ring: Arc::new(ring),
        }
    }

    pub fn ring(&self) -> &KeyRing {
        &self.ring
    }

    /// Shared handle to the key ring (for storages and streaming encryption).
    pub fn ring_arc(&self) -> Arc<KeyRing> {
        self.ring.clone()
    }

    pub fn enc_bytes(&self, plain: &[u8]) -> DbResult<Vec<u8>> {
        Ok(axiom_crypto::encrypt(&self.ring, plain)?)
    }

    pub fn dec_bytes(&self, sealed: &[u8]) -> DbResult<Vec<u8>> {
        Ok(axiom_crypto::decrypt(&self.ring, sealed)?)
    }

    pub fn enc_str(&self, plain: &str) -> DbResult<Vec<u8>> {
        self.enc_bytes(plain.as_bytes())
    }

    pub fn dec_str(&self, sealed: &[u8]) -> DbResult<String> {
        String::from_utf8(self.dec_bytes(sealed)?).map_err(|_| DbError::Utf8)
    }

    pub fn enc_json<T: Serialize + ?Sized>(&self, value: &T) -> DbResult<Vec<u8>> {
        self.enc_bytes(&serde_json::to_vec(value)?)
    }

    pub fn dec_json<T: DeserializeOwned>(&self, sealed: &[u8]) -> DbResult<T> {
        Ok(serde_json::from_slice(&self.dec_bytes(sealed)?)?)
    }

    /// Optional text column: `None` stays `None`.
    pub fn enc_opt_str(&self, plain: Option<&str>) -> DbResult<Option<Vec<u8>>> {
        plain.map(|p| self.enc_str(p)).transpose()
    }

    pub fn dec_opt_str(&self, sealed: Option<&[u8]>) -> DbResult<Option<String>> {
        sealed.map(|s| self.dec_str(s)).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_crypto::EncryptionKey;

    #[test]
    fn seals_and_opens() {
        let ring = KeyRing::new(vec![], None, false)
            .unwrap()
            .with_key(EncryptionKey::generate("k1"), true);
        let c = Cipher::new(ring);
        let sealed = c.enc_str("secret text").unwrap();
        assert!(axiom_crypto::is_encrypted(&sealed));
        assert_eq!(c.dec_str(&sealed).unwrap(), "secret text");
        let sealed = c.enc_json(&serde_json::json!({"a": [1, 2]})).unwrap();
        let back: serde_json::Value = c.dec_json(&sealed).unwrap();
        assert_eq!(back["a"][1], 2);
    }

    #[test]
    fn plaintext_fallback_passes_through() {
        let c = Cipher::new(KeyRing::new(vec![], None, true).unwrap());
        assert_eq!(c.enc_str("x").unwrap(), b"x");
        assert_eq!(c.dec_str(b"x").unwrap(), "x");
    }
}
