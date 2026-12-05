//! `search_tokens`: keyed digests of the trigrams of sealed text, so that sealed
//! content can be searched without storing searchable plaintext. The services compute the
//! tokens (see `axiom_core::search`); this module only stores and matches them.

use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

/// Replaces the tokens of one object (in one transaction).
pub async fn replace(
    pool: &PgPool,
    object_type: &str,
    object_id: Uuid,
    project_id: Option<Uuid>,
    tokens: &[Vec<u8>],
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM search_tokens WHERE object_type = $1 AND object_id = $2")
        .bind(object_type)
        .bind(object_id)
        .execute(&mut *tx)
        .await?;
    if !tokens.is_empty() {
        sqlx::query(
            "INSERT INTO search_tokens (object_type, object_id, project_id, token) \
             SELECT $1, $2, $3, t FROM unnest($4::bytea[]) AS t",
        )
        .bind(object_type)
        .bind(object_id)
        .bind(project_id)
        .bind(tokens)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Removes the tokens of one object.
pub async fn remove<'e>(
    exec: impl PgExecutor<'e>,
    object_type: &str,
    object_id: Uuid,
) -> DbResult<()> {
    sqlx::query("DELETE FROM search_tokens WHERE object_type = $1 AND object_id = $2")
        .bind(object_type)
        .bind(object_id)
        .execute(exec)
        .await?;
    Ok(())
}

/// Ids of the objects of a type that have every one of `tokens`.
pub async fn matching(pool: &PgPool, object_type: &str, tokens: &[Vec<u8>]) -> DbResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT object_id FROM search_tokens \
         WHERE object_type = $1 AND token = ANY($2::bytea[]) \
         GROUP BY object_id HAVING count(DISTINCT token) = $3",
    )
    .bind(object_type)
    .bind(tokens)
    .bind(tokens.len() as i64)
    .fetch_all(pool)
    .await?)
}

/// Projects whose content changed since they were last indexed (`search_dirty`), with the
/// `updated` time seen.
pub async fn dirty_projects(
    pool: &PgPool,
    only: Option<&[Uuid]>,
) -> DbResult<Vec<(Uuid, chrono::DateTime<chrono::Utc>)>> {
    Ok(sqlx::query_as(
        "SELECT id, updated FROM projects WHERE search_dirty AND ($1::uuid[] IS NULL OR id = ANY($1)) \
         ORDER BY updated",
    )
    .bind(only)
    .fetch_all(pool)
    .await?)
}

/// Templates whose content changed since they were last indexed.
pub async fn dirty_templates(
    pool: &PgPool,
) -> DbResult<Vec<(Uuid, chrono::DateTime<chrono::Utc>)>> {
    Ok(sqlx::query_as(
        "SELECT id, updated FROM finding_templates WHERE search_dirty ORDER BY updated",
    )
    .fetch_all(pool)
    .await?)
}

/// Clears the dirty flag unless the object changed again after `seen` (then it stays dirty
/// for the next run).
pub async fn mark_clean(
    pool: &PgPool,
    object_type: &str,
    id: Uuid,
    seen: chrono::DateTime<chrono::Utc>,
) -> DbResult<()> {
    let table = match object_type {
        "project" => "projects",
        _ => "finding_templates",
    };
    sqlx::query(&format!(
        "UPDATE {table} SET search_dirty = false WHERE id = $1 AND updated <= $2"
    ))
    .bind(id)
    .bind(seen)
    .execute(pool)
    .await?;
    Ok(())
}
