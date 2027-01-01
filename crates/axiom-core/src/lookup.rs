//! Names and words are stored sealed, so they are found by keyed digests.
//!
//! The key is random and kept, itself sealed, in the database: it comes along with a backup, and
//! `SECRET_KEY` can be changed at any time. It is made when it is first needed; what was found by
//! another key until then gets new digests.

use std::collections::HashSet;
use std::sync::Arc;

use axiom_db::lookup::Names;
use rand::RngCore;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{ApiError, AppContext};

/// The key as far as this process knows it.
#[derive(Clone, Default)]
pub struct LookupKey(Arc<Mutex<Option<Vec<u8>>>>);

impl LookupKey {
    /// After the database was replaced.
    pub(crate) async fn forget(&self) {
        *self.0.lock().await = None;
    }
}

/// What the digests are for: the same text has another digest for every purpose.
#[derive(Clone, Copy, Debug)]
pub enum Purpose {
    FileName,
    FieldworkName,
    Search,
}

/// Makes digests for one purpose.
pub struct Digests(Vec<u8>);

impl Digests {
    fn new(key: &[u8], purpose: Purpose) -> Self {
        let label: &[u8] = match purpose {
            Purpose::FileName => b"file name",
            Purpose::FieldworkName => b"fieldwork name",
            Purpose::Search => b"search",
        };
        Self(axiom_crypto::hash::hmac_sha3_256(key, label))
    }

    pub fn of(&self, content: &[u8]) -> Vec<u8> {
        axiom_crypto::hash::hmac_sha3_256(&self.0, content)
    }

    /// Names of working files are compared ignoring case (`scan.xml` and `Scan.xml` collide).
    pub fn of_fieldwork(&self, name: &str) -> Vec<u8> {
        self.of(name.to_lowercase().as_bytes())
    }
}

pub async fn digests(ctx: &AppContext, purpose: Purpose) -> Result<Digests, ApiError> {
    let mut known = ctx.lookup.0.lock().await;
    let key = match &mut *known {
        Some(key) => key,
        none => none.insert(load_or_make(ctx).await?),
    };
    Ok(Digests::new(key, purpose))
}

/// Before the first request, because it can take a while after an update.
pub async fn prepare(ctx: &AppContext) -> Result<(), ApiError> {
    digests(ctx, Purpose::Search).await.map(drop)
}

async fn load_or_make(ctx: &AppContext) -> Result<Vec<u8>, ApiError> {
    if let Some(sealed) = axiom_db::lookup::key(&ctx.db.pool).await? {
        return Ok(ctx.cipher.dec_bytes(&sealed)?);
    }
    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    axiom_db::lookup::lock(&mut tx).await?;
    if let Some(sealed) = axiom_db::lookup::key(&mut *tx).await? {
        return Ok(ctx.cipher.dec_bytes(&sealed)?);
    }
    let mut key = vec![0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    axiom_db::lookup::store(&mut tx, &ctx.cipher.enc_bytes(&key)?).await?;

    let files = file_digests(
        ctx,
        axiom_db::lookup::file_names(&mut tx).await?,
        &Digests::new(&key, Purpose::FileName),
    );
    axiom_db::lookup::set_digests(&mut tx, Names::Files, &files).await?;
    let digests = Digests::new(&key, Purpose::FieldworkName);
    let items: Vec<(Uuid, Vec<u8>)> = axiom_db::lookup::fieldwork_names(&mut tx)
        .await?
        .into_iter()
        .filter_map(|(id, sealed)| Some((id, digests.of_fieldwork(&readable(ctx, id, &sealed)?))))
        .collect();
    axiom_db::lookup::set_digests(&mut tx, Names::Fieldwork, &items).await?;
    axiom_db::lookup::forget_index(&mut tx).await?;
    tx.commit().await.map_err(axiom_db::DbError::from)?;
    tracing::info!(
        "new lookup key: digests of {} names written",
        files.len() + items.len()
    );
    Ok(key)
}

/// One name that cannot be opened must not stop all others from being found.
fn readable(ctx: &AppContext, id: Uuid, sealed: &[u8]) -> Option<String> {
    ctx.cipher
        .dec_str(sealed)
        .inspect_err(|e| tracing::error!("the name of file {id} cannot be opened: {e}"))
        .ok()
}

fn file_digests(
    ctx: &AppContext,
    names: Vec<axiom_db::lookup::StoredName>,
    digests: &Digests,
) -> Vec<(Uuid, Vec<u8>)> {
    let mut taken = HashSet::new();
    names
        .into_iter()
        .filter_map(|(id, owner_kind, owner, kind, sealed)| {
            let name = readable(ctx, id, &sealed)?;
            let mut digest = digests.of(name.as_bytes());
            // After a change of SECRET_KEY the same name could be stored twice: the newest file
            // is the one that was shown.
            if !taken.insert((owner_kind, owner, kind, digest.clone())) {
                digest = digests.of(format!("{name}\0{id}").as_bytes());
            }
            Some((id, digest))
        })
        .collect()
}
