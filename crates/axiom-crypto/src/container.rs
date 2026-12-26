//! The encrypted container format for values and files at rest.
//!
//! Layout (byte for byte):
//!
//! ```text
//! C2 59 50 54                         magic ("\xC2YPT")
//! {"cipher": "AES-GCM", "nonce": "<base64>", "key_id": "<id>"}   UTF-8 JSON header
//! 00                                  separator
//! <ciphertext>                        same length as the plaintext
//! <tag>                               16-byte GCM tag
//! ```
//!
//! The cipher is AES-256-GCM. The associated data is the whole prefix before the ciphertext
//! (magic, exact JSON header bytes and the `00` separator), so any change to it fails
//! authentication. New data uses a
//! random 12-byte nonce; 16-byte nonces are accepted when decrypting. A JSON header cannot
//! contain a raw NUL byte, so the first `00` after the magic ends the header.
//!
//! Data that does not start with the magic is plaintext. It is returned unchanged only when
//! the key ring has plaintext fallback enabled. Consequences of the format worth knowing:
//! flipping a magic byte turns a container into "plaintext" (rejected without fallback), and
//! plaintext that happens to start with the magic cannot be stored unencrypted.
//!
//! The functions here work on complete buffers and authenticate before returning anything.
//! For large files use [`crate::stream`].

use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::aes::Aes256;
use aes_gcm::{Aes256Gcm, AesGcm};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use rand::RngCore;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::CryptoError;
use crate::gcm::{self, BLOCK};
use crate::keyring::{CIPHER_NAME, EncryptionKey, KeyRing};

/// First four bytes of every container.
pub const MAGIC: [u8; 4] = [0xC2, b'Y', b'P', b'T'];
/// Nonce length used for new data.
pub const NONCE_LEN: usize = 12;
/// Length of the GCM tag at the end of a container.
pub const TAG_LEN: usize = BLOCK;
/// Upper bound for the JSON header, so a reader never scans a huge input for the separator.
pub const MAX_HEADER_LEN: usize = 16 * 1024;

type Aes256Gcm16 = AesGcm<Aes256, U16>;

/// True when `data` starts with the container magic.
pub fn is_encrypted(data: &[u8]) -> bool {
    data.starts_with(&MAGIC)
}

/// Parsed container header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub key_id: String,
    pub nonce: Vec<u8>,
}

impl Header {
    /// A header for new data: random 12-byte nonce.
    pub(crate) fn fresh(key_id: &str) -> Self {
        let mut nonce = vec![0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        Self {
            key_id: key_id.to_string(),
            nonce,
        }
    }

    /// The JSON header bytes.
    pub(crate) fn to_json(&self) -> Vec<u8> {
        let q = |s: &str| serde_json::to_string(s).expect("string serialises");
        format!(
            "{{\"cipher\": {}, \"nonce\": {}, \"key_id\": {}}}",
            q(CIPHER_NAME),
            q(&STANDARD.encode(&self.nonce)),
            q(&self.key_id)
        )
        .into_bytes()
    }

    /// Parse JSON header bytes.
    pub(crate) fn parse(json: &[u8]) -> Result<Self, CryptoError> {
        let v: Value = serde_json::from_slice(json).map_err(|_| CryptoError::CorruptHeader)?;
        let obj = v.as_object().ok_or(CryptoError::CorruptHeader)?;
        match obj.get("cipher") {
            Some(Value::String(c)) if c == CIPHER_NAME => {}
            Some(Value::String(_)) => return Err(CryptoError::UnsupportedCipher),
            _ => return Err(CryptoError::CorruptHeader),
        }
        let nonce_text = obj
            .get("nonce")
            .and_then(Value::as_str)
            .ok_or(CryptoError::CorruptHeader)?;
        let nonce = STANDARD
            .decode(nonce_text)
            .or_else(|_| STANDARD_NO_PAD.decode(nonce_text))
            .map_err(|_| CryptoError::CorruptHeader)?;
        if !gcm::nonce_len_supported(nonce.len()) {
            return Err(CryptoError::UnsupportedNonce(nonce.len()));
        }
        let key_id = match obj.get("key_id") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => return Err(CryptoError::CorruptHeader),
        };
        Ok(Self { key_id, nonce })
    }

