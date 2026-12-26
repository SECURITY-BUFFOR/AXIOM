//! Incremental AES-256-GCM (NIST SP 800-38D) built from the RustCrypto `aes`, `ctr` and
//! `ghash` primitives.
//!
//! The container format carries a single GCM tag over the whole ciphertext, so large files
//! cannot be split into independently authenticated chunks. This module therefore keeps the
//! GCM state (CTR keystream position and running GHASH) between calls, which lets the
//! streaming reader/writer in [`crate::stream`] process arbitrarily large inputs in bounded
//! memory. The one-shot functions in [`crate::container`] use the `aes-gcm` crate directly;
//! tests check that both paths produce identical bytes.

use aes::Aes256;
use aes::cipher::{BlockEncrypt, InnerIvInit, KeyInit, StreamCipher};
use ctr::{Ctr32BE, CtrCore};
use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

use crate::CryptoError;

/// GCM block and tag size in bytes.
pub(crate) const BLOCK: usize = 16;

/// Largest plaintext GCM allows under one nonce: 2^32 - 2 counter blocks of 16 bytes
/// (SP 800-38D: 2^39 - 256 bits).
pub(crate) const MAX_PLAINTEXT: u64 = ((1u64 << 32) - 2) * BLOCK as u64;

/// Nonce lengths the container format accepts. New data always uses 12 bytes.
pub(crate) fn nonce_len_supported(len: usize) -> bool {
    len == 12 || len == 16
}

/// Running AES-256-GCM state for one message.
pub(crate) struct GcmState {
    keystream: Ctr32BE<Aes256>,
    ghash: GHash,
    /// `E_K(J0)`, XORed into the GHASH output to form the tag.
    tag_mask: [u8; BLOCK],
    /// Ciphertext bytes not yet fed to GHASH because they do not fill a block.
    partial: [u8; BLOCK],
    partial_len: usize,
    aad_len: u64,
    text_len: u64,
}

impl GcmState {
    /// Start a message. `nonce` must be 12 or 16 bytes; `aad` is authenticated, not encrypted.
    pub(crate) fn new(key: &[u8; 32], nonce: &[u8], aad: &[u8]) -> Result<Self, CryptoError> {
        if !nonce_len_supported(nonce.len()) {
            return Err(CryptoError::UnsupportedNonce(nonce.len()));
        }
        let aes = Aes256::new(key.into());

        let mut h = [0u8; BLOCK];
        aes.encrypt_block((&mut h).into());

        // Pre-counter block J0: nonce || 0^31 || 1 for 96-bit nonces, otherwise
        // GHASH_H(nonce padded to a block || 0^64 || bit length of the nonce as u64).
        let mut j0 = [0u8; BLOCK];
        if nonce.len() == 12 {
            j0[..12].copy_from_slice(nonce);
            j0[15] = 1;
        } else {
            let mut g = GHash::new((&h).into());
            g.update_padded(nonce);
            let mut len_block = [0u8; BLOCK];
            len_block[8..].copy_from_slice(&((nonce.len() as u64) * 8).to_be_bytes());
            g.update_padded(&len_block);
            j0.copy_from_slice(&g.finalize());
        }

        let mut tag_mask = j0;
        aes.encrypt_block((&mut tag_mask).into());

        // Data blocks start at inc32(J0).
        let mut first = j0;
        let ctr = u32::from_be_bytes([j0[12], j0[13], j0[14], j0[15]]).wrapping_add(1);
        first[12..].copy_from_slice(&ctr.to_be_bytes());
        let keystream = Ctr32BE::<Aes256>::from_core(CtrCore::inner_iv_init(aes, (&first).into()));

        let mut ghash = GHash::new((&h).into());
        ghash.update_padded(aad);
        h.zeroize();
        j0.zeroize();
        first.zeroize();

        Ok(Self {
            keystream,
            ghash,
            tag_mask,
            partial: [0u8; BLOCK],
            partial_len: 0,
            aad_len: aad.len() as u64,
            text_len: 0,
        })
    }

    fn reserve(&mut self, n: usize) -> Result<(), CryptoError> {
        let total = self
            .text_len
            .checked_add(n as u64)
            .filter(|t| *t <= MAX_PLAINTEXT)
            .ok_or(CryptoError::DataTooLarge)?;
        self.text_len = total;
        Ok(())
    }

    /// Feed ciphertext to GHASH without padding between calls.
    fn absorb(&mut self, mut data: &[u8]) {
        if self.partial_len > 0 {
            let take = (BLOCK - self.partial_len).min(data.len());
            self.partial[self.partial_len..self.partial_len + take].copy_from_slice(&data[..take]);
            self.partial_len += take;
            data = &data[take..];
            if self.partial_len < BLOCK {
                return;
            }
            self.ghash.update_padded(&self.partial);
            self.partial_len = 0;
        }
        let whole = data.len() - data.len() % BLOCK;
        if whole > 0 {
            // A multiple of the block size: `update_padded` adds no padding here.
            self.ghash.update_padded(&data[..whole]);
        }
        let rest = &data[whole..];
        self.partial[..rest.len()].copy_from_slice(rest);
        self.partial_len = rest.len();
    }

