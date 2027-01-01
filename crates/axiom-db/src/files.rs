//! `stored_files`: uploaded images, files and design assets (names sealed, keyed digests of
//! the names for uniqueness and lookup).
//!
//! `owner_kind`: `project`, `user_notes`, `design`, `template`;
//! `kind`: `image`, `file`, `asset`.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct FileRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub owner_kind: String,
    pub owner_id: Uuid,
    pub kind: String,
    /// Sealed text.
    pub name: Vec<u8>,
    pub name_digest: Vec<u8>,
    pub storage_key: String,
    pub size: i64,
    pub uploaded_by_id: Option<Uuid>,
}

pub struct NewFile<'a> {
    pub id: Uuid,
    pub owner_kind: &'a str,
    pub owner_id: Uuid,
    pub kind: &'a str,
    pub name: &'a [u8],
    pub name_digest: &'a [u8],
    pub storage_key: &'a str,
    pub size: i64,
    pub uploaded_by_id: Option<Uuid>,
}

/// Inserts a file; `Ok(None)` when the owner already has a file of that kind and name.
pub async fn insert<'e>(exec: impl PgExecutor<'e>, f: &NewFile<'_>) -> DbResult<Option<FileRow>> {
    Ok(sqlx::query_as(
        "INSERT INTO stored_files (id, owner_kind, owner_id, kind, name, name_digest, storage_key, \
           size, uploaded_by_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT (owner_kind, owner_id, kind, name_digest) DO NOTHING RETURNING *",
    )
    .bind(f.id)
    .bind(f.owner_kind)
    .bind(f.owner_id)
    .bind(f.kind)
    .bind(f.name)
    .bind(f.name_digest)
    .bind(f.storage_key)
    .bind(f.size)
    .bind(f.uploaded_by_id)
    .fetch_optional(exec)
    .await?)
}

/// Files of an owner of one kind (all kinds with `None`), oldest first.
pub async fn list<'e>(
    exec: impl PgExecutor<'e>,
    owner_kind: &str,
    owner_id: Uuid,
    kind: Option<&str>,
) -> DbResult<Vec<FileRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM stored_files WHERE owner_kind = $1 AND owner_id = $2 \
           AND ($3::text IS NULL OR kind = $3) ORDER BY created, id",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .bind(kind)
    .fetch_all(exec)
    .await?)
}

pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    owner_kind: &str,
    owner_id: Uuid,
    kind: &str,
    id: Uuid,
) -> DbResult<Option<FileRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM stored_files WHERE owner_kind = $1 AND owner_id = $2 AND kind = $3 AND id = $4",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .bind(kind)
    .bind(id)
    .fetch_optional(exec)
    .await?)
}

pub async fn by_digest<'e>(
    exec: impl PgExecutor<'e>,
    owner_kind: &str,
    owner_id: Uuid,
    kind: &str,
    digest: &[u8],
) -> DbResult<Option<FileRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM stored_files WHERE owner_kind = $1 AND owner_id = $2 AND kind = $3 \
           AND name_digest = $4",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .bind(kind)
    .bind(digest)
    .fetch_optional(exec)
    .await?)
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<FileRow>> {
    Ok(
        sqlx::query_as("DELETE FROM stored_files WHERE id = $1 RETURNING *")
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// Deletes every file of an owner and returns the rows (to remove the stored content).
pub async fn delete_owner(
    pool: &PgPool,
    owner_kind: &str,
    owner_id: Uuid,
) -> DbResult<Vec<FileRow>> {
    Ok(sqlx::query_as(
        "DELETE FROM stored_files WHERE owner_kind = $1 AND owner_id = $2 RETURNING *",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .fetch_all(pool)
    .await?)
}

/// Until the end of the transaction nobody else copies this content or deletes it.
pub async fn lock_content(tx: &mut PgConnection, storage_key: &str) -> DbResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(storage_key)
        .execute(tx)
        .await?;
    Ok(())
}

/// True while another row still points at the same stored content (copies share content).
pub async fn storage_key_in_use<'e>(
    exec: impl PgExecutor<'e>,
    storage_key: &str,
) -> DbResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM stored_files WHERE storage_key = $1)")
            .bind(storage_key)
            .fetch_one(exec)
            .await?,
    )
}

/// Images and files of projects, personal notebooks and templates created before `cutoff`
/// (candidates for removing unreferenced uploads). Design assets and uploads waiting for
/// approval are never candidates.
pub async fn cleanup_candidates(pool: &PgPool, cutoff: DateTime<Utc>) -> DbResult<Vec<FileRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM stored_files WHERE created < $1 \
           AND owner_kind IN ('project', 'user_notes', 'template') AND kind IN ('image', 'file') \
         ORDER BY owner_kind, owner_id, created",
    )
    .bind(cutoff)
    .fetch_all(pool)
    .await?)
}
