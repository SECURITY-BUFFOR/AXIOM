//! Streaming encryption and decryption of the container format for large files.
//!
//! The container has one GCM tag at the very end, covering the whole ciphertext. Plaintext
//! therefore cannot be *authenticated* before the last byte has been read, whatever the API.
//! This module processes data in chunks of [`CHUNK_SIZE`] bytes in bounded memory and makes
//! the authentication point explicit:
//!
//! * [`EncryptWriter`] encrypts everything written to it and appends the tag in
//!   [`EncryptWriter::finish`]. Dropping it without `finish` leaves a container without a
//!   valid tag, which never decrypts.
//! * [`DecryptReader`] yields plaintext as it goes, with two guarantees: it only returns
//!   `Ok(0)` (end of data) after the tag has been verified, and it withholds the final chunk of
//!   plaintext (at least the last byte) until then. A consumer can thus never hold the
//!   *complete* plaintext without successful authentication, but bytes returned earlier are
//!   **provisional**: if a later `read` fails (tag mismatch, truncation), everything returned so
//!   far must be discarded. Treat the output as final only after reading to `Ok(0)`.
//! * [`decrypt_stream`] copies into a writer and returns `Ok` only after verification; the
//!   writer may already hold provisional bytes when it returns an error, so write to something
//!   you can throw away (a temporary file, a buffer), never straight to a client.
//! * [`decrypt_file`] / [`encrypt_file`] are the safe default for files: they write to a
//!   temporary file next to the destination and rename it into place only after success, so
//!   the destination never contains unauthenticated or partial data.
//!
//! Plaintext pass-through follows the key ring: with fallback enabled and no usable default key the
//! writer writes plaintext, and data without the magic is read unchanged; otherwise errors.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use zeroize::{Zeroize, Zeroizing};

use crate::CryptoError;
use crate::container::{Header, MAGIC, MAX_HEADER_LEN, TAG_LEN};
use crate::gcm::GcmState;
use crate::keyring::KeyRing;

/// Bytes processed per step.
pub const CHUNK_SIZE: usize = 64 * 1024;

/// Wrap a crypto error for the `Read`/`Write` traits; I/O errors pass through unchanged.
fn io_err(e: CryptoError) -> io::Error {
    match e {
        CryptoError::Io(e) => e,
        other => io::Error::new(ErrorKind::InvalidData, other),
    }
}

/// Recover the crypto error from an `io::Error` produced by this module.
fn crypto_err(e: io::Error) -> CryptoError {
    if e.get_ref().is_some_and(|inner| inner.is::<CryptoError>()) {
        let inner = e.into_inner().expect("checked above");
        return *inner.downcast::<CryptoError>().expect("checked above");
    }
    CryptoError::Io(e)
}

/// Read until `buf` is full or the input ends; returns the number of bytes read.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn read_some(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match r.read(buf) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Encryption

/// A writer that encrypts into `W` with the ring's default key (or passes plaintext through
/// when the ring has no default key and plaintext fallback is enabled).
///
/// Call [`EncryptWriter::finish`] to write the tag; without it the output is invalid.
pub struct EncryptWriter<W: Write> {
    inner: Option<W>,
    /// `None` in plaintext pass-through mode.
    state: Option<GcmState>,
    scratch: Vec<u8>,
    broken: bool,
}

impl<W: Write> EncryptWriter<W> {
    /// Start a container: writes magic, header and separator immediately.
    pub fn new(ring: &KeyRing, mut inner: W) -> Result<Self, CryptoError> {
        let state = match ring.encryption_key()? {
            None => None,
            Some(key) => {
                let header = Header::fresh(&key.id);
                // The whole prefix (magic, header, separator) is the associated data.
                let prefix = Header::prefix_bytes(&header.to_json());
                let state = GcmState::new(&key.key, &header.nonce, &prefix)?;
                inner.write_all(&prefix)?;
                Some(state)
            }
        };
        Ok(Self {
            inner: Some(inner),
            state,
            scratch: Vec::new(),
            broken: false,
        })
    }

    /// True when data is written unencrypted (plaintext fallback, no default key).
    pub fn is_plaintext(&self) -> bool {
        self.state.is_none()
    }

