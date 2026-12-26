//! `config_values`: dynamic settings saved through the settings page (sealed JSON values).

use sqlx::PgPool;

use crate::DbResult;

/// Every stored `(setting id, sealed value)`.
pub async fn load_all(pool: &PgPool) -> DbResult<Vec<(String, Vec<u8>)>> {
    Ok(
        sqlx::query_as("SELECT id, value FROM config_values ORDER BY id")
            .fetch_all(pool)
            .await?,
    )
}

pub async fn store(pool: &PgPool, id: &str, sealed: &[u8]) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO config_values (id, value) VALUES ($1, $2) \
         ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, updated = now()",
    )
    .bind(id)
    .bind(sealed)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn remove(pool: &PgPool, id: &str) -> DbResult<()> {
    sqlx::query("DELETE FROM config_values WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Stored values of the given setting ids (ids without a stored value are absent).
pub async fn load_some(pool: &PgPool, ids: &[String]) -> DbResult<Vec<(String, Vec<u8>)>> {
    Ok(
        sqlx::query_as("SELECT id, value FROM config_values WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?,
    )
}
