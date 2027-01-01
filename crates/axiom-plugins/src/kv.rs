//! Per-plugin key-value storage (`plugin_kv`).

use axiom_core::{ApiError, AppContext};
use axiom_db::sqlx::{self, PgConnection};
use serde_json::{Value, json};
use uuid::Uuid;

fn failed(e: sqlx::Error) -> ApiError {
    ApiError::from(axiom_db::DbError::from(e))
}

pub async fn get(ctx: &AppContext, plugin: Uuid, key: &str) -> Result<Option<Value>, ApiError> {
    sqlx::query_scalar::<_, Value>("SELECT value FROM plugin_kv WHERE plugin_id = $1 AND key = $2")
        .bind(plugin)
        .bind(key)
        .fetch_optional(&ctx.db.pool)
        .await
        .map_err(failed)
}

pub async fn set(ctx: &AppContext, plugin: Uuid, key: &str, value: &Value) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO plugin_kv (plugin_id, key, value) VALUES ($1, $2, $3) ON CONFLICT (plugin_id, key) DO UPDATE SET value = EXCLUDED.value, updated = now()")
        .bind(plugin)
        .bind(key)
        .bind(value)
        .execute(&ctx.db.pool)
        .await
        .map_err(failed)?;
    Ok(())
}

pub async fn delete(ctx: &AppContext, plugin: Uuid, key: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = $1 AND key = $2")
        .bind(plugin)
        .bind(key)
        .execute(&ctx.db.pool)
        .await
        .map_err(failed)?;
    Ok(())
}

/// Entries whose key starts with `prefix`, sorted by key.
pub async fn list(ctx: &AppContext, plugin: Uuid, prefix: &str) -> Result<Vec<Value>, ApiError> {
    let rows: Vec<(String, Value)> = sqlx::query_as("SELECT key, value FROM plugin_kv WHERE plugin_id = $1 AND starts_with(key, $2) ORDER BY key LIMIT 10000")
        .bind(plugin)
        .bind(prefix)
        .fetch_all(&ctx.db.pool)
        .await
        .map_err(failed)?;
    Ok(rows
        .into_iter()
        .map(|(k, v)| json!({"key": k, "value": v}))
        .collect())
}

/// Next number of a sequence that never goes below `start`: stores and returns
/// `max(last + 1, start)` (the first call returns `start`). Others wait for the transaction.
pub async fn next_number(
    db: &mut PgConnection,
    plugin: Uuid,
    key: &str,
    start: i64,
) -> Result<i64, ApiError> {
    sqlx::query_scalar::<_, i64>(
        "INSERT INTO plugin_kv (plugin_id, key, value) VALUES ($1, $2, to_jsonb($3::bigint))
         ON CONFLICT (plugin_id, key) DO UPDATE SET value = to_jsonb(GREATEST(COALESCE((plugin_kv.value #>> '{}')::bigint, 0) + 1, $3)), updated = now()
         RETURNING (value #>> '{}')::bigint",
    )
    .bind(plugin)
    .bind(key)
    .bind(start)
    .fetch_one(db)
    .await
    .map_err(failed)
}

/// Stores `value` under `key` unless the key exists; true when it was stored.
pub async fn insert_new(
    db: &mut PgConnection,
    plugin: Uuid,
    key: &str,
    value: &Value,
) -> Result<bool, ApiError> {
    let r = sqlx::query(
        "INSERT INTO plugin_kv (plugin_id, key, value) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(plugin)
    .bind(key)
    .bind(value)
    .execute(db)
    .await
    .map_err(failed)?;
    Ok(r.rows_affected() == 1)
}

/// Keeps the `keep` entries with the highest keys below `prefix` and deletes the others.
pub async fn trim(ctx: &AppContext, plugin: Uuid, prefix: &str, keep: i64) -> Result<(), ApiError> {
    sqlx::query(
        "DELETE FROM plugin_kv WHERE plugin_id = $1 AND starts_with(key, $2) AND key NOT IN (
             SELECT key FROM plugin_kv WHERE plugin_id = $1 AND starts_with(key, $2)
             ORDER BY key DESC LIMIT $3)",
    )
    .bind(plugin)
    .bind(prefix)
    .bind(keep)
    .execute(&ctx.db.pool)
    .await
    .map_err(failed)?;
    Ok(())
}
