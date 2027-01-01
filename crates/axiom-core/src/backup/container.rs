//! The encrypted container around a backup.
//!
//! `AXIOMBK1` | 16-byte salt | chunks. The key is PBKDF2-HMAC-SHA256 of `BACKUP_KEY` with the salt.
//! Each chunk is `u32 length | 12-byte nonce | AES-256-GCM ciphertext` of at most 1 MiB plaintext;
//! the associated data binds the chunk number and a final-chunk flag, so reordered, dropped or
//! truncated chunks are detected.

use std::io::{Read, Write};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use sha2::Sha256;

use crate::ApiError;

const MAGIC: &[u8] = b"AXIOMBK1";
const CHUNK: usize = 1024 * 1024;
const PBKDF2_ROUNDS: u32 = 210_000;

fn derive(key: &str, salt: &[u8]) -> Aes256Gcm {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(key.as_bytes(), salt, PBKDF2_ROUNDS, &mut out);
    let cipher = Aes256Gcm::new_from_slice(&out).expect("32-byte key");
    out.iter_mut().for_each(|b| *b = 0);
    cipher
}

fn aad(counter: u64, last: bool) -> [u8; 9] {
    let mut a = [0u8; 9];
    a[..8].copy_from_slice(&counter.to_be_bytes());
    a[8] = u8::from(last);
    a
}

/// Streaming encryptor; call [`EncryptWriter::finish`] to write the final chunk.
pub struct EncryptWriter<W: Write> {
    inner: W,
    cipher: Aes256Gcm,
    buf: Vec<u8>,
    counter: u64,
}

impl<W: Write> EncryptWriter<W> {
    pub fn new(mut inner: W, key: &str) -> std::io::Result<Self> {
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        inner.write_all(MAGIC)?;
        inner.write_all(&salt)?;
        Ok(Self {
            inner,
            cipher: derive(key, &salt),
            buf: Vec::with_capacity(CHUNK),
            counter: 0,
        })
    }

    fn emit(&mut self, last: bool) -> std::io::Result<()> {
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &self.buf,
                    aad: &aad(self.counter, last),
                },
            )
            .map_err(|_| std::io::Error::other("encryption failed"))?;
        self.inner
            .write_all(&((ct.len() + 12) as u32).to_be_bytes())?;
        self.inner.write_all(&nonce)?;
        self.inner.write_all(&ct)?;
        self.buf.clear();
        self.counter += 1;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        self.emit(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for EncryptWriter<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            let take = (CHUNK - self.buf.len()).min(rest.len());
            self.buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.buf.len() == CHUNK {
                self.emit(false)?;
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Decrypt a whole backup stream into `out`.
pub fn decrypt_stream(
    mut input: impl Read,
    key: &str,
    mut out: impl Write,
) -> Result<(), ApiError> {
    let bad = || ApiError::validation("Invalid backup file or wrong BACKUP_KEY");
    let mut header = [0u8; 24];
    input.read_exact(&mut header).map_err(|_| bad())?;
    if &header[..8] != MAGIC {
        return Err(bad());
    }
    let cipher = derive(key, &header[8..]);
    let mut counter = 0u64;
    loop {
        let mut len = [0u8; 4];
        input.read_exact(&mut len).map_err(|_| bad())?;
        let len = u32::from_be_bytes(len) as usize;
        if !(12 + 16..=CHUNK + 12 + 16).contains(&len) {
            return Err(bad());
        }
        let mut chunk = vec![0u8; len];
        input.read_exact(&mut chunk).map_err(|_| bad())?;
        let (nonce, ct) = chunk.split_at(12);
        // A chunk is the last one exactly when it decrypts with the final flag.
        let (plain, last) = match cipher.decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ct,
                aad: &aad(counter, false),
            },
        ) {
            Ok(p) => (p, false),
            Err(_) => (
                cipher
                    .decrypt(
                        Nonce::from_slice(nonce),
                        Payload {
                            msg: ct,
                            aad: &aad(counter, true),
                        },
                    )
                    .map_err(|_| bad())?,
                true,
            ),
        };
        out.write_all(&plain).map_err(ApiError::internal)?;
        counter += 1;
        if last {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_encryption_roundtrip_and_tamper_detection() {
        let data: Vec<u8> = (0..(CHUNK * 2 + 123)).map(|i| (i % 251) as u8).collect();
        let mut w = EncryptWriter::new(Vec::new(), "a-backup-key-of-sufficient-length").unwrap();
        w.write_all(&data).unwrap();
        let enc = w.finish().unwrap();
        let mut out = Vec::new();
        decrypt_stream(&enc[..], "a-backup-key-of-sufficient-length", &mut out).unwrap();
        assert_eq!(out, data);
        assert!(decrypt_stream(&enc[..], "wrong-key-wrong-key-wrong", &mut Vec::new()).is_err());
        // Truncation (dropping the final chunk) is detected.
        let first_len = u32::from_be_bytes(enc[24..28].try_into().unwrap()) as usize;
        assert!(
            decrypt_stream(
                &enc[..24 + 4 + first_len],
                "a-backup-key-of-sufficient-length",
                &mut Vec::new()
            )
            .is_err()
        );
        let mut flipped = enc.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert!(
            decrypt_stream(
                &flipped[..],
                "a-backup-key-of-sufficient-length",
                &mut Vec::new()
            )
            .is_err()
        );
    }
}
