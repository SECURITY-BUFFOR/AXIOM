//! File storage: local filesystem or S3-compatible buckets, with AES-GCM encryption at rest.
//!
//! Keys are random UUIDs sharded by their first two hex characters (`ab/abcdef...`), so the
//! storage never learns the user-visible file name. [`images`] checks and prepares uploaded pictures.

use std::sync::Arc;

use axiom_crypto::KeyRing;
use bytes::Bytes;
use object_store::path::Path as StorePath;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};

pub mod images;
mod metadata;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("storage backend error: {0}")]
    Backend(#[from] object_store::Error),
    #[error(transparent)]
    Crypto(#[from] axiom_crypto::CryptoError),
    #[error("invalid storage configuration: {0}")]
    Config(String),
    #[error("file not found")]
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    Filesystem,
    S3,
}

#[derive(Clone, Debug)]
pub struct StorageConfig {
    pub backend: Backend,
    /// Filesystem directory, or key prefix inside the bucket.
    pub location: String,
    pub s3_access_key: Option<String>,
    pub s3_secret_key: Option<String>,
    pub s3_session_token: Option<String>,
    pub s3_bucket: Option<String>,
    pub s3_endpoint: Option<String>,
    pub s3_region: Option<String>,
    /// Encrypt objects (archives carry their own encryption and set this to false).
    pub encrypted: bool,
}

/// One logical storage area (images, files, assets, archives).
#[derive(Clone)]
pub struct Storage {
    store: Arc<dyn ObjectStore>,
    prefix: Option<StorePath>,
    ring: Option<Arc<KeyRing>>,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage")
            .field("prefix", &self.prefix)
            .field("encrypted", &self.ring.is_some())
            .finish()
    }
}

impl Storage {
    pub fn from_config(cfg: &StorageConfig, ring: Arc<KeyRing>) -> Result<Self, StorageError> {
        let ring = cfg.encrypted.then_some(ring);
        match cfg.backend {
            Backend::Filesystem => {
                std::fs::create_dir_all(&cfg.location).map_err(|e| {
                    StorageError::Config(format!("cannot create {}: {e}", cfg.location))
                })?;
                let store = object_store::local::LocalFileSystem::new_with_prefix(&cfg.location)?;
                Ok(Self {
                    store: Arc::new(store),
                    prefix: None,
                    ring,
                })
            }
            Backend::S3 => {
                let bucket = cfg
                    .s3_bucket
                    .as_deref()
                    .filter(|b| !b.is_empty())
                    .ok_or_else(|| StorageError::Config("S3 bucket name missing".into()))?;
                let mut b = object_store::aws::AmazonS3Builder::new()
                    .with_bucket_name(bucket)
                    .with_allow_http(true);
                if let Some(k) = &cfg.s3_access_key {
                    b = b.with_access_key_id(k);
                }
                if let Some(k) = &cfg.s3_secret_key {
                    b = b.with_secret_access_key(k);
                }
                if let Some(t) = &cfg.s3_session_token {
                    b = b.with_token(t);
                }
                if let Some(e) = &cfg.s3_endpoint {
                    b = b.with_endpoint(e);
                }
                b = b.with_region(cfg.s3_region.clone().unwrap_or_else(|| "us-east-1".into()));
                if cfg.s3_endpoint.is_some() {
                    b = b.with_virtual_hosted_style_request(false);
                }
                let store = b.build()?;
                let prefix = Some(cfg.location.trim_matches('/'))
                    .filter(|p| !p.is_empty())
                    .map(StorePath::from);
                Ok(Self {
                    store: Arc::new(store),
                    prefix,
                    ring,
                })
            }
        }
    }

