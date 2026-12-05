//! OpenPGP public keys of users: validation, metadata and encryption to them.
//!
//! Archive key parts are encrypted to users' own keys so that only they can release them, with
//! their private key, offline. The server only ever handles public keys.

use pgp::composed::{Deserializable, MessageBuilder, SignedPublicKey, SignedPublicSubKey};
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::Signature;
use pgp::types::KeyDetails;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum PgpError {
    #[error("Invalid PGP public key: {0}")]
    Invalid(String),
    #[error("The PGP key has no key usable for encryption")]
    NoEncryptionKey,
    #[error("The PGP key has expired")]
    Expired,
    #[error("This is a private key; upload the public key only")]
    PrivateKey,
    #[error("Encryption failed: {0}")]
    Encrypt(String),
}

fn parse(armored: &str) -> Result<SignedPublicKey, PgpError> {
    if armored.contains("PRIVATE KEY BLOCK") {
        return Err(PgpError::PrivateKey);
    }
    let (key, _) = SignedPublicKey::from_string(armored.trim())
        .map_err(|e| PgpError::Invalid(e.to_string()))?;
    key.verify_bindings()
        .map_err(|e| PgpError::Invalid(e.to_string()))?;
    Ok(key)
}

fn to_chrono(t: pgp::types::Timestamp) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::from(t))
}

/// Expiry of the primary key, from its self-signatures (a zero duration means no expiry).
fn expires_at(key: &SignedPublicKey) -> Option<chrono::DateTime<chrono::Utc>> {
    let created = to_chrono(key.primary_key.created_at());
    key.details
        .direct_signatures
        .iter()
        .chain(key.details.users.iter().flat_map(|u| u.signatures.iter()))
        .filter_map(Signature::key_expiration_time)
        .map(|d| d.as_secs())
        .filter(|s| *s > 0)
        .max()
        .map(|s| created + chrono::Duration::seconds(s as i64))
}

/// Usable for encryption: an encryption algorithm, and key flags (when present) allowing it.
fn subkey_encrypts(k: &SignedPublicSubKey) -> bool {
    if !k.key.algorithm().can_encrypt() {
        return false;
    }
    let flagged: Vec<_> = k.signatures.iter().map(Signature::key_flags).collect();
    flagged.is_empty()
        || flagged
            .iter()
            .any(|f| f.encrypt_comms() || f.encrypt_storage())
}

fn primary_encrypts(key: &SignedPublicKey) -> bool {
    key.primary_key.algorithm().can_encrypt()
}

/// Validate a public key and describe it (`public_key_info`).
pub fn inspect(armored: &str) -> Result<Value, PgpError> {
    let key = parse(armored)?;
    if expires_at(&key).is_some_and(|e| e < chrono::Utc::now()) {
        return Err(PgpError::Expired);
    }
    let encryption: Vec<Value> = key
        .public_subkeys
        .iter()
        .filter(|k| subkey_encrypts(k))
        .map(|k| json!({"fingerprint": hex(k.key.fingerprint().as_bytes()), "algorithm": format!("{:?}", k.key.algorithm())}))
        .collect();
    if encryption.is_empty() && !primary_encrypts(&key) {
        return Err(PgpError::NoEncryptionKey);
    }
    let uids: Vec<String> = key
        .details
        .users
        .iter()
        .map(|u| String::from_utf8_lossy(u.id.id()).into_owned())
        .collect();
    Ok(json!({
        "fingerprint": hex(key.primary_key.fingerprint().as_bytes()),
        "algorithm": format!("{:?}", key.primary_key.algorithm()),
        "created": to_chrono(key.primary_key.created_at()),
        "expires": expires_at(&key),
        "uids": uids,
        "subkeys": encryption,
    }))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Encrypt `data` to the key's encryption subkey (or the primary key when it can encrypt) and
/// return an ASCII-armored message.
pub fn encrypt(armored_key: &str, data: &[u8]) -> Result<String, PgpError> {
    let key = parse(armored_key)?;
    let mut rng = rand::thread_rng();
    let mut builder = MessageBuilder::from_bytes("", data.to_vec())
        .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    if let Some(sub) = key.public_subkeys.iter().find(|k| subkey_encrypts(k)) {
        builder
            .encrypt_to_key(&mut rng, &sub.key)
            .map_err(|e| PgpError::Encrypt(e.to_string()))?;
    } else if primary_encrypts(&key) {
        builder
            .encrypt_to_key(&mut rng, &key.primary_key)
            .map_err(|e| PgpError::Encrypt(e.to_string()))?;
    } else {
        return Err(PgpError::NoEncryptionKey);
    }
    builder
        .to_armored_string(&mut rng, Default::default())
        .map_err(|e| PgpError::Encrypt(e.to_string()))
}

#[cfg(any(test, feature = "testing"))]
pub mod testkeys {
    //! Key generation for tests (the server never generates or sees private keys).
    use pgp::composed::{
        EncryptionCaps, KeyType, Message, SecretKeyParamsBuilder, SignedSecretKey,
        SubkeyParamsBuilder,
    };
    use pgp::types::Password;

    pub fn generate(uid: &str) -> (SignedSecretKey, String) {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id(uid.into())
            .subkey(
                SubkeyParamsBuilder::default()
                    .key_type(KeyType::ECDH(
                        pgp::crypto::ecc_curve::ECCCurve::Curve25519Legacy,
                    ))
                    .can_encrypt(EncryptionCaps::All)
                    .build()
                    .unwrap(),
            );
        let signed = params
            .build()
            .unwrap()
            .generate(rand::thread_rng())
            .unwrap();
        let public = signed
            .to_public_key()
            .to_armored_string(Default::default())
            .unwrap();
        (signed, public)
    }

    pub fn decrypt(key: &SignedSecretKey, armored: &str) -> Vec<u8> {
        let (msg, _) = Message::from_string(armored).unwrap();
        let mut dec = msg.decrypt(&Password::empty(), key).unwrap();
        dec.as_data_vec().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let (secret, public) = testkeys::generate("Alice <alice@example.com>");
        let info = inspect(&public).unwrap();
        assert_eq!(info["uids"][0], "Alice <alice@example.com>");
        assert_eq!(info["subkeys"].as_array().unwrap().len(), 1);
        let msg = encrypt(&public, b"key part").unwrap();
        assert!(msg.starts_with("-----BEGIN PGP MESSAGE-----"));
        assert_eq!(testkeys::decrypt(&secret, &msg), b"key part");
    }

    #[test]
    fn rejects_garbage_and_private_keys() {
        assert!(matches!(inspect("not a key"), Err(PgpError::Invalid(_))));
        let (secret, _) = testkeys::generate("Bob");
        let private = secret.to_armored_string(Default::default()).unwrap();
        assert!(matches!(inspect(&private), Err(PgpError::PrivateKey)));
    }
}