    /// Write the tag, flush, and return the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        if self.broken {
            return Err(io::Error::other(
                "encryption stream is unusable after an earlier write error",
            ));
        }
        let mut inner = self
            .inner
            .take()
            .expect("inner writer present until finish");
        if let Some(state) = self.state.take() {
            inner.write_all(&state.tag())?;
        }
        inner.flush()?;
        Ok(inner)
    }
}

impl<W: Write> Write for EncryptWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.broken {
            return Err(io::Error::other(
                "encryption stream is unusable after an earlier write error",
            ));
        }
        let inner = self
            .inner
            .as_mut()
            .expect("inner writer present until finish");
        let Some(state) = self.state.as_mut() else {
            return inner.write(buf);
        };
        let n = buf.len().min(CHUNK_SIZE);
        self.scratch.clear();
        self.scratch.extend_from_slice(&buf[..n]);
        // The GCM state has advanced once encrypted; a failed inner write cannot be retried.
        let result = state
            .encrypt(&mut self.scratch)
            .map_err(io_err)
            .and_then(|()| inner.write_all(&self.scratch));
        self.scratch.zeroize();
        if let Err(e) = result {
            self.broken = true;
            return Err(e);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.inner.as_mut() {
            Some(w) => w.flush(),
            None => Ok(()),
        }
    }
}

impl<W: Write> Drop for EncryptWriter<W> {
    fn drop(&mut self) {
        self.scratch.zeroize();
    }
}

// ---------------------------------------------------------------------------------------------
// Decryption

enum Mode {
    /// Data without the magic, read unchanged (fallback enabled). `prefix` holds the bytes
    /// already consumed while looking for the magic.
    Plain {
        prefix: Vec<u8>,
        pos: usize,
    },
    Sealed(Box<Sealed>),
}

struct Sealed {
    /// `None` once the tag has been checked.
    state: Option<GcmState>,
    /// Ciphertext read but not yet decrypted; its last `TAG_LEN` bytes may be the tag.
    pending: Vec<u8>,
    /// Plaintext known not to be the final segment, being handed out.
    ready: Zeroizing<Vec<u8>>,
    ready_pos: usize,
    /// Most recently decrypted segment; withheld until more ciphertext follows it or the tag
    /// verifies.
    held: Zeroizing<Vec<u8>>,
    scratch: Vec<u8>,
    verified: bool,
    failed: bool,
}

/// A reader that decrypts a container from `R` (see the module docs for when its output is
/// final).
pub struct DecryptReader<R: Read> {
    inner: R,
    mode: Mode,
    key_id: Option<String>,
}

impl<R: Read> DecryptReader<R> {
    /// Read and check the header. Fails early for plaintext without fallback, a corrupt
    /// header, an unsupported cipher or nonce, or an unknown key id.
    pub fn new(ring: &KeyRing, mut inner: R) -> Result<Self, CryptoError> {
        let mut magic = [0u8; 4];
        let n = read_full(&mut inner, &mut magic)?;
        if magic[..n] != MAGIC[..] {
            if !ring.plaintext_fallback() {
                return Err(CryptoError::PlaintextNotAllowed);
            }
            return Ok(Self {
                inner,
                mode: Mode::Plain {
                    prefix: magic[..n].to_vec(),
                    pos: 0,
                },
                key_id: None,
            });
        }

        // Header: read in small steps until the separator, keeping what follows it.
        let mut head = Vec::new();
        let mut step = [0u8; 1024];
        let sep = loop {
            if let Some(i) = head.iter().position(|b| *b == 0) {
                break i;
            }
            if head.len() > MAX_HEADER_LEN {
                return Err(CryptoError::CorruptHeader);
            }
            let k = read_some(&mut inner, &mut step)?;
            if k == 0 {
                return Err(CryptoError::CorruptHeader);
            }
            head.extend_from_slice(&step[..k]);
        };
        if sep > MAX_HEADER_LEN {
            return Err(CryptoError::CorruptHeader);
        }
        let json = &head[..sep];
        let header = Header::parse(json)?;
        let key = ring
            .key(&header.key_id)
            .ok_or_else(|| CryptoError::UnknownKey(header.key_id.clone()))?;
        // Associated data: magic, JSON header and separator, exactly as read.
        let mut prefix = Vec::with_capacity(MAGIC.len() + sep + 1);
        prefix.extend_from_slice(&MAGIC);
        prefix.extend_from_slice(&head[..=sep]);
        let state = GcmState::new(&key.key, &header.nonce, &prefix)?;
        let pending = head[sep + 1..].to_vec();
        Ok(Self {
            inner,
            mode: Mode::Sealed(Box::new(Sealed {
                state: Some(state),
                pending,
                ready: Zeroizing::new(Vec::new()),
                ready_pos: 0,
                held: Zeroizing::new(Vec::new()),
                scratch: vec![0u8; CHUNK_SIZE],
                verified: false,
                failed: false,
            })),
            key_id: Some(header.key_id),
        })
    }