    /// Encrypt `buf` in place (the next bytes of the message).
    pub(crate) fn encrypt(&mut self, buf: &mut [u8]) -> Result<(), CryptoError> {
        self.reserve(buf.len())?;
        self.keystream
            .try_apply_keystream(buf)
            .map_err(|_| CryptoError::DataTooLarge)?;
        self.absorb(buf);
        Ok(())
    }

    /// Decrypt `buf` in place (the next bytes of the message). The result is unauthenticated
    /// until [`GcmState::verify`] succeeds.
    pub(crate) fn decrypt(&mut self, buf: &mut [u8]) -> Result<(), CryptoError> {
        self.reserve(buf.len())?;
        self.absorb(buf);
        self.keystream
            .try_apply_keystream(buf)
            .map_err(|_| CryptoError::DataTooLarge)?;
        Ok(())
    }

    /// Finish the message and return the 16-byte tag.
    pub(crate) fn tag(mut self) -> [u8; BLOCK] {
        if self.partial_len > 0 {
            let n = self.partial_len;
            self.ghash.update_padded(&self.partial[..n]);
        }
        let mut lens = [0u8; BLOCK];
        lens[..8].copy_from_slice(&(self.aad_len * 8).to_be_bytes());
        lens[8..].copy_from_slice(&(self.text_len * 8).to_be_bytes());
        // `GcmState` implements `Drop`, so the hasher is finished from a copy.
        let mut g = self.ghash.clone();
        g.update_padded(&lens);
        let mut s: [u8; BLOCK] = g.finalize().into();
        for (a, b) in s.iter_mut().zip(self.tag_mask.iter()) {
            *a ^= b;
        }
        s
    }

    /// Finish the message and compare the tag in constant time.
    pub(crate) fn verify(self, expected: &[u8]) -> Result<(), CryptoError> {
        let mut tag = self.tag();
        let ok = expected.len() == BLOCK && bool::from(tag.ct_eq(expected));
        tag.zeroize();
        if ok {
            Ok(())
        } else {
            Err(CryptoError::AuthTagFailed)
        }
    }
}

impl Drop for GcmState {
    fn drop(&mut self) {
        self.tag_mask.zeroize();
        self.partial.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::AeadInPlace;
    use aes_gcm::aead::consts::U16;
    use aes_gcm::{Aes256Gcm, AesGcm, Nonce};

    type Aes256Gcm16 = AesGcm<Aes256, U16>;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Published GCM test cases for AES-256 with an all-zero key and nonce.
    #[test]
    fn known_answers_zero_key() {
        let key = [0u8; 32];
        let nonce = [0u8; 12];
        let st = GcmState::new(&key, &nonce, b"").unwrap();
        assert_eq!(st.tag().to_vec(), hex("530f8afbc74536b9a963b4f1c4cb738b"));

        let mut st = GcmState::new(&key, &nonce, b"").unwrap();
        let mut buf = [0u8; 16];
        st.encrypt(&mut buf).unwrap();
        assert_eq!(buf.to_vec(), hex("cea7403d4d606b6e074ec5d3baf39d18"));
        assert_eq!(st.tag().to_vec(), hex("d0d1c8a799996bf0265b98b5d48ab919"));
    }

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 + 7) as u8).collect()
    }

    /// Incremental processing with odd split points equals the `aes-gcm` crate's one-shot result.
    #[test]
    fn matches_aes_gcm_crate_for_both_nonce_sizes() {
        let key = [0x42u8; 32];
        let aad = b"{\"some\": \"header\"}";
        for len in [0usize, 1, 15, 16, 17, 100, 4096 + 3] {
            let plain = sample(len);
            for nonce_len in [12usize, 16] {
                let nonce: Vec<u8> = (0..nonce_len as u8).collect();
                let mut expected = plain.clone();
                let expected_tag = if nonce_len == 12 {
                    Aes256Gcm::new((&key).into())
                        .encrypt_in_place_detached(Nonce::from_slice(&nonce), aad, &mut expected)
                        .unwrap()
                } else {
                    Aes256Gcm16::new((&key).into())
                        .encrypt_in_place_detached(
                            aes_gcm::Nonce::<U16>::from_slice(&nonce),
                            aad,
                            &mut expected,
                        )
                        .unwrap()
                };

                let mut st = GcmState::new(&key, &nonce, aad).unwrap();
                let mut out = plain.clone();
                let mut pos = 0;
                for step in [1usize, 5, 16, 3, 40, 7].iter().cycle() {
                    if pos >= out.len() {
                        break;
                    }
                    let end = (pos + step).min(out.len());
                    st.encrypt(&mut out[pos..end]).unwrap();
                    pos = end;
                }
                assert_eq!(out, expected, "ciphertext len={len} nonce={nonce_len}");
                assert_eq!(st.tag().as_slice(), expected_tag.as_slice());

                let mut st = GcmState::new(&key, &nonce, aad).unwrap();
                let mut back = out.clone();
                for chunk in back.chunks_mut(9) {
                    st.decrypt(chunk).unwrap();
                }
                assert_eq!(back, plain);
                st.verify(&expected_tag).unwrap();
            }
        }
    }

    #[test]
    fn rejects_other_nonce_sizes() {
        assert!(matches!(
            GcmState::new(&[0u8; 32], &[0u8; 8], b""),
            Err(CryptoError::UnsupportedNonce(8))
        ));
    }
}
