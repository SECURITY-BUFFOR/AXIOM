//! `backup_log`: when backups and restores ran, and who started them.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct BackupLogRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    /// `backup`, `restore`.
    pub kind: String,
    /// `None` for the command line.
    pub user_id: Option<Uuid>,
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    kind: &str,
    user_id: Option<Uuid>,
) -> DbResult<BackupLogRow> {
    Ok(sqlx::query_as(
        "INSERT INTO backup_log (id, kind, user_id) VALUES (gen_random_uuid(), $1, $2) RETURNING *",
    )
    .bind(kind)
    .bind(user_id)
    .fetch_one(exec)
    .await?)
}

/// Time of the latest entry of this kind.
pub async fn latest<'e>(exec: impl PgExecutor<'e>, kind: &str) -> DbResult<Option<DateTime<Utc>>> {
    Ok(
        sqlx::query_scalar("SELECT max(created) FROM backup_log WHERE kind = $1")
            .bind(kind)
            .fetch_one(exec)
            .await?,
    )
}

/// Newest first; `limit + 1` rows for paging.
pub async fn list<'e>(
    exec: impl PgExecutor<'e>,
    offset: i64,
    limit: i64,
) -> DbResult<Vec<BackupLogRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM backup_log ORDER BY created DESC, id OFFSET $1 LIMIT $2")
            .bind(offset)
            .bind(limit + 1)
            .fetch_all(exec)
            .await?,
    )
}
