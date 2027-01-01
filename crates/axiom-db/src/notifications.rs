//! `notifications`: messages for one user (content sealed), and `admin_notices`.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct NotificationRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub kind: String,
    pub read: bool,
    pub visible_until: Option<DateTime<Utc>>,
    pub project_id: Option<Uuid>,
    pub notice_id: Option<Uuid>,
    pub content: Vec<u8>,
}

pub struct NewNotification<'a> {
    pub kind: &'a str,
    pub project_id: Option<Uuid>,
    pub notice_id: Option<Uuid>,
    pub visible_until: Option<DateTime<Utc>>,
    /// Sealed JSON `{title, text, link_url}`.
    pub content: &'a [u8],
}

/// The same notification for each of `users`; accounts that are gone meanwhile are left out.
pub async fn insert(pool: &PgPool, users: &[Uuid], n: &NewNotification<'_>) -> DbResult<u64> {
    Ok(sqlx::query(
        "INSERT INTO notifications (id, user_id, kind, project_id, notice_id, visible_until, content) \
         SELECT gen_random_uuid(), id, $2, $3, $4, $5, $6 FROM users WHERE id = ANY($1)",
    )
    .bind(users)
    .bind(n.kind)
    .bind(n.project_id)
    .bind(n.notice_id)
    .bind(n.visible_until)
    .bind(n.content)
    .execute(pool)
    .await?
    .rows_affected())
}

/// The newest visible notifications of a user (`read` filters on the read flag).
pub async fn list_for_user(
    pool: &PgPool,
    user_id: Uuid,
    read: Option<bool>,
    limit: i64,
) -> DbResult<Vec<NotificationRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM notifications WHERE user_id = $1 \
           AND (visible_until IS NULL OR visible_until > now()) \
           AND ($2::boolean IS NULL OR read = $2) \
         ORDER BY created DESC, id LIMIT $3",
    )
    .bind(user_id)
    .bind(read)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

pub async fn get(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<Option<NotificationRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM notifications WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn set_read(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    read: bool,
) -> DbResult<Option<NotificationRow>> {
    Ok(sqlx::query_as(
        "UPDATE notifications SET read = $3, updated = now() WHERE user_id = $1 AND id = $2 RETURNING *",
    )
    .bind(user_id)
    .bind(id)
    .bind(read)
    .fetch_optional(pool)
    .await?)
}

pub async fn read_all(pool: &PgPool, user_id: Uuid) -> DbResult<u64> {
    Ok(sqlx::query(
        "UPDATE notifications SET read = true, updated = now() WHERE user_id = $1 AND NOT read",
    )
    .bind(user_id)
    .execute(pool)
    .await?
    .rows_affected())
}

/// Deletes read notifications created before `read_before`, all created before `any_before`, and
/// those that are not shown any more.
pub async fn cleanup(
    pool: &PgPool,
    read_before: DateTime<Utc>,
    any_before: DateTime<Utc>,
) -> DbResult<u64> {
    Ok(sqlx::query(
        "DELETE FROM notifications \
         WHERE (read AND created < $1) OR created < $2 OR visible_until < now()",
    )
    .bind(read_before)
    .bind(any_before)
    .execute(pool)
    .await?
    .rows_affected())
}

// ---- admin notices ----

#[derive(Clone, Debug, FromRow)]
pub struct NoticeRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub author_id: Option<Uuid>,
    /// `{"user_conditions": {...}, "visible_for_days": n}`.
    pub audience: serde_json::Value,
    pub visible_until: Option<DateTime<Utc>>,
    /// Sealed JSON `{title, text, link_url}`.
    pub content: Vec<u8>,
}

pub async fn insert_notice(
    pool: &PgPool,
    id: Uuid,
    author_id: Option<Uuid>,
    audience: &serde_json::Value,
    visible_until: Option<DateTime<Utc>>,
    content: &[u8],
) -> DbResult<NoticeRow> {
    Ok(sqlx::query_as(
        "INSERT INTO admin_notices (id, author_id, audience, visible_until, content) \
         VALUES ($1, $2, $3, $4, $5) RETURNING *",
    )
    .bind(id)
    .bind(author_id)
    .bind(audience)
    .bind(visible_until)
    .bind(content)
    .fetch_one(pool)
    .await?)
}

pub async fn update_notice(
    pool: &PgPool,
    id: Uuid,
    audience: &serde_json::Value,
    visible_until: Option<DateTime<Utc>>,
    content: &[u8],
) -> DbResult<Option<NoticeRow>> {
    Ok(sqlx::query_as(
        "UPDATE admin_notices SET audience = $2, visible_until = $3, content = $4, updated = now() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(audience)
    .bind(visible_until)
    .bind(content)
    .fetch_optional(pool)
    .await?)
}

/// Notices, newest first.
pub async fn list_notices(pool: &PgPool) -> DbResult<Vec<NoticeRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM admin_notices ORDER BY created DESC, id")
            .fetch_all(pool)
            .await?,
    )
}

pub async fn get_notice(pool: &PgPool, id: Uuid) -> DbResult<Option<NoticeRow>> {
    Ok(sqlx::query_as("SELECT * FROM admin_notices WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Deletes a notice and the notifications it created.
pub async fn delete_notice(pool: &PgPool, id: Uuid) -> DbResult<bool> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM notifications WHERE notice_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let deleted = sqlx::query("DELETE FROM admin_notices WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    tx.commit().await?;
    Ok(deleted)
}

/// Rewrites the notifications a notice created (after the notice changed).
pub async fn update_notice_notifications(
    pool: &PgPool,
    notice_id: Uuid,
    visible_until: Option<DateTime<Utc>>,
    content: &[u8],
) -> DbResult<u64> {
    Ok(sqlx::query(
        "UPDATE notifications SET visible_until = $2, content = $3, updated = now() WHERE notice_id = $1",
    )
    .bind(notice_id)
    .bind(visible_until)
    .bind(content)
    .execute(pool)
    .await?
    .rows_affected())
}

/// Users who received a notice already.
pub async fn notice_recipients(pool: &PgPool, notice_id: Uuid) -> DbResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM notifications WHERE notice_id = $1")
            .bind(notice_id)
            .fetch_all(pool)
            .await?,
    )
}
