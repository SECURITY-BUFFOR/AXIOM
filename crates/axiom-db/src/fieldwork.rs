//! `fieldwork_items`: working files and folders of a project.
//!
//! Names are sealed; `name_digest` is a keyed digest of the case-folded name (computed by
//! `axiom_core::import_export::projects::fieldwork_name_digest`) for duplicate checks.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct FieldworkRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub project_id: Uuid,
    pub parent_id: Option<Uuid>,
    /// `folder` or `file`.
    pub kind: String,
    /// Sealed text.
    pub name: Vec<u8>,
    pub name_digest: Vec<u8>,
    pub size: i64,
    /// Key in the "files" storage area (files only).
    pub storage_key: Option<String>,
    pub created_by_id: Option<Uuid>,
}

/// A new item; the id is chosen by the database.
pub struct NewItem<'a> {
    pub project_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub kind: &'a str,
    /// Sealed text.
    pub name: &'a [u8],
    pub name_hash: &'a [u8],
    pub file: Option<&'a str>,
    pub size: i64,
    pub created_by_id: Option<Uuid>,
}

/// Every item of a project, parents before children is not guaranteed (sorted by creation).
pub async fn list<'e>(exec: impl PgExecutor<'e>, project_id: Uuid) -> DbResult<Vec<FieldworkRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM fieldwork_items WHERE project_id = $1 ORDER BY created, id")
            .bind(project_id)
            .fetch_all(exec)
            .await?,
    )
}

pub async fn insert<'e>(exec: impl PgExecutor<'e>, item: &NewItem<'_>) -> DbResult<FieldworkRow> {
    Ok(sqlx::query_as(
        "INSERT INTO fieldwork_items (id, project_id, parent_id, kind, name, name_digest, size, \
           storage_key, created_by_id) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8) RETURNING *",
    )
    .bind(item.project_id)
    .bind(item.parent_id)
    .bind(item.kind)
    .bind(item.name)
    .bind(item.name_hash)
    .bind(item.size)
    .bind(item.file)
    .bind(item.created_by_id)
    .fetch_one(exec)
    .await?)
}

/// Storage keys of a project's files.
pub async fn file_keys<'e>(exec: impl PgExecutor<'e>, project_id: Uuid) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT storage_key FROM fieldwork_items WHERE project_id = $1 AND storage_key IS NOT NULL",
    )
    .bind(project_id)
    .fetch_all(exec)
    .await?)
}

/// One item of a project.
pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
) -> DbResult<Option<FieldworkRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM fieldwork_items WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// True when the folder (`None`: top level) already holds an item with this name digest
/// (`except` excluded).
pub async fn name_exists<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    parent: Option<Uuid>,
    digest: &[u8],
    except: Option<Uuid>,
) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM fieldwork_items \
           WHERE project_id = $1 AND parent_id IS NOT DISTINCT FROM $2 AND name_digest = $3 \
             AND ($4::uuid IS NULL OR id <> $4))",
    )
    .bind(project_id)
    .bind(parent)
    .bind(digest)
    .bind(except)
    .fetch_one(exec)
    .await?)
}

/// An item and everything below it (the item first).
pub async fn subtree<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
) -> DbResult<Vec<FieldworkRow>> {
    Ok(sqlx::query_as(
        "WITH RECURSIVE tree AS ( \
           SELECT f.*, 0 AS depth FROM fieldwork_items f WHERE f.project_id = $1 AND f.id = $2 \
           UNION ALL \
           SELECT c.*, t.depth + 1 FROM fieldwork_items c JOIN tree t ON c.parent_id = t.id \
         ) \
         SELECT id, created, updated, project_id, parent_id, kind, name, name_digest, size, \
                storage_key, created_by_id \
         FROM tree ORDER BY depth, created, id",
    )
    .bind(project_id)
    .bind(id)
    .fetch_all(exec)
    .await?)
}

/// Renames and/or moves an item.
pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
    parent: Option<Uuid>,
    name: &[u8],
    digest: &[u8],
) -> DbResult<Option<FieldworkRow>> {
    Ok(sqlx::query_as(
        "UPDATE fieldwork_items SET parent_id = $3, name = $4, name_digest = $5, updated = now() \
         WHERE project_id = $1 AND id = $2 RETURNING *",
    )
    .bind(project_id)
    .bind(id)
    .bind(parent)
    .bind(name)
    .bind(digest)
    .fetch_optional(exec)
    .await?)
}

/// Deletes an item with everything below it. Returns the storage keys of the removed files.
pub async fn delete(pool: &PgPool, project_id: Uuid, id: Uuid) -> DbResult<Vec<String>> {
    let mut tx = pool.begin().await?;
    let keys: Vec<String> = subtree(&mut *tx, project_id, id)
        .await?
        .into_iter()
        .filter_map(|r| r.storage_key)
        .collect();
    sqlx::query("DELETE FROM fieldwork_items WHERE project_id = $1 AND id = $2")
        .bind(project_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(keys)
}
