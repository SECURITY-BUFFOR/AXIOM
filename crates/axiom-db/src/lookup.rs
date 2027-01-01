//! `lookup_key`: the sealed key of the digests that sealed names and words are found by, and the
//! digests that depend on it (see `axiom_core::lookup`).

use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::DbResult;

pub async fn key<'e>(exec: impl PgExecutor<'e>) -> DbResult<Option<Vec<u8>>> {
    Ok(sqlx::query_scalar("SELECT key FROM lookup_key")
        .fetch_optional(exec)
        .await?)
}

/// Until the end of the transaction nobody else can make a key.
pub async fn lock(tx: &mut PgConnection) -> DbResult<()> {
    sqlx::query("LOCK TABLE lookup_key IN EXCLUSIVE MODE")
        .execute(tx)
        .await?;
    Ok(())
}

pub async fn store(tx: &mut PgConnection, sealed: &[u8]) -> DbResult<()> {
    sqlx::query("INSERT INTO lookup_key (key) VALUES ($1)")
        .bind(sealed)
        .execute(tx)
        .await?;
    Ok(())
}

/// Id, everything the name has to be unique in, and the sealed name.
pub type StoredName = (Uuid, String, Uuid, String, Vec<u8>);

/// Names of the uploaded files, the newest first.
pub async fn file_names(tx: &mut PgConnection) -> DbResult<Vec<StoredName>> {
    Ok(sqlx::query_as(
        "SELECT id, owner_kind, owner_id, kind, name FROM stored_files ORDER BY created DESC, id",
    )
    .fetch_all(tx)
    .await?)
}

pub async fn fieldwork_names(tx: &mut PgConnection) -> DbResult<Vec<(Uuid, Vec<u8>)>> {
    Ok(sqlx::query_as("SELECT id, name FROM fieldwork_items")
        .fetch_all(tx)
        .await?)
}

/// The tables whose names are found by a digest.
#[derive(Clone, Copy, Debug)]
pub enum Names {
    Files,
    Fieldwork,
}

pub async fn set_digests(
    tx: &mut PgConnection,
    names: Names,
    digests: &[(Uuid, Vec<u8>)],
) -> DbResult<()> {
    let table = match names {
        Names::Files => "stored_files",
        Names::Fieldwork => "fieldwork_items",
    };
    let sql = format!(
        "UPDATE {table} t SET name_digest = n.digest \
         FROM unnest($1::uuid[], $2::bytea[]) AS n (id, digest) WHERE t.id = n.id"
    );
    for some in digests.chunks(1000) {
        let (ids, digests): (Vec<Uuid>, Vec<&[u8]>) =
            some.iter().map(|(id, digest)| (*id, &digest[..])).unzip();
        sqlx::query(&sql)
            .bind(ids)
            .bind(digests)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Empties the search index; the periodic task and every search fill it again.
pub async fn forget_index(tx: &mut PgConnection) -> DbResult<()> {
    for sql in [
        "DELETE FROM search_tokens",
        "UPDATE projects SET search_dirty = true",
        "UPDATE finding_templates SET search_dirty = true",
    ] {
        sqlx::query(sql).execute(&mut *tx).await?;
    }
    Ok(())
}
