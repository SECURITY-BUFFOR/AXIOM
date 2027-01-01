//! OpenPGP public keys of users: validation, metadata and encryption to them.
//!
//! Archive key parts are encrypted to users' own keys so that only they can release them, with
//! their private key, offline. The server only ever handles public keys.

use chrono::{DateTime, Utc};
use pgp::composed::{Deserializable, MessageBuilder, SignedPublicKey, SignedPublicSubKey};
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{PublicKey, Signature, SignatureType, SubpacketData};
use pgp::types::{KeyDetails, KeyVersion, Tag};
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum PgpError {
    #[error("Invalid PGP public key: {0}")]
    Invalid(String),
    #[error("The PGP key has no key usable for encryption")]
    NoEncryptionKey,
    #[error("The PGP key has expired")]
    Expired,
    #[error("The PGP key was revoked by its owner")]
    Revoked,
    #[error("This is a private key; upload the public key only")]
    PrivateKey,
    #[error("Encryption failed: {0}")]
    Encrypt(String),
}

/// Reads a key and keeps only what its owner signed: what others signed says nothing about the
/// key, and false signatures say nothing at all.
fn parse(armored: &str) -> Result<SignedPublicKey, PgpError> {
    if armored.contains("PRIVATE KEY BLOCK") {
        return Err(PgpError::PrivateKey);
    }
    let (mut key, _) = SignedPublicKey::from_string(armored.trim())
        .map_err(|e| PgpError::Invalid(e.to_string()))?;
    let main = &key.primary_key;
    let details = &mut key.details;
    details.users.retain_mut(|user| {
        let id = &user.id;
        user.signatures
            .retain(|s| s.verify_certification(main, Tag::UserId, id).is_ok());
        newest(&user.signatures, is_certification).is_some()
    });
    details
        .direct_signatures
        .retain(|s| s.verify_key(main).is_ok());
    details
        .revocation_signatures
        .retain(|s| s.verify_key(main).is_ok());
    key.public_subkeys
        .retain_mut(|subkey| keep_valid(subkey, main));
    if !key.details.revocation_signatures.is_empty() {
        return Err(PgpError::Revoked);
    }
    if main_signature(&key).is_none() {
        return Err(PgpError::Invalid(
            "nothing in it is signed by its owner".into(),
        ));
    }
    Ok(key)
}

/// Removes false signatures of a subkey. Returns whether any is left.
fn keep_valid(subkey: &mut SignedPublicSubKey, main: &PublicKey) -> bool {
    let key = &subkey.key;
    subkey
        .signatures
        .retain(|s| s.verify_subkey_binding(main, key).is_ok());
    !subkey.signatures.is_empty()
}

fn is_certification(s: &Signature) -> bool {
    use SignatureType::{CertCasual, CertGeneric, CertPersona, CertPositive};
    matches!(
        s.typ(),
        Some(CertGeneric | CertPersona | CertCasual | CertPositive)
    )
}

fn newest<'a>(
    signatures: impl IntoIterator<Item = &'a Signature>,
    fits: fn(&Signature) -> bool,
) -> Option<&'a Signature> {
    signatures
        .into_iter()
        .filter(|s| fits(s))
        .max_by_key(|s| s.created())
}

/// The signature that says what the main key is for and how long it is valid: the newest one.
fn main_signature(key: &SignedPublicKey) -> Option<&Signature> {
    let users = key.details.users.iter().flat_map(|u| &u.signatures);
    let of_user = newest(users, is_certification);
    let direct = newest(&key.details.direct_signatures, |_| true);
    if key.primary_key.version() == KeyVersion::V6 {
        direct.or(of_user)
    } else {
        of_user.or(direct)
    }
}

fn to_chrono(t: pgp::types::Timestamp) -> DateTime<Utc> {
    DateTime::<Utc>::from(std::time::SystemTime::from(t))
}

/// When a key ends whose newest signature is `signature` (a zero duration means never).
fn expires_at(key: &impl KeyDetails, signature: &Signature) -> Option<DateTime<Utc>> {
    let valid = signature.key_expiration_time()?.as_secs();
    (valid > 0).then(|| to_chrono(key.created_at()) + chrono::Duration::seconds(valid as i64))
}

