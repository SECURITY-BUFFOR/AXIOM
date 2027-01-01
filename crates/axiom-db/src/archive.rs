//! `archived_projects`, `archive_key_parts`: encrypted project archives and the key parts held
//! by users (one per holder, encrypted to one of the holder's OpenPGP keys).
//!
//! `released` / `released_share` are set while a restore is in progress (the holder decrypted
//! the part and handed the share to the server); they are cleared again when the restore stalls.
//! Automatic deletion dates follow the current setting (`AUTOMATICALLY_DELETE_PROJECTS_AFTER`)
//! from `created`.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct ArchiveRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    /// Sealed project name.
    pub name: Vec<u8>,
    pub tags: Vec<String>,
    pub threshold: i32,
    /// Key of the encrypted export in the "archived" storage area.
    pub storage_key: String,
    /// First share released for the current restore attempt.
    pub restore_started: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct KeyPartRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub archive_id: Uuid,
    pub user_id: Uuid,
    pub public_key_id: Uuid,
    /// ASCII-armored OpenPGP message with the share, for the holder.
    pub to_holder: String,
    pub released: Option<DateTime<Utc>>,
    /// Sealed share, while a restore is in progress.
    pub released_share: Option<Vec<u8>>,
    pub share_digest: Vec<u8>,
}

pub struct NewArchive<'a> {
    pub id: Uuid,
    pub name: &'a [u8],
    pub tags: &'a [String],
    pub threshold: i32,
    pub storage_key: &'a str,
}

pub struct NewKeyPart<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub public_key_id: Uuid,
    pub to_holder: &'a str,
    pub share_digest: &'a [u8],
}

/// Stores an archive with its key parts (one transaction).
pub async fn insert(
    pool: &PgPool,
    archive: &NewArchive<'_>,
    parts: &[NewKeyPart<'_>],
) -> DbResult<ArchiveRow> {
    let mut tx = pool.begin().await?;
    let row: ArchiveRow = sqlx::query_as(
        "INSERT INTO archived_projects (id, name, tags, threshold, storage_key) \
         VALUES ($1, $2, $3, $4, $5) RETURNING *",
    )
    .bind(archive.id)
    .bind(archive.name)
    .bind(archive.tags)
    .bind(archive.threshold)
    .bind(archive.storage_key)
    .fetch_one(&mut *tx)
    .await?;
    for p in parts {
        sqlx::query(
            "INSERT INTO archive_key_parts (id, archive_id, user_id, public_key_id, to_holder, \
               share_digest) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(p.id)
        .bind(archive.id)
        .bind(p.user_id)
        .bind(p.public_key_id)
        .bind(p.to_holder)
        .bind(p.share_digest)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(row)
}

/// Archives `viewer` holds a key part of (every archive with `None`), newest first.
pub async fn list(pool: &PgPool, viewer: Option<Uuid>) -> DbResult<Vec<ArchiveRow>> {
    Ok(sqlx::query_as(
        "SELECT a.* FROM archived_projects a \
         WHERE $1::uuid IS NULL \
            OR EXISTS (SELECT 1 FROM archive_key_parts k WHERE k.archive_id = a.id AND k.user_id = $1) \
         ORDER BY a.created DESC, a.id",
    )
    .bind(viewer)
    .fetch_all(pool)
    .await?)
}

pub async fn get<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<ArchiveRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM archived_projects WHERE id = $1")
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// The archive row, locked until the end of the transaction (restores are serialised).
pub async fn lock(conn: &mut PgConnection, id: Uuid) -> DbResult<Option<ArchiveRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM archived_projects WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(conn)
            .await?,
    )
}

/// Key parts of the given archives (by archive, then creation).
pub async fn parts<'e>(
    exec: impl PgExecutor<'e>,
    archive_ids: &[Uuid],
) -> DbResult<Vec<KeyPartRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM archive_key_parts WHERE archive_id = ANY($1) ORDER BY archive_id, created, id",
    )
    .bind(archive_ids)
    .fetch_all(exec)
    .await?)
}

/// Marks a key part as released with its (sealed) share and starts the restore attempt.
pub async fn release(
    conn: &mut PgConnection,
    archive_id: Uuid,
    part_id: Uuid,
    sealed_share: &[u8],
) -> DbResult<()> {
    sqlx::query(
        "UPDATE archive_key_parts SET released = now(), released_share = $3 \
         WHERE archive_id = $1 AND id = $2",
    )
    .bind(archive_id)
    .bind(part_id)
    .bind(sealed_share)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE archived_projects SET restore_started = coalesce(restore_started, now()), \
           updated = now() WHERE id = $1",
    )
    .bind(archive_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Deletes an archive (key parts go with it).
pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM archived_projects WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?
        .rows_affected()
        > 0)
}

/// Forgets the released shares of restores whose last release is older than `before`.
/// Returns the archives that were reset.
pub async fn reset_stale(pool: &PgPool, before: DateTime<Utc>) -> DbResult<Vec<Uuid>> {
    let mut tx = pool.begin().await?;
    // The archives first, as `lock` does: whoever releases a part now is waited for, and counts.
    let started: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM archived_projects WHERE restore_started < $1 ORDER BY id FOR UPDATE",
    )
    .bind(before)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT archive_id FROM archive_key_parts \
         WHERE released IS NOT NULL AND archive_id = ANY($2) \
         GROUP BY archive_id HAVING max(released) < $1",
    )
    .bind(before)
    .bind(&started)
    .fetch_all(&mut *tx)
    .await?;
    if !ids.is_empty() {
        sqlx::query(
            "UPDATE archive_key_parts SET released = NULL, released_share = NULL \
             WHERE archive_id = ANY($1)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE archived_projects SET restore_started = NULL, updated = now() \
             WHERE id = ANY($1)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ids)
}

/// Archives created before `before` (for automatic deletion).
pub async fn created_before(pool: &PgPool, before: DateTime<Utc>) -> DbResult<Vec<ArchiveRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM archived_projects WHERE created < $1 ORDER BY created")
            .bind(before)
            .fetch_all(pool)
            .await?,
    )
}

/// Distinct tags of the archives `viewer` holds a key part of (all with `None`).
pub async fn tags(pool: &PgPool, viewer: Option<Uuid>) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT t FROM archived_projects a, unnest(a.tags) AS t \
         WHERE $1::uuid IS NULL \
            OR EXISTS (SELECT 1 FROM archive_key_parts k WHERE k.archive_id = a.id AND k.user_id = $1) \
         ORDER BY t",
    )
    .bind(viewer)
    .fetch_all(pool)
    .await?)
}

/// Projects that were finished before `before`. For a restored project, which keeps its finish
/// date, the time counts from the day it came back.
pub async fn finished_projects_before(pool: &PgPool, before: DateTime<Utc>) -> DbResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM projects WHERE readonly AND GREATEST(finished, created) < $1 \
           AND finished IS NOT NULL \
         ORDER BY finished",
    )
    .bind(before)
    .fetch_all(pool)
    .await?)
}

/// Active users with the global archiver role.
pub async fn global_archivers(pool: &PgPool) -> DbResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM users WHERE is_global_archiver AND is_active ORDER BY lower(username), id",
    )
    .fetch_all(pool)
    .await?)
}

/// Takes the transaction-scoped lock "this project is being archived"; `false` when another
/// transaction holds it.
pub async fn try_lock_project(conn: &mut PgConnection, project_id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtextextended('axiom archive ' || $1::text, 0))",
    )
    .bind(project_id)
    .fetch_one(conn)
    .await?)
}