    /// Magic, JSON header and separator: everything before the ciphertext, and the
    /// associated data of the GCM tag.
    pub(crate) fn prefix_bytes(json: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAGIC.len() + json.len() + 1);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(json);
        out.push(0);
        out
    }
}

/// Parts of a complete container.
struct Parts<'a> {
    /// Magic, JSON header and separator (the associated data).
    prefix: &'a [u8],
    /// The JSON header bytes alone.
    json: &'a [u8],
    /// Ciphertext followed by the tag.
    rest: &'a [u8],
}

fn split_container(data: &[u8]) -> Result<Parts<'_>, CryptoError> {
    let body = data
        .strip_prefix(&MAGIC)
        .ok_or(CryptoError::MagicNotFound)?;
    let window = &body[..body.len().min(MAX_HEADER_LEN + 1)];
    let end = window
        .iter()
        .position(|b| *b == 0)
        .ok_or(CryptoError::CorruptHeader)?;
    let prefix_len = MAGIC.len() + end + 1;
    Ok(Parts {
        prefix: &data[..prefix_len],
        json: &body[..end],
        rest: &data[prefix_len..],
    })
}

/// Read the header of a container without decrypting it: `Ok(None)` for plaintext data.
/// Useful to find data still encrypted with an old key.
pub fn inspect(data: &[u8]) -> Result<Option<Header>, CryptoError> {
    if !is_encrypted(data) {
        return Ok(None);
    }
    Header::parse(split_container(data)?.json).map(Some)
}

/// Encrypt with the ring's default key. Without a usable default key (missing, unknown or
/// revoked) the data is returned unchanged if plaintext fallback is enabled, otherwise
/// [`CryptoError::NoKeyForEncryption`] or [`CryptoError::RevokedKeyEncrypt`].
pub fn encrypt(ring: &KeyRing, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    match ring.encryption_key()? {
        Some(key) => encrypt_with_key(key, plaintext),
        None => Ok(plaintext.to_vec()),
    }
}