/// Whether the key may be used for encryption now: the algorithm can do it, the owner did not
/// keep it for something else, and it is still valid.
fn encrypts(key: &impl KeyDetails, signature: &Signature) -> bool {
    let flags = signature.key_flags();
    let says = signature.config().is_some_and(|c| {
        c.hashed_subpackets()
            .any(|p| matches!(p.data, SubpacketData::KeyFlags(_)))
    });
    key.algorithm().can_encrypt()
        && (!says || flags.encrypt_comms() || flags.encrypt_storage())
        && expires_at(key, signature).is_none_or(|end| end > Utc::now())
}

/// Subkeys for encryption that are neither withdrawn nor expired, the newest first.
fn encryption_subkeys(key: &SignedPublicKey) -> Vec<&SignedPublicSubKey> {
    let withdrawn = |s: &Signature| s.typ() == Some(SignatureType::SubkeyRevocation);
    let binds = |s: &Signature| s.typ() == Some(SignatureType::SubkeyBinding);
    let mut found: Vec<_> = key
        .public_subkeys
        .iter()
        .filter(|k| !k.signatures.iter().any(withdrawn))
        .filter(|k| newest(&k.signatures, binds).is_some_and(|s| encrypts(&k.key, s)))
        .collect();
    found.sort_by_key(|k| std::cmp::Reverse(k.key.created_at()));
    found
}

enum Recipient<'a> {
    Subkey(&'a SignedPublicSubKey),
    Main(&'a PublicKey),
}

/// The part of the key that messages are encrypted to, as other programs choose it.
fn recipient(key: &SignedPublicKey) -> Result<Recipient<'_>, PgpError> {
    let signature = main_signature(key).ok_or(PgpError::NoEncryptionKey)?;
    if expires_at(&key.primary_key, signature).is_some_and(|end| end <= Utc::now()) {
        return Err(PgpError::Expired);
    }
    if let Some(subkey) = encryption_subkeys(key).first() {
        return Ok(Recipient::Subkey(subkey));
    }
    if encrypts(&key.primary_key, signature) {
        return Ok(Recipient::Main(&key.primary_key));
    }
    Err(PgpError::NoEncryptionKey)
}

/// Whether something can be encrypted to this key today.
pub fn is_usable(armored: &str) -> bool {
    parse(armored).is_ok_and(|key| recipient(&key).is_ok())
}

/// Validate a public key and describe it (`public_key_info`).
pub fn inspect(armored: &str) -> Result<Value, PgpError> {
    let key = parse(armored)?;
    recipient(&key)?;
    let encryption: Vec<Value> = encryption_subkeys(&key)
        .into_iter()
        .map(|k| json!({"fingerprint": hex(k.key.fingerprint().as_bytes()), "algorithm": format!("{:?}", k.key.algorithm())}))
        .collect();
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
        "expires": main_signature(&key).and_then(|s| expires_at(&key.primary_key, s)),
        "uids": uids,
        "subkeys": encryption,
    }))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Encrypt `data` to the key's newest encryption subkey (or the main key when it may encrypt) and