    /// True when the input had no container magic and is passed through unchanged.
    pub fn is_plaintext(&self) -> bool {
        matches!(self.mode, Mode::Plain { .. })
    }

    /// Key id from the header (`None` for plaintext).
    pub fn key_id(&self) -> Option<&str> {
        self.key_id.as_deref()
    }

    /// True once the tag has been verified (always true for plaintext pass-through, which has
    /// nothing to verify).
    pub fn is_verified(&self) -> bool {
        match &self.mode {
            Mode::Plain { .. } => true,
            Mode::Sealed(s) => s.verified,
        }
    }
}

impl Sealed {
    fn fail(&mut self, e: CryptoError) -> io::Error {
        self.failed = true;
        self.state = None;
        self.held.zeroize();
        self.held.clear();
        self.ready.zeroize();
        self.ready.clear();
        self.ready_pos = 0;
        self.pending.clear();
        io_err(e)
    }

    /// Read more ciphertext and advance; afterwards either `ready` has data, or the stream is
    /// verified, or an error is returned.
    fn advance(&mut self, inner: &mut impl Read) -> io::Result<()> {
        let n = match read_some(inner, &mut self.scratch) {
            Ok(n) => n,
            Err(e) => return Err(self.fail(CryptoError::Io(e))),
        };
        if n == 0 {
            // End of input: the last TAG_LEN bytes are the tag.
            if self.pending.len() < TAG_LEN {
                return Err(self.fail(CryptoError::Truncated));
            }
            let tag = self.pending.split_off(self.pending.len() - TAG_LEN);
            let mut last = std::mem::take(&mut self.pending);
            let mut state = self.state.take().expect("state present until verified");
            if let Err(e) = state.decrypt(&mut last) {
                return Err(self.fail(e));
            }
            self.held.extend_from_slice(&last);
            last.zeroize();
            if let Err(e) = state.verify(&tag) {
                return Err(self.fail(e));
            }
            self.verified = true;
            self.ready = std::mem::take(&mut self.held);
            self.ready_pos = 0;
            return Ok(());
        }
        self.pending.extend_from_slice(&self.scratch[..n]);
        if self.pending.len() > TAG_LEN {
            let take = self.pending.len() - TAG_LEN;
            let mut segment = Zeroizing::new(self.pending.drain(..take).collect::<Vec<u8>>());
            let state = self.state.as_mut().expect("state present until verified");
            if let Err(e) = state.decrypt(&mut segment) {
                return Err(self.fail(e));
            }
            // More ciphertext followed the held segment, so it is not the final one.
            self.ready = std::mem::replace(&mut self.held, segment);
            self.ready_pos = 0;
        }
        Ok(())
    }
}

impl<R: Read> Read for DecryptReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match &mut self.mode {
            Mode::Plain { prefix, pos } => {
                if *pos < prefix.len() {
                    let n = (prefix.len() - *pos).min(buf.len());
                    buf[..n].copy_from_slice(&prefix[*pos..*pos + n]);
                    *pos += n;
                    return Ok(n);
                }
                self.inner.read(buf)
            }
            Mode::Sealed(s) => loop {
                if s.failed {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "decryption failed earlier; discard all data read from this stream",
                    ));
                }
                if s.ready_pos < s.ready.len() {
                    let n = (s.ready.len() - s.ready_pos).min(buf.len());
                    buf[..n].copy_from_slice(&s.ready[s.ready_pos..s.ready_pos + n]);
                    s.ready_pos += n;
                    return Ok(n);
                }
                if s.verified {
                    return Ok(0);
                }
                s.advance(&mut self.inner)?;
            },
        }
    }
}

