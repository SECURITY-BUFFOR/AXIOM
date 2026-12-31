//! `note_shares`: public links to a note and its sub-notes; `note_share_files`: the images and
//! files a link may serve (`allowed`) or that wait for approval (`pending`).

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct ShareRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub note_id: Uuid,
    pub created_by_id: Option<Uuid>,
    pub expire_date: NaiveDate,
    /// Sealed text.
    pub password: Option<Vec<u8>>,
    /// Sealed text.
    pub comment: Option<Vec<u8>>,
    pub writable: bool,
    pub revoked: bool,
    pub failed_passwords: i32,
}

/// Columns of a share to change. What is not named keeps its value.
#[derive(Default)]
pub struct ShareChange<'a> {
    pub expire_date: Option<NaiveDate>,
    pub password: Option<Option<&'a [u8]>>,
    pub comment: Option<Option<&'a [u8]>>,
    pub writable: Option<bool>,
    pub revoked: Option<bool>,
}

/// Settable columns of a share.
pub struct ShareWrite<'a> {
    pub expire_date: NaiveDate,
    pub password: Option<&'a [u8]>,
    pub comment: Option<&'a [u8]>,
    pub writable: bool,
    pub revoked: bool,
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    note_id: Uuid,
    created_by: Option<Uuid>,
    w: &ShareWrite<'_>,
) -> DbResult<ShareRow> {
    Ok(sqlx::query_as(
        "INSERT INTO note_shares (id, note_id, created_by_id, expire_date, password, comment, \
           writable, revoked) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *",
    )
    .bind(id)
    .bind(note_id)
    .bind(created_by)
    .bind(w.expire_date)
    .bind(w.password)
    .bind(w.comment)
    .bind(w.writable)
    .bind(w.revoked)
    .fetch_one(exec)
    .await?)
}

/// Writes the settings; re-activating a link (`revoked` false) resets the failure counter.
pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    c: &ShareChange<'_>,
) -> DbResult<Option<ShareRow>> {
    Ok(sqlx::query_as(
        "UPDATE note_shares SET expire_date = coalesce($2, expire_date), \
           password = CASE WHEN $3 THEN $4 ELSE password END, \
           comment = CASE WHEN $5 THEN $6 ELSE comment END, \
           writable = coalesce($7, writable), revoked = coalesce($8, revoked), \
           failed_passwords = CASE WHEN revoked AND NOT $8 THEN 0 ELSE failed_passwords END, \
           updated = now() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(c.expire_date)
    .bind(c.password.is_some())
    .bind(c.password.flatten())
    .bind(c.comment.is_some())
    .bind(c.comment.flatten())
    .bind(c.writable)
    .bind(c.revoked)
    .fetch_optional(exec)
    .await?)
}

pub async fn get<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<ShareRow>> {
    Ok(sqlx::query_as("SELECT * FROM note_shares WHERE id = $1")
        .bind(id)
        .fetch_optional(exec)
        .await?)
}

/// Shares of one note, oldest first.
pub async fn for_note<'e>(exec: impl PgExecutor<'e>, note_id: Uuid) -> DbResult<Vec<ShareRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM note_shares WHERE note_id = $1 ORDER BY created, id")
            .bind(note_id)
            .fetch_all(exec)
            .await?,
    )
}

/// Active (not revoked, not expired) shares of the notes of a notebook.
pub async fn active_in_notebook<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Option<Uuid>,
    owner_id: Option<Uuid>,
) -> DbResult<Vec<ShareRow>> {
    Ok(sqlx::query_as(
        "SELECT s.* FROM note_shares s JOIN notes n ON n.id = s.note_id \
         WHERE (($1::uuid IS NOT NULL AND n.project_id = $1) OR ($2::uuid IS NOT NULL AND n.owner_id = $2)) \
           AND NOT s.revoked AND s.expire_date >= current_date \
         ORDER BY s.created, s.id",
    )
    .bind(project_id)
    .bind(owner_id)
    .fetch_all(exec)
    .await?)
}

/// Counts a password before it is compared, so that no more than `max` can be under way at the
/// same time. Returns the new count; `None` when there were too many or the link is revoked.
pub async fn count_password(pool: &PgPool, id: Uuid, max: i32) -> DbResult<Option<i32>> {
    Ok(sqlx::query_scalar(
        "UPDATE note_shares SET failed_passwords = failed_passwords + 1 \
         WHERE id = $1 AND NOT revoked AND failed_passwords < $2 RETURNING failed_passwords",
    )
    .bind(id)
    .bind(max)
    .fetch_optional(pool)
    .await?)
}

/// The password was right.
pub async fn clear_failures(pool: &PgPool, id: Uuid) -> DbResult<()> {
    sqlx::query(
        "UPDATE note_shares SET failed_passwords = 0 WHERE id = $1 AND failed_passwords > 0",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn revoke(pool: &PgPool, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE note_shares SET revoked = true, updated = now() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---- files a share may serve ----

#[derive(Clone, Debug, FromRow)]
pub struct ShareFileRow {
    pub share_id: Uuid,
    pub file_id: Uuid,
    pub status: String,
}

/// File entries of some shares.
pub async fn files<'e>(
    exec: impl PgExecutor<'e>,
    share_ids: &[Uuid],
) -> DbResult<Vec<ShareFileRow>> {
    Ok(sqlx::query_as(
        "SELECT share_id, file_id, status FROM note_share_files WHERE share_id = ANY($1) \
         ORDER BY created, id",
    )
    .bind(share_ids)
    .fetch_all(exec)
    .await?)
}

/// Adds files with `status`; files already listed keep their status.
pub async fn add_files<'e>(
    exec: impl PgExecutor<'e>,
    share_id: Uuid,
    file_ids: &[Uuid],
    status: &str,
) -> DbResult<u64> {
    Ok(sqlx::query(
        "INSERT INTO note_share_files (share_id, file_id, status) \
         SELECT $1, f, $3 FROM unnest($2::uuid[]) AS f \
         ON CONFLICT (share_id, file_id) DO NOTHING",
    )
    .bind(share_id)
    .bind(file_ids)
    .bind(status)
    .execute(exec)
    .await?
    .rows_affected())
}

/// Allows files (pending ones become allowed, unknown ones are added as allowed).
pub async fn allow_files<'e>(
    exec: impl PgExecutor<'e>,
    share_id: Uuid,
    file_ids: &[Uuid],
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO note_share_files (share_id, file_id, status) \
         SELECT $1, f, 'allowed' FROM unnest($2::uuid[]) AS f \
         ON CONFLICT (share_id, file_id) DO UPDATE SET status = 'allowed'",
    )
    .bind(share_id)
    .bind(file_ids)
    .execute(exec)
    .await?;
    Ok(())
}

/// True when the share may serve the file.
pub async fn file_allowed<'e>(
    exec: impl PgExecutor<'e>,
    share_id: Uuid,
    file_id: Uuid,
) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM note_share_files WHERE share_id = $1 AND file_id = $2 \
           AND status = 'allowed')",
    )
    .bind(share_id)
    .bind(file_id)
    .fetch_one(exec)
    .await?)
}
