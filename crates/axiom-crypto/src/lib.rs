//! Cryptographic primitives shared by the whole platform.
//!
//! * [`container`]: the AES-256-GCM "encrypted container" format used for every
//!   encrypted database column and file (one-shot, whole buffers).
//! * [`stream`]: the same format processed in chunks for large files, with explicit rules on
//!   when decrypted output may be treated as final.
//! * [`keyring`]: key management (`ENCRYPTION_KEYS`, default key, revocation,
//!   plaintext fallback).
//! * [`hash`]: SHA3/HMAC helpers and random token generation.

pub mod container;
mod gcm;
pub mod hash;
pub mod keyring;
pub mod openpgp;
pub mod shamir;
pub mod stream;

pub use container::{decrypt, encrypt, is_encrypted};
pub use keyring::{EncryptionKey, KeyRing};
pub use stream::{DecryptReader, EncryptWriter};

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("Decryption failed: the data does not begin with an encrypted-container marker")]
    MagicNotFound,
    #[error("Decryption failed: the container header is absent, incomplete or unreadable")]
    CorruptHeader,
    #[error("Decryption failed: the container uses a cipher this version cannot handle")]
    UnsupportedCipher,
    #[error("Decryption failed: key \"{0}\" is not among the configured ENCRYPTION_KEYS")]
    UnknownKey(String),
    #[error(
        "Encryption refused: key \"{0}\" has been revoked and may only be used to read existing data"
    )]
    RevokedKeyEncrypt(String),
    #[error(
        "Decryption failed: the integrity check did not pass (wrong key, or the data was altered)"
    )]
    AuthTagFailed,
    #[error("Decryption failed: the data ends before its authentication tag")]
    Truncated,
    #[error(
        "Decryption failed: the data is not encrypted, and reading unencrypted data is not allowed (ENCRYPTION_PLAINTEXT_FALLBACK is off)"
    )]
    PlaintextNotAllowed,
    #[error(
        "Encryption failed: no encryption key is configured, and storing unencrypted data is not allowed (ENCRYPTION_PLAINTEXT_FALLBACK is off)"
    )]
    NoKeyForEncryption,
    #[error("Encryption failed: the data is larger than a single AES-GCM container can hold")]
    DataTooLarge,
    #[error("ENCRYPTION_KEYS is not usable: {0}")]
    InvalidKeyConfig(String),
    #[error("Nonces of {0} bytes are not supported")]
    UnsupportedNonce(usize),
    #[error("Reading or writing encrypted data failed: {0}")]
    Io(#[from] std::io::Error),
}