    /// In-memory storage for tests.
    pub fn memory(encrypted: Option<Arc<KeyRing>>) -> Self {
        Self {
            store: Arc::new(object_store::memory::InMemory::new()),
            prefix: None,
            ring: encrypted,
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.ring.is_some()
    }

    /// A fresh random key: `ab/abcdef01-....`
    pub fn new_key() -> String {
        let id = uuid::Uuid::new_v4().to_string();
        format!("{}/{}", &id[..2], id)
    }

    fn path(&self, key: &str) -> StorePath {
        match &self.prefix {
            Some(p) => p.clone().join(key.replace('/', "\u{1}")).join(""),
            None => StorePath::from(key),
        }
        .pipe_fix(key, self.prefix.as_ref())
    }

    pub async fn put(&self, key: &str, data: &[u8]) -> Result<(), StorageError> {
        let body = match &self.ring {
            Some(ring) => axiom_crypto::encrypt(ring, data)?,
            None => data.to_vec(),
        };
        self.store
            .put(&self.path(key), PutPayload::from(Bytes::from(body)))
            .await?;
        Ok(())
    }

    /// Store an already-prepared byte stream without touching it (archives encrypted by the caller).
    pub async fn put_raw(&self, key: &str, data: Bytes) -> Result<(), StorageError> {
        self.store
            .put(&self.path(key), PutPayload::from(data))
            .await?;
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>, StorageError> {
        let res = match self.store.get(&self.path(key)).await {
            Ok(r) => r,
            Err(object_store::Error::NotFound { .. }) => return Err(StorageError::NotFound),
            Err(e) => return Err(e.into()),
        };
        let bytes = res.bytes().await?;
        match &self.ring {
            Some(ring) => Ok(axiom_crypto::decrypt(ring, &bytes)?),
            None => Ok(bytes.to_vec()),
        }
    }

    pub async fn get_raw(&self, key: &str) -> Result<Bytes, StorageError> {
        match self.store.get(&self.path(key)).await {
            Ok(r) => Ok(r.bytes().await?),
            Err(object_store::Error::NotFound { .. }) => Err(StorageError::NotFound),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn delete(&self, key: &str) -> Result<(), StorageError> {
        match self.store.delete(&self.path(key)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn exists(&self, key: &str) -> Result<bool, StorageError> {
        match self.store.head(&self.path(key)).await {
            Ok(_) => Ok(true),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

trait PathFix {
    fn pipe_fix(self, key: &str, prefix: Option<&StorePath>) -> StorePath;
}

impl PathFix for StorePath {
    fn pipe_fix(self, key: &str, prefix: Option<&StorePath>) -> StorePath {
        // `child` escapes separators; build the real prefixed path from parts instead.
        match prefix {
            None => self,
            Some(p) => StorePath::from(format!("{}/{}", p.as_ref().trim_matches('/'), key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    fn ring() -> Arc<KeyRing> {
        Arc::new(KeyRing::default().with_key(
            axiom_crypto::EncryptionKey {
                id: "t".into(),
                key: Zeroizing::new([5u8; 32]),
                revoked: false,
            },
            true,
        ))
    }

    #[tokio::test]
    async fn roundtrip_encrypted_memory() {
        let s = Storage::memory(Some(ring()));
        let key = Storage::new_key();
        assert_eq!(key.len(), 39);
        s.put(&key, b"hello").await.unwrap();
        assert!(s.exists(&key).await.unwrap());
        let raw = s.get_raw(&key).await.unwrap();
        assert!(
            axiom_crypto::is_encrypted(&raw),
            "stored bytes must be ciphertext"
        );
        assert_eq!(s.get(&key).await.unwrap(), b"hello");
        s.delete(&key).await.unwrap();
        assert!(matches!(s.get(&key).await, Err(StorageError::NotFound)));
        s.delete(&key).await.unwrap();
    }

    #[tokio::test]
    async fn filesystem_backend() {
        let dir = std::env::temp_dir().join(format!("axiom-storage-test-{}", uuid::Uuid::new_v4()));
        let cfg = StorageConfig {
            backend: Backend::Filesystem,
            location: dir.to_string_lossy().into_owned(),
            s3_access_key: None,
            s3_secret_key: None,
            s3_session_token: None,
            s3_bucket: None,
            s3_endpoint: None,
            s3_region: None,
            encrypted: true,
        };
        let s = Storage::from_config(&cfg, ring()).unwrap();
        let key = Storage::new_key();
        s.put(&key, b"data").await.unwrap();
        assert!(dir.join(&key).exists());
        assert_eq!(s.get(&key).await.unwrap(), b"data");
        let _ = std::fs::remove_dir_all(dir);
    }
}