/// return an ASCII-armored message.
pub fn encrypt(armored_key: &str, data: &[u8]) -> Result<String, PgpError> {
    let key = parse(armored_key)?;
    let mut rng = rand::thread_rng();
    let mut builder = MessageBuilder::from_bytes("", data.to_vec())
        .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    match recipient(&key)? {
        Recipient::Subkey(subkey) => builder.encrypt_to_key(&mut rng, &subkey.key),
        Recipient::Main(main) => builder.encrypt_to_key(&mut rng, main),
    }
    .map_err(|e| PgpError::Encrypt(e.to_string()))?;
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
    use pgp::types::{Password, Timestamp};

    pub fn generate(uid: &str) -> (SignedSecretKey, String) {
        generate_at(uid, Timestamp::now())
    }

    pub fn generate_at(uid: &str, created: Timestamp) -> (SignedSecretKey, String) {
        let mut params = SecretKeyParamsBuilder::default();
        params
            .created_at(created)
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id(uid.into())
            .subkey(
                SubkeyParamsBuilder::default()
                    .created_at(created)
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

    // ---- keys with a history ----

    use pgp::composed::SignedSecretKey;
    use pgp::packet::{KeyFlags, SignatureConfig, Subpacket};
    use pgp::types::{Duration, Password, Timestamp};

    const DAY: u32 = 86_400;

    fn days_ago(days: u32) -> Timestamp {
        Timestamp::from_secs(Timestamp::now().as_secs() - days * DAY)
    }

    /// What a signature says about a key.
    #[derive(Clone, Copy)]
    struct Says {
        typ: SignatureType,
        days_ago: u32,
        valid_days: Option<u32>,
        flags: Option<fn(&mut KeyFlags)>,
    }

    fn encrypts_only(flags: &mut KeyFlags) {
        flags.set_encrypt_comms(true);
    }

    fn certifies_only(flags: &mut KeyFlags) {
        flags.set_certify(true);
    }

    fn config(owner: &SignedSecretKey, says: Says) -> SignatureConfig {
        let main = &owner.primary_key;
        let mut config = SignatureConfig::from_key(rand::thread_rng(), main, says.typ).unwrap();
        let mut data = vec![
            SubpacketData::SignatureCreationTime(days_ago(says.days_ago)),
            SubpacketData::IssuerFingerprint(main.fingerprint()),
        ];
        if let Some(days) = says.valid_days {
            data.push(SubpacketData::KeyExpirationTime(Duration::from_secs(
                days * DAY,
            )));
        }
        if let Some(set) = says.flags {
            let mut flags = KeyFlags::default();
            set(&mut flags);
            data.push(SubpacketData::KeyFlags(flags));
        }
        let packets = data.into_iter().map(|d| Subpacket::regular(d).unwrap());
        config.hashed_subpackets = packets.collect();
        config
    }

    /// The first subkey of `of`, as a subkey of `owner`.
    fn subkey(owner: &SignedSecretKey, of: &SignedSecretKey, says: &[Says]) -> SignedPublicSubKey {
        let key = of.to_public_key().public_subkeys.remove(0).key;
        let main = &owner.primary_key;
        let signed = says.iter().map(|says| {
            let public = owner.to_public_key().primary_key;
            config(owner, *says)
                .sign_subkey_binding(main, &public, &Password::empty(), &key)
                .unwrap()
        });
        let signatures = signed.collect();
        SignedPublicSubKey { key, signatures }
    }

    fn armored(key: &SignedPublicKey) -> String {
        key.to_armored_string(Default::default()).unwrap()
    }

    const BINDING: Says = Says {
        typ: SignatureType::SubkeyBinding,
        days_ago: 1,
        valid_days: None,
        flags: Some(encrypts_only),
    };

    /// The fingerprints of the subkeys that can be used, the best one first.
    fn used(key: &SignedPublicKey) -> Vec<String> {
        let info = inspect(&armored(key)).unwrap();
        let subkeys = info["subkeys"].as_array().unwrap();
        let fingerprint = |k: &Value| k["fingerprint"].as_str().unwrap().to_string();
        subkeys.iter().map(fingerprint).collect()
    }

    fn fingerprint(key: &SignedPublicSubKey) -> String {
        hex(key.key.fingerprint().as_bytes())
    }

    #[test]
    fn withdrawn_and_expired_subkeys_are_not_used() {
        let (owner, _) = testkeys::generate("Alice");
        let (other, _) = testkeys::generate("only for its subkey");
        let good = subkey(&owner, &other, &[BINDING]);
        let revocation = Says {
            typ: SignatureType::SubkeyRevocation,
            flags: None,
            ..BINDING
        };
        let bad = [
            subkey(&owner, &owner, &[BINDING, revocation]),
            subkey(
                &owner,
                &owner,
                &[Says {
                    flags: Some(certifies_only),
                    ..BINDING
                }],
            ),
        ];
        for bad in bad {
            let mut key = owner.to_public_key();
            key.public_subkeys = vec![bad.clone(), good.clone()];
            assert_eq!(used(&key), [fingerprint(&good)]);
            let message = encrypt(&armored(&key), b"key part").unwrap();
            let mut holder = other.clone();
            holder.primary_key = owner.primary_key.clone();
            assert_eq!(testkeys::decrypt(&holder, &message), b"key part");
            key.public_subkeys = vec![bad];
            let refused = inspect(&armored(&key));
            assert!(
                matches!(refused, Err(PgpError::NoEncryptionKey)),
                "{refused:?}"
            );
            assert!(!is_usable(&armored(&key)));
        }
    }

    #[test]
    fn the_newest_signature_decides() {
        let (owner, _) = testkeys::generate_at("Alice", days_ago(400));
        let (other, _) = testkeys::generate_at("only for its subkey", days_ago(30));
        let year = Says {
            days_ago: 400,
            valid_days: Some(365),
            ..BINDING
        };
        let renewed = Says {
            valid_days: Some(730),
            ..BINDING
        };
        let expired = subkey(&owner, &owner, &[year]);
        let extended = subkey(&owner, &owner, &[renewed, year]);
        let shortened = subkey(
            &owner,
            &owner,
            &[
                Says {
                    days_ago: 400,
                    ..renewed
                },
                Says {
                    days_ago: 1,
                    ..year
                },
            ],
        );
        let newer = subkey(&owner, &other, &[BINDING]);
        let mut key = owner.to_public_key();
        for (subkeys, expected) in [
            (vec![&expired, &newer], vec![&newer]),
            (vec![&extended, &newer], vec![&newer, &extended]),
            (vec![&extended], vec![&extended]),
            (vec![&shortened, &newer], vec![&newer]),
        ] {
            key.public_subkeys = subkeys.into_iter().cloned().collect();
            let expected: Vec<_> = expected.into_iter().map(fingerprint).collect();
            assert_eq!(used(&key), expected);
        }
    }

    #[test]
    fn keys_without_remarks_about_their_use_can_encrypt() {
        let (owner, _) = testkeys::generate("Alice");
        let plain = subkey(
            &owner,
            &owner,
            &[Says {
                flags: None,
                ..BINDING
            }],
        );
        let mut key = owner.to_public_key();
        key.public_subkeys = vec![plain.clone()];
        assert_eq!(used(&key), [fingerprint(&plain)]);
    }

    #[test]
    fn a_withdrawn_key_is_refused() {
        let (owner, public) = testkeys::generate("Alice");
        let (stranger, _) = testkeys::generate("Mallory");
        let revocation = Says {
            typ: SignatureType::KeyRevocation,
            flags: None,
            ..BINDING
        };
        let mut key = owner.to_public_key();
        let sign = |by: &SignedSecretKey| {
            config(by, revocation)
                .sign_key(&by.primary_key, &Password::empty(), &key.primary_key)
                .unwrap()
        };
        let (own, foreign) = (sign(&owner), sign(&stranger));
        // Anybody could write that.
        key.details.revocation_signatures = vec![foreign];
        assert!(is_usable(&armored(&key)));
        key.details.revocation_signatures = vec![own];
        let refused = encrypt(&armored(&key), b"key part");
        assert!(matches!(refused, Err(PgpError::Revoked)), "{refused:?}");
        assert!(matches!(inspect(&armored(&key)), Err(PgpError::Revoked)));
        assert!(is_usable(&public));
    }

    #[test]
    fn keys_that_others_signed_are_accepted() {
        let (owner, _) = testkeys::generate("Alice");
        let (friend, _) = testkeys::generate("Bob");
        let mut key = owner.to_public_key();
        let says = Says {
            typ: SignatureType::CertPositive,
            flags: None,
            ..BINDING
        };
        let user = &mut key.details.users[0];
        let signature = config(&friend, says)
            .sign_certification_third_party(
                &friend.primary_key,
                &Password::empty(),
                &key.primary_key,
                Tag::UserId,
                &user.id,
            )
            .unwrap();
        user.signatures.push(signature);
        assert!(is_usable(&armored(&key)));
        assert_eq!(used(&key).len(), 1);
    }
}
