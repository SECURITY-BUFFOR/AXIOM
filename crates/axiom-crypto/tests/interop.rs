//! Containers written by the previous implementation (test key only) must decrypt. Their JSON
//! headers have no spaces, so this also checks that the associated data is taken from the header
//! bytes exactly as stored.

use axiom_crypto::{KeyRing, container};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/interop.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn previous_implementation_containers_decrypt() {
    let f = fixture();
    let ring = KeyRing::from_env(
        Some(&f["encryption_keys"].to_string()),
        f["default_key_id"].as_str().map(str::to_string),
        false,
    )
    .unwrap();
    let vectors = f["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for (i, v) in vectors.iter().enumerate() {
        let plain = STANDARD
            .decode(v["plaintext_b64"].as_str().unwrap())
            .unwrap();
        let sealed = STANDARD
            .decode(v["container_b64"].as_str().unwrap())
            .unwrap();
        assert!(container::is_encrypted(&sealed), "vector {i}");
        let nul = sealed.iter().position(|b| *b == 0).unwrap();
        assert!(
            !sealed[4..nul].contains(&b' '),
            "vector {i}: fixture header expected without spaces"
        );

        assert_eq!(
            container::decrypt(&ring, &sealed).unwrap(),
            plain,
            "vector {i}"
        );

        // Re-spacing the stored header (same JSON meaning) must break authentication.
        let spaced = String::from_utf8(sealed[4..nul].to_vec())
            .unwrap()
            .replace("\",\"", "\", \"");
        let mut t = sealed[..4].to_vec();
        t.extend_from_slice(spaced.as_bytes());
        t.extend_from_slice(&sealed[nul..]);
        assert!(container::decrypt(&ring, &t).is_err(), "respaced {i}");
    }
}
