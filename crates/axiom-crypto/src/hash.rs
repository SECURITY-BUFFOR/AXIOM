use hmac::{Hmac, Mac};
use rand::RngCore;
use sha3::{Digest, Sha3_256};
use subtle::ConstantTimeEq;

/// Hex-encoded SHA3-256 digest.
pub fn sha3_256_hex(data: &[u8]) -> String {
    hex(&Sha3_256::digest(data))
}

/// Raw SHA3-256 digest (32 bytes).
pub fn sha3_256(data: &[u8]) -> Vec<u8> {
    Sha3_256::digest(data).to_vec()
}

/// HMAC-SHA3-256, used for session-key lookup hashes and share-password session tokens.
pub fn hmac_sha3_256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha3_256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

pub fn hmac_sha3_256_hex(key: &[u8], msg: &[u8]) -> String {
    hex(&hmac_sha3_256(key, msg))
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf
}

pub fn random_hex(n_bytes: usize) -> String {
    hex(&random_bytes(n_bytes))
}

/// Random string from an alphabet (Django `get_random_string` equivalent).
pub fn random_string(len: usize, alphabet: &str) -> String {
    use rand::seq::SliceRandom;
    let chars: Vec<char> = alphabet.chars().collect();
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| *chars.choose(&mut rng).expect("non-empty alphabet"))
        .collect()
}

pub const ALPHANUMERIC: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.ct_eq(b).into()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha3_known_vector() {
        assert_eq!(
            sha3_256_hex(b""),
            "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a"
        );
    }

    #[test]
    fn random_string_alphabet() {
        let s = random_string(12, ALPHANUMERIC);
        assert_eq!(s.len(), 12);
        assert!(s.chars().all(|c| ALPHANUMERIC.contains(c)));
    }
}