/// Encrypt with a specific key (refused for revoked keys).
pub fn encrypt_with_key(key: &EncryptionKey, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if key.revoked {
        return Err(CryptoError::RevokedKeyEncrypt(key.id.clone()));
    }
    if plaintext.len() as u64 > gcm::MAX_PLAINTEXT {
        return Err(CryptoError::DataTooLarge);
    }
    let header = Header::fresh(&key.id);
    let json = header.to_json();
    let mut out = Header::prefix_bytes(&json);
    let start = out.len();
    out.extend_from_slice(plaintext);
    let (aad, body) = out.split_at_mut(start);
    let cipher = Aes256Gcm::new(key.key.as_ref().into());
    let tag = cipher
        .encrypt_in_place_detached(aes_gcm::Nonce::from_slice(&header.nonce), aad, body)
        .map_err(|_| CryptoError::DataTooLarge)?;
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Decrypt a container, or pass plaintext through when the ring allows it. The tag is
/// verified before any plaintext is returned.
pub fn decrypt(ring: &KeyRing, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if !is_encrypted(data) {
        return if ring.plaintext_fallback() {
            Ok(data.to_vec())
        } else {
            Err(CryptoError::PlaintextNotAllowed)
        };
    }
    let Parts { prefix, json, rest } = split_container(data)?;
    let header = Header::parse(json)?;
    let key = ring
        .key(&header.key_id)
        .ok_or_else(|| CryptoError::UnknownKey(header.key_id.clone()))?;
    if rest.len() < TAG_LEN {
        return Err(CryptoError::Truncated);
    }
    let (ciphertext, tag) = rest.split_at(rest.len() - TAG_LEN);
    // Decrypt into a zeroising buffer so a failed attempt leaves no plaintext behind.
    let mut buf = Zeroizing::new(ciphertext.to_vec());
    let result = match header.nonce.len() {
        NONCE_LEN => Aes256Gcm::new(key.key.as_ref().into()).decrypt_in_place_detached(
            aes_gcm::Nonce::from_slice(&header.nonce),
            prefix,
            &mut buf,
            aes_gcm::Tag::from_slice(tag),
        ),
        _ => Aes256Gcm16::new(key.key.as_ref().into()).decrypt_in_place_detached(
            aes_gcm::Nonce::<U16>::from_slice(&header.nonce),
            prefix,
            &mut buf,
            aes_gcm::Tag::from_slice(tag),
        ),
    };
    result.map_err(|_| CryptoError::AuthTagFailed)?;
    Ok(std::mem::take(&mut *buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> KeyRing {
        KeyRing::default().with_key(EncryptionKey::new("k1", [7u8; 32]), true)
    }

    /// Build a container with an explicit nonce of any supported length (as other writers may).
    fn container_with_nonce(key: &[u8; 32], key_id: &str, nonce: &[u8], plain: &[u8]) -> Vec<u8> {
        let header = Header {
            key_id: key_id.into(),
            nonce: nonce.to_vec(),
        };
        let mut out = Header::prefix_bytes(&header.to_json());
        let mut st = gcm::GcmState::new(key, nonce, &out).unwrap();
        let mut body = plain.to_vec();
        st.encrypt(&mut body).unwrap();
        out.extend_from_slice(&body);
        out.extend_from_slice(&st.tag());
        out
    }

    #[test]
    fn layout_and_round_trip() {
        let r = ring();
        let c = encrypt(&r, b"secret value").unwrap();
        assert!(is_encrypted(&c));
        let nul = c.iter().position(|b| *b == 0).unwrap();
        let json = std::str::from_utf8(&c[4..nul]).unwrap();
        assert!(json.starts_with("{\"cipher\": \"AES-GCM\", \"nonce\": \""));
        assert!(json.ends_with("\"key_id\": \"k1\"}"));
        let h = Header::parse(json.as_bytes()).unwrap();
        assert_eq!(h.nonce.len(), 12);
        assert_eq!(c.len(), nul + 1 + b"secret value".len() + TAG_LEN);
        assert_eq!(decrypt(&r, &c).unwrap(), b"secret value");
        assert_eq!(inspect(&c).unwrap().unwrap().key_id, "k1");
        assert_eq!(inspect(b"plain").unwrap(), None);
        // Fresh nonce every time.
        assert_ne!(encrypt(&r, b"x").unwrap(), encrypt(&r, b"x").unwrap());
        // Empty plaintext.
        assert_eq!(decrypt(&r, &encrypt(&r, b"").unwrap()).unwrap(), b"");
    }

    #[test]
    fn one_shot_matches_incremental_core() {
        let key = [7u8; 32];
        let nonce = [3u8; 12];
        let c = container_with_nonce(&key, "k1", &nonce, b"compare me");
        assert_eq!(decrypt(&ring(), &c).unwrap(), b"compare me");
    }

    /// The tag covers magic + JSON header + separator, not the JSON alone.
    #[test]
    fn associated_data_is_the_whole_prefix() {
        let key = [7u8; 32];
        let nonce = [9u8; 12];
        let header = Header {
            key_id: "k1".into(),
            nonce: nonce.to_vec(),
        };
        let json = header.to_json();
        let prefix = Header::prefix_bytes(&json);
        assert_eq!(&prefix[..4], &[0xC2, 0x59, 0x50, 0x54]);
        assert_eq!(prefix[prefix.len() - 1], 0);
        let build = |aad: &[u8]| {
            let mut body = b"pinned".to_vec();
            let tag = Aes256Gcm::new((&key).into())
                .encrypt_in_place_detached(aes_gcm::Nonce::from_slice(&nonce), aad, &mut body)
                .unwrap();
            let mut c = prefix.clone();
            c.extend_from_slice(&body);
            c.extend_from_slice(&tag);
            c
        };
        let good = build(&prefix);
        assert_eq!(decrypt(&ring(), &good).unwrap(), b"pinned");
        let mut out = Vec::new();
        crate::stream::decrypt_stream(&ring(), &good[..], &mut out).unwrap();
        assert_eq!(out, b"pinned");

        for wrong in [&json[..], &prefix[..prefix.len() - 1], &prefix[4..], b""] {
            let bad = build(wrong);
            assert!(matches!(
                decrypt(&ring(), &bad),
                Err(CryptoError::AuthTagFailed)
            ));
            assert!(matches!(
                crate::stream::decrypt_stream(&ring(), &bad[..], Vec::new()),
                Err(CryptoError::AuthTagFailed)
            ));
        }
        // What this crate writes uses the same associated data.
        let written = encrypt(&ring(), b"pinned").unwrap();
        let parts = split_container(&written).unwrap();
        let (ct, tag) = parts.rest.split_at(parts.rest.len() - TAG_LEN);
        let nonce = Header::parse(parts.json).unwrap().nonce;
        let mut body = ct.to_vec();
        Aes256Gcm::new((&key).into())
            .decrypt_in_place_detached(
                aes_gcm::Nonce::from_slice(&nonce),
                parts.prefix,
                &mut body,
                aes_gcm::Tag::from_slice(tag),
            )
            .unwrap();
        assert_eq!(body, b"pinned");
    }

    #[test]
    fn sixteen_byte_nonce_decrypts() {
        let c = container_with_nonce(&[7u8; 32], "k1", &[0x5Au8; 16], b"long nonce");
        assert_eq!(inspect(&c).unwrap().unwrap().nonce.len(), 16);
        assert_eq!(decrypt(&ring(), &c).unwrap(), b"long nonce");
    }

    #[test]
    fn unsupported_nonce_length() {
        let json = br#"{"cipher": "AES-GCM", "nonce": "AAAAAAAA", "key_id": "k1"}"#;
        let mut c = Header::prefix_bytes(json);
        c.extend_from_slice(&[0u8; 16]);
        assert!(matches!(
            decrypt(&ring(), &c),
            Err(CryptoError::UnsupportedNonce(6))
        ));
    }

    #[test]
    fn tampering_is_detected() {
        let r = ring();
        let c = encrypt(&r, b"0123456789abcdef-payload").unwrap();
        let nul = c.iter().position(|b| *b == 0).unwrap();

        // Every single-byte change after the magic fails.
        for i in MAGIC.len()..c.len() {
            let mut t = c.clone();
            t[i] ^= 0x01;
            assert!(decrypt(&r, &t).is_err(), "flip at {i} accepted");
        }
        // Header: semantically equal JSON with different bytes still fails (bytes are the AAD).
        let json = std::str::from_utf8(&c[4..nul]).unwrap().replace(": ", ":");
        let mut t = Header::prefix_bytes(json.as_bytes());
        t.extend_from_slice(&c[nul + 1..]);
        assert!(matches!(decrypt(&r, &t), Err(CryptoError::AuthTagFailed)));
        // Ciphertext and tag.
        let mut t = c.clone();
        t[nul + 2] ^= 0x80;
        assert!(matches!(decrypt(&r, &t), Err(CryptoError::AuthTagFailed)));
        let mut t = c.clone();
        *t.last_mut().unwrap() ^= 0x80;
        assert!(matches!(decrypt(&r, &t), Err(CryptoError::AuthTagFailed)));
        // Truncation anywhere.
        for len in 0..c.len() {
            assert!(
                decrypt(&r, &c[..len]).is_err(),
                "truncated to {len} accepted"
            );
        }
        assert!(matches!(
            decrypt(&r, &c[..nul + 1 + 10]),
            Err(CryptoError::Truncated)
        ));
        assert!(matches!(
            decrypt(&r, &c[..nul]),
            Err(CryptoError::CorruptHeader)
        ));
        // Appending bytes fails too.
        let mut t = c.clone();
        t.push(0);
        assert!(decrypt(&r, &t).is_err());
    }

    #[test]
    fn wrong_or_unknown_key() {
        let c = encrypt(&ring(), b"data").unwrap();
        let other = KeyRing::default().with_key(EncryptionKey::new("k2", [8u8; 32]), true);
        assert!(matches!(decrypt(&other, &c), Err(CryptoError::UnknownKey(id)) if id == "k1"));
        // Same id, different key bytes.
        let impostor = KeyRing::default().with_key(EncryptionKey::new("k1", [8u8; 32]), true);
        assert!(matches!(
            decrypt(&impostor, &c),
            Err(CryptoError::AuthTagFailed)
        ));
    }

    #[test]
    fn revoked_key_decrypts_but_never_encrypts() {
        let c = encrypt(&ring(), b"old data").unwrap();
        let revoked = EncryptionKey::new("k1", [7u8; 32]).revoked(true);
        let r = KeyRing::default()
            .with_key(revoked.clone(), false)
            .with_key(EncryptionKey::new("k2", [8u8; 32]), true);
        assert_eq!(decrypt(&r, &c).unwrap(), b"old data");
        let fresh = encrypt(&r, b"new data").unwrap();
        assert_eq!(inspect(&fresh).unwrap().unwrap().key_id, "k2");
        assert!(matches!(
            encrypt_with_key(&revoked, b"x"),
            Err(CryptoError::RevokedKeyEncrypt(_))
        ));
        let only_revoked = KeyRing::default().with_key(revoked, true);
        assert!(matches!(
            encrypt(&only_revoked, b"x"),
            Err(CryptoError::RevokedKeyEncrypt(id)) if id == "k1"
        ));
        // With fallback on, a revoked default key means plaintext writes (spec), never
        // encryption with the revoked key.
        assert_eq!(
            encrypt(&only_revoked.with_plaintext_fallback(true), b"x").unwrap(),
            b"x"
        );
    }

    #[test]
    fn plaintext_fallback() {
        let off = ring();
        assert!(matches!(
            decrypt(&off, b"plain"),
            Err(CryptoError::PlaintextNotAllowed)
        ));
        let on = ring().with_plaintext_fallback(true);
        assert_eq!(decrypt(&on, b"plain").unwrap(), b"plain");
        assert_eq!(decrypt(&on, b"").unwrap(), b"");
        // With a key, new data is still encrypted even when fallback is on.
        assert!(is_encrypted(&encrypt(&on, b"x").unwrap()));

        let keyless = KeyRing::default();
        assert!(matches!(
            encrypt(&keyless, b"x"),
            Err(CryptoError::NoKeyForEncryption)
        ));
        let keyless = keyless.with_plaintext_fallback(true);
        assert_eq!(encrypt(&keyless, b"x").unwrap(), b"x");
        assert_eq!(decrypt(&keyless, b"x").unwrap(), b"x");
        // A container still needs its key even with fallback on.
        let c = encrypt(&ring(), b"x").unwrap();
        assert!(matches!(
            decrypt(&keyless, &c),
            Err(CryptoError::UnknownKey(_))
        ));
    }

    #[test]
    fn unsupported_cipher_and_bad_header() {
        let mk = |json: &[u8]| {
            let mut c = Header::prefix_bytes(json);
            c.extend_from_slice(&[0u8; 32]);
            c
        };
        let r = ring();
        assert!(matches!(
            decrypt(
                &r,
                &mk(br#"{"cipher": "AES-CBC", "nonce": "AAAAAAAAAAAAAAAA", "key_id": "k1"}"#)
            ),
            Err(CryptoError::UnsupportedCipher)
        ));
        for bad in [
            &b"not json"[..],
            b"[]",
            br#"{"cipher": "AES-GCM"}"#,
            b"\xff\xfe",
        ] {
            assert!(matches!(
                decrypt(&r, &mk(bad)),
                Err(CryptoError::CorruptHeader)
            ));
        }
        // No separator within the header limit.
        let mut c = MAGIC.to_vec();
        c.extend(std::iter::repeat_n(b'a', MAX_HEADER_LEN + 10));
        c.push(0);
        assert!(matches!(decrypt(&r, &c), Err(CryptoError::CorruptHeader)));
    }
}
