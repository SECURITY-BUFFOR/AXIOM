//! `api_tokens`: bearer tokens of users (only a digest of the secret is stored).

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct ApiTokenRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub name: String,
    pub token_hash: String,
    pub expire_date: Option<NaiveDate>,
    pub last_used: Option<DateTime<Utc>>,
    pub admin_permissions_enabled: bool,
}

pub async fn find_by_id(pool: &PgPool, id: Uuid) -> DbResult<Option<ApiTokenRow>> {
    Ok(sqlx::query_as("SELECT * FROM api_tokens WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<ApiTokenRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM api_tokens WHERE user_id = $1 ORDER BY created DESC, id")
            .bind(user_id)
            .fetch_all(pool)
            .await?,
    )
}

pub async fn insert(
    pool: &PgPool,
    user_id: Uuid,
    token_hash: &str,
    name: &str,
    expire_date: Option<NaiveDate>,
    admin_permissions_enabled: bool,
) -> DbResult<ApiTokenRow> {
    Ok(sqlx::query_as(
        "INSERT INTO api_tokens (id, user_id, token_hash, name, expire_date, admin_permissions_enabled) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(token_hash)
    .bind(name)
    .bind(expire_date)
    .bind(admin_permissions_enabled)
    .fetch_one(pool)
    .await?)
}

pub async fn touch_last_used(pool: &PgPool, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE api_tokens SET last_used = now() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM api_tokens WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}
