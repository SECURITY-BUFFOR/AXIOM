//! `edit_locks`: exclusive edit locks that expire after inactivity (no ping within the expiry).

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct LockRow {
    pub id: Uuid,
    pub object_type: String,
    pub object_id: String,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub last_ping: DateTime<Utc>,
}

/// Outcome of [`acquire`].
#[derive(Clone, Debug)]
pub enum Acquired {
    /// A new lock for the caller.
    Created(LockRow),
    /// The caller already held it; refreshed.
    Refreshed(LockRow),
    /// Someone else holds it.
    HeldBy(LockRow),
}

/// The active lock of an object, if any.
pub async fn get(
    pool: &PgPool,
    object_type: &str,
    object_id: &str,
    expiry_secs: i64,
) -> DbResult<Option<LockRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM edit_locks WHERE object_type = $1 AND object_id = $2 \
           AND last_ping > now() - make_interval(secs => $3)",
    )
    .bind(object_type)
    .bind(object_id)
    .bind(expiry_secs as f64)
    .fetch_optional(pool)
    .await?)
}

/// Takes or refreshes the lock for `user_id`; an expired lock of someone else is replaced.
pub async fn acquire(
    pool: &PgPool,
    object_type: &str,
    object_id: &str,
    user_id: Uuid,
    expiry_secs: i64,
) -> DbResult<Acquired> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM edit_locks WHERE object_type = $1 AND object_id = $2 \
           AND last_ping <= now() - make_interval(secs => $3)",
    )
    .bind(object_type)
    .bind(object_id)
    .bind(expiry_secs as f64)
    .execute(&mut *tx)
    .await?;
    let row: Option<(Uuid, bool)> = sqlx::query_as(
        "INSERT INTO edit_locks (object_type, object_id, user_id) VALUES ($1, $2, $3) \
         ON CONFLICT (object_type, object_id) DO UPDATE SET last_ping = now() \
           WHERE edit_locks.user_id = EXCLUDED.user_id \
         RETURNING id, (xmax = 0) AS inserted",
    )
    .bind(object_type)
    .bind(object_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let lock: LockRow =
        sqlx::query_as("SELECT * FROM edit_locks WHERE object_type = $1 AND object_id = $2")
            .bind(object_type)
            .bind(object_id)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(match row {
        Some((_, true)) => Acquired::Created(lock),
        Some((_, false)) => Acquired::Refreshed(lock),
        None => Acquired::HeldBy(lock),
    })
}

/// Releases the caller's lock. Returns false when the caller held none.
pub async fn release(
    pool: &PgPool,
    object_type: &str,
    object_id: &str,
    user_id: Uuid,
) -> DbResult<bool> {
    Ok(sqlx::query(
        "DELETE FROM edit_locks WHERE object_type = $1 AND object_id = $2 AND user_id = $3",
    )
    .bind(object_type)
    .bind(object_id)
    .bind(user_id)
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

/// Removes the lock of an object whatever its holder (object deleted).
pub async fn clear(pool: &PgPool, object_type: &str, object_id: &str) -> DbResult<()> {
    sqlx::query("DELETE FROM edit_locks WHERE object_type = $1 AND object_id = $2")
        .bind(object_type)
        .bind(object_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes expired locks (periodic cleanup).
pub async fn delete_expired(pool: &PgPool, expiry_secs: i64) -> DbResult<u64> {
    Ok(
        sqlx::query("DELETE FROM edit_locks WHERE last_ping <= now() - make_interval(secs => $1)")
            .bind(expiry_secs as f64)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}
