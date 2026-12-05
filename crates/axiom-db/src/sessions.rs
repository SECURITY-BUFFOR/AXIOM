//! `sessions`: server-side sessions. The cookie value is never stored: rows are found by a
//! keyed digest of it (`lookup`), and the value itself and the payload are sealed.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct SessionRow {
    pub id: Uuid,
    pub lookup: Vec<u8>,
    pub sealed_key: Vec<u8>,
    pub payload: Vec<u8>,
    pub user_id: Option<Uuid>,
    pub created: DateTime<Utc>,
    pub expires: DateTime<Utc>,
}

/// A session that has not expired.
pub async fn find(pool: &PgPool, lookup: &[u8]) -> DbResult<Option<SessionRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM sessions WHERE lookup = $1 AND expires > now()")
            .bind(lookup)
            .fetch_optional(pool)
            .await?,
    )
}

/// Insert or replace the session with this lookup digest.
pub async fn store(
    pool: &PgPool,
    lookup: &[u8],
    sealed_key: &[u8],
    payload: &[u8],
    expires: DateTime<Utc>,
    user_id: Option<Uuid>,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO sessions (lookup, sealed_key, payload, expires, user_id) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (lookup) DO UPDATE SET sealed_key = EXCLUDED.sealed_key, \
           payload = EXCLUDED.payload, expires = EXCLUDED.expires, user_id = EXCLUDED.user_id",
    )
    .bind(lookup)
    .bind(sealed_key)
    .bind(payload)
    .bind(expires)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn remove(pool: &PgPool, lookup: &[u8]) -> DbResult<()> {
    sqlx::query("DELETE FROM sessions WHERE lookup = $1")
        .bind(lookup)
        .execute(pool)
        .await?;
    Ok(())
}

/// End every session of a user, except the one with lookup digest `keep` (the session that
/// made the change). Returns how many were removed.
pub async fn remove_for_user(pool: &PgPool, user_id: Uuid, keep: Option<&[u8]>) -> DbResult<u64> {
    Ok(sqlx::query(
        "DELETE FROM sessions WHERE user_id = $1 AND ($2::bytea IS NULL OR lookup <> $2)",
    )
    .bind(user_id)
    .bind(keep)
    .execute(pool)
    .await?
    .rows_affected())
}

/// Remove expired sessions; returns how many.
pub async fn delete_expired(pool: &PgPool) -> DbResult<u64> {
    Ok(sqlx::query("DELETE FROM sessions WHERE expires <= now()")
        .execute(pool)
        .await?
        .rows_affected())
}
