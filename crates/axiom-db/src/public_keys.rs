//! `user_public_keys`: OpenPGP public keys registered by users.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct PublicKeyRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub name: String,
    pub enabled: bool,
    pub key_format: String,
    pub armored: String,
    pub info: Json<Value>,
}

pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<PublicKeyRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM user_public_keys WHERE user_id = $1 ORDER BY created, id")
            .bind(user_id)
            .fetch_all(pool)
            .await?,
    )
}

pub async fn get(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<Option<PublicKeyRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM user_public_keys WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn insert(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    armored: &str,
    info: &Value,
) -> DbResult<PublicKeyRow> {
    Ok(sqlx::query_as(
        "INSERT INTO user_public_keys (id, user_id, name, armored, info) VALUES ($1, $2, $3, $4, $5) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(name)
    .bind(armored)
    .bind(Json(info))
    .fetch_one(pool)
    .await?)
}

pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    name: &str,
    enabled: bool,
) -> DbResult<Option<PublicKeyRow>> {
    Ok(sqlx::query_as(
        "UPDATE user_public_keys SET name = $3, enabled = $4, updated = now() \
         WHERE user_id = $1 AND id = $2 RETURNING *",
    )
    .bind(user_id)
    .bind(id)
    .bind(name)
    .bind(enabled)
    .fetch_optional(pool)
    .await?)
}

/// True when an archive key part was encrypted to this key.
pub async fn protects_archives(pool: &PgPool, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM archive_key_parts WHERE public_key_id = $1)",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

pub async fn delete(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM user_public_keys WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}
