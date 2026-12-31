//! `config_values`: dynamic settings saved through the settings page (sealed JSON values).

use sqlx::PgPool;

use crate::DbResult;
use crate::audit::{self, NewEntry};

/// Every stored `(setting id, sealed value)`.
pub async fn load_all(pool: &PgPool) -> DbResult<Vec<(String, Vec<u8>)>> {
    Ok(
        sqlx::query_as("SELECT id, value FROM config_values ORDER BY id")
            .fetch_all(pool)
            .await?,
    )
}

/// Stores these `(setting id, sealed value)`, and what the audit log says about them. Without a
/// value a setting goes back to its default.
pub async fn change(
    pool: &PgPool,
    changes: &[(&str, Option<Vec<u8>>)],
    entry: NewEntry<'_>,
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    for (id, sealed) in changes {
        let query = match sealed {
            Some(sealed) => sqlx::query(
                "INSERT INTO config_values (id, value) VALUES ($1, $2) \
                 ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, updated = now()",
            )
            .bind(id)
            .bind(sealed),
            None => sqlx::query("DELETE FROM config_values WHERE id = $1").bind(id),
        };
        query.execute(&mut *tx).await?;
    }
    audit::insert(&mut *tx, entry).await?;
    tx.commit().await?;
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