impl<R: Read> Drop for DecryptReader<R> {
    fn drop(&mut self) {
        if let Mode::Sealed(s) = &mut self.mode {
            s.scratch.zeroize();
            s.pending.zeroize();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Convenience functions

fn pump(reader: &mut impl Read, writer: &mut impl Write) -> io::Result<u64> {
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut total = 0u64;
    let result = loop {
        match read_some(reader, &mut buf) {
            Ok(0) => break Ok(total),
            Ok(n) => {
                if let Err(e) = writer.write_all(&buf[..n]) {
                    break Err(e);
                }
                total += n as u64;
            }
            Err(e) => break Err(e),
        }
    };
    buf.zeroize();
    result
}

/// Encrypt everything from `reader` into `writer` and return the writer (flushed).
pub fn encrypt_stream<R: Read, W: Write>(
    ring: &KeyRing,
    mut reader: R,
    writer: W,
) -> Result<W, CryptoError> {
    let mut enc = EncryptWriter::new(ring, writer)?;
    pump(&mut reader, &mut enc).map_err(crypto_err)?;
    enc.finish().map_err(crypto_err)
}

/// Decrypt everything from `reader` into `writer`; returns the number of plaintext bytes
/// after the tag has been verified.
///
/// **The writer receives provisional plaintext.** Only an `Ok` return means it is authentic
/// and complete; on `Err` discard whatever was written. Use [`decrypt_file`] when the target
/// is a file.
pub fn decrypt_stream<R: Read, W: Write>(
    ring: &KeyRing,
    reader: R,
    mut writer: W,
) -> Result<u64, CryptoError> {
    let mut dec = DecryptReader::new(ring, reader)?;
    let n = pump(&mut dec, &mut writer).map_err(crypto_err)?;
    writer.flush()?;
    Ok(n)
}

/// A temporary file in the destination's directory, removed on drop unless persisted.
struct TempFile {
    path: PathBuf,
    keep: bool,
}

impl TempFile {
    fn create(dest: &Path) -> io::Result<(Self, File)> {
        let dir = match dest.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output".into());
        loop {
            let path = dir.join(format!(".{name}.{}.part", crate::hash::random_hex(6)));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => return Ok((Self { path, keep: false }, f)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn persist(mut self, dest: &Path) -> io::Result<()> {
        fs::rename(&self.path, dest)?;
        self.keep = true;
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Encrypt the file `src` into `dest`. `dest` is replaced atomically and only on success.
pub fn encrypt_file(ring: &KeyRing, src: &Path, dest: &Path) -> Result<(), CryptoError> {
    let input = File::open(src)?;
    let (tmp, file) = TempFile::create(dest)?;
    let writer = encrypt_stream(ring, input, BufWriter::with_capacity(CHUNK_SIZE, file))?;
    let file = writer.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    drop(file);
    tmp.persist(dest)?;
    Ok(())
}

/// Decrypt the file `src` into `dest`, returning the plaintext length. Plaintext is written
/// to a temporary file and renamed to `dest` only after the tag has been verified, so `dest`
/// never contains unauthenticated data; on failure the temporary file is removed.
pub fn decrypt_file(ring: &KeyRing, src: &Path, dest: &Path) -> Result<u64, CryptoError> {
    let input = File::open(src)?;
    let (tmp, file) = TempFile::create(dest)?;
    let mut writer = BufWriter::with_capacity(CHUNK_SIZE, file);
    let n = decrypt_stream(ring, input, &mut writer)?;
    let file = writer.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    drop(file);
    tmp.persist(dest)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, NONCE_LEN};
    use crate::keyring::EncryptionKey;
    use std::io::Cursor;

    fn ring() -> KeyRing {
        KeyRing::default().with_key(EncryptionKey::new("s1", [0x11u8; 32]), true)
    }

    fn data(len: usize) -> Vec<u8> {
        let mut x: u32 = 0x1234_5678;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    /// A reader returning at most `max` bytes per call, to exercise odd boundaries.
    struct Dribble<R> {
        inner: R,
        max: usize,
    }
    impl<R: Read> Read for Dribble<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.max);
            self.inner.read(&mut buf[..n])
        }
    }

    fn enc(r: &KeyRing, plain: &[u8]) -> Vec<u8> {
        encrypt_stream(r, Cursor::new(plain), Vec::new()).unwrap()
    }

    fn dec(r: &KeyRing, c: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut out = Vec::new();
        decrypt_stream(r, Cursor::new(c), &mut out)?;
        Ok(out)
    }

    #[test]
    fn small_round_trips_and_interop_with_one_shot() {
        let r = ring();
        for len in [0usize, 1, 15, 16, 17, 1000] {
            let plain = data(len);
            let c = enc(&r, &plain);
            assert_eq!(c.len(), container::encrypt(&r, &plain).unwrap().len());
            assert_eq!(container::decrypt(&r, &c).unwrap(), plain, "len {len}");
            assert_eq!(dec(&r, &c).unwrap(), plain);
            let one_shot = container::encrypt(&r, &plain).unwrap();
            assert_eq!(dec(&r, &one_shot).unwrap(), plain);
            let h = container::inspect(&c).unwrap().unwrap();
            assert_eq!((h.key_id.as_str(), h.nonce.len()), ("s1", NONCE_LEN));
        }
    }

    #[test]
    fn multi_megabyte_round_trip_with_odd_chunking() {
        let r = ring();
        let plain = data(5 * 1024 * 1024 + 123);
        // Write in irregular pieces.
        let mut w = EncryptWriter::new(&r, Vec::new()).unwrap();
        let mut pos = 0;
        for step in [1usize, 70_000, 3, 65_536, 200_001].iter().cycle() {
            if pos >= plain.len() {
                break;
            }
            let end = (pos + step).min(plain.len());
            w.write_all(&plain[pos..end]).unwrap();
            pos = end;
        }
        let c = w.finish().unwrap();
        assert_eq!(container::decrypt(&r, &c).unwrap(), plain);

        // Read through a reader that delivers odd-sized pieces.
        let mut dr = DecryptReader::new(
            &r,
            Dribble {
                inner: Cursor::new(&c),
                max: 7_777,
            },
        )
        .unwrap();
        let mut out = Vec::new();
        let mut buf = vec![0u8; 3_001];
        loop {
            let n = dr.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        assert!(dr.is_verified());
        assert_eq!(out, plain);
    }

    #[test]
    fn sixteen_byte_nonce_streams() {
        let key = [0x11u8; 32];
        let nonce = [0xA5u8; 16];
        let plain = data(200_000);
        let header = container::Header {
            key_id: "s1".into(),
            nonce: nonce.to_vec(),
        };
        let mut c = container::Header::prefix_bytes(&header.to_json());
        let mut st = GcmState::new(&key, &nonce, &c).unwrap();
        let mut body = plain.clone();
        st.encrypt(&mut body).unwrap();
        c.extend_from_slice(&body);
        c.extend_from_slice(&st.tag());
        assert_eq!(dec(&ring(), &c).unwrap(), plain);
        assert_eq!(container::decrypt(&ring(), &c).unwrap(), plain);
    }

    #[test]
    fn tampering_and_truncation_fail_and_final_bytes_are_withheld() {
        let r = ring();
        let plain = data(300_000);
        let c = enc(&r, &plain);
        let nul = c.iter().position(|b| *b == 0).unwrap();

        for (what, pos) in [
            ("header", 10),
            ("first ciphertext byte", nul + 1),
            ("middle ciphertext", nul + 150_000),
            ("last ciphertext byte", c.len() - TAG_LEN - 1),
            ("tag", c.len() - 1),
        ] {
            let mut t = c.clone();
            t[pos] ^= 0x04;
            assert!(dec(&r, &t).is_err(), "{what} tamper accepted");
            // A reader never hands out the full plaintext before failing.
            if let Ok(mut dr) = DecryptReader::new(&r, Cursor::new(&t)) {
                let mut got = Vec::new();
                let err = dr.read_to_end(&mut got).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData, "{what}");
                assert!(got.len() < plain.len(), "{what}: all plaintext released");
                assert!(dr.read(&mut [0u8; 10]).is_err(), "error must be sticky");
            }
        }
        for cut in [
            1,
            5,
            nul,
            nul + 1,
            nul + 10,
            c.len() - TAG_LEN - 1,
            c.len() - 8,
            c.len() - 1,
        ] {
            assert!(dec(&r, &c[..cut]).is_err(), "truncated to {cut} accepted");
        }
        assert!(matches!(
            dec(&r, &c[..nul + 1 + 5]),
            Err(CryptoError::Truncated)
        ));
        assert!(matches!(
            dec(&r, &c[..c.len() - 1]),
            Err(CryptoError::AuthTagFailed)
        ));
    }

    #[test]
    fn unfinished_writer_output_is_rejected() {
        let r = ring();
        let mut sink = Vec::new();
        {
            let mut w = EncryptWriter::new(&r, &mut sink).unwrap();
            w.write_all(&data(100_000)).unwrap();
            // dropped without finish()
        }
        assert!(dec(&r, &sink).is_err());
    }

    #[test]
    fn keys_revocation_and_fallback() {
        let c = enc(&ring(), b"stream me");
        let other = KeyRing::default().with_key(EncryptionKey::new("s2", [2u8; 32]), true);
        assert!(matches!(dec(&other, &c), Err(CryptoError::UnknownKey(id)) if id == "s1"));

        let revoked_ring =
            KeyRing::default().with_key(EncryptionKey::new("s1", [0x11u8; 32]).revoked(true), true);
        assert_eq!(dec(&revoked_ring, &c).unwrap(), b"stream me");
        assert!(matches!(
            EncryptWriter::new(&revoked_ring, Vec::new()),
            Err(CryptoError::RevokedKeyEncrypt(_))
        ));

        // Plaintext input.
        assert!(matches!(
            dec(&ring(), b"plain bytes"),
            Err(CryptoError::PlaintextNotAllowed)
        ));
        let fb = ring().with_plaintext_fallback(true);
        assert_eq!(dec(&fb, b"plain bytes").unwrap(), b"plain bytes");
        assert_eq!(dec(&fb, b"ab").unwrap(), b"ab");
        assert_eq!(dec(&fb, b"").unwrap(), b"");
        let dr = DecryptReader::new(&fb, Cursor::new(b"xyz")).unwrap();
        assert!(dr.is_plaintext() && dr.key_id().is_none());

        // Plaintext output when there is no key.
        let keyless = KeyRing::default();
        assert!(matches!(
            encrypt_stream(&keyless, Cursor::new(b"x"), Vec::new()),
            Err(CryptoError::NoKeyForEncryption)
        ));
        let keyless = keyless.with_plaintext_fallback(true);
        let w = EncryptWriter::new(&keyless, Vec::new()).unwrap();
        assert!(w.is_plaintext());
        assert_eq!(
            encrypt_stream(&keyless, Cursor::new(b"x"), Vec::new()).unwrap(),
            b"x"
        );
    }

    #[test]
    fn files_are_replaced_only_after_verification() {
        let dir = std::env::temp_dir().join(format!(
            "axiom-crypto-stream-{}",
            crate::hash::random_hex(6)
        ));
        fs::create_dir_all(&dir).unwrap();
        let r = ring();
        let plain = data(2 * 1024 * 1024 + 5);
        let src = dir.join("plain.bin");
        let sealed = dir.join("sealed.bin");
        let back = dir.join("back.bin");
        fs::write(&src, &plain).unwrap();

        encrypt_file(&r, &src, &sealed).unwrap();
        assert!(container::is_encrypted(&fs::read(&sealed).unwrap()));
        assert_eq!(
            decrypt_file(&r, &sealed, &back).unwrap(),
            plain.len() as u64
        );
        assert_eq!(fs::read(&back).unwrap(), plain);

        // Tampered input: destination keeps its old content, no temporary files remain.
        let mut bad = fs::read(&sealed).unwrap();
        let n = bad.len();
        bad[n - 20] ^= 1;
        let bad_path = dir.join("bad.bin");
        fs::write(&bad_path, &bad).unwrap();
        fs::write(&back, b"previous").unwrap();
        assert!(matches!(
            decrypt_file(&r, &bad_path, &back),
            Err(CryptoError::AuthTagFailed)
        ));
        assert_eq!(fs::read(&back).unwrap(), b"previous");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty());
        let fresh = dir.join("never.bin");
        assert!(decrypt_file(&r, &bad_path, &fresh).is_err());
        assert!(!fresh.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
