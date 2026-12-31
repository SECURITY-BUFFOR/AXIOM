//! `sessions`: server-side sessions. The cookie value is never stored: rows are found by a
//! keyed digest of it (`lookup`). The payload is sealed.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct SessionRow {
    pub id: Uuid,
    pub lookup: Vec<u8>,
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

pub async fn insert(
    pool: &PgPool,
    lookup: &[u8],
    payload: &[u8],
    expires: DateTime<Utc>,
    user_id: Option<Uuid>,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO sessions (lookup, payload, expires, user_id) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(lookup)
    .bind(payload)
    .bind(expires)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// What a request made of a session.
#[derive(Clone, Copy, Debug)]
pub struct Changed<'a> {
    /// The payload that it began with.
    pub before: &'a [u8],
    pub payload: &'a [u8],
    pub expires: DateTime<Utc>,
    pub user_id: Option<Uuid>,
}

/// False when the session ended or was changed by another request since. Then it stays as it is.
pub async fn change(pool: &PgPool, lookup: &[u8], new: Changed<'_>) -> DbResult<bool> {
    let done = sqlx::query(
        "UPDATE sessions SET payload = $3, expires = $4, user_id = $5 \
         WHERE lookup = $1 AND payload = $2",
    )
    .bind(lookup)
    .bind(new.before)
    .bind(new.payload)
    .bind(new.expires)
    .bind(new.user_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Lets a session go on, if it is still there.
pub async fn extend(pool: &PgPool, lookup: &[u8], expires: DateTime<Utc>) -> DbResult<()> {
    sqlx::query("UPDATE sessions SET expires = $2 WHERE lookup = $1")
        .bind(lookup)
        .bind(expires)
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
pub async fn remove_for_user(
    exec: impl PgExecutor<'_>,
    user_id: Uuid,
    keep: Option<&[u8]>,
) -> DbResult<u64> {
    Ok(sqlx::query(
        "DELETE FROM sessions WHERE user_id = $1 AND ($2::bytea IS NULL OR lookup <> $2)",
    )
    .bind(user_id)
    .bind(keep)
    .execute(exec)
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
