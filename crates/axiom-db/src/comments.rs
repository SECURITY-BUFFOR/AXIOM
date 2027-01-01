//! `comments`, `comment_answers`: comments on field paths of sections and findings
//! (`findings.<id>.data.<field…>`, `sections.<key>.data.<field…>`). Texts are sealed; the text
//! range (UTF-16 offsets into the field's text) is plain JSON.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct CommentRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub project_id: Uuid,
    pub author_id: Option<Uuid>,
    pub field_path: String,
    /// `open` or `resolved`.
    pub status: String,
    /// `{"from": n, "to": m}` or NULL.
    pub text_range: Option<serde_json::Value>,
    /// Sealed text: the commented text when the comment was made.
    pub quoted: Option<Vec<u8>>,
    /// Sealed text.
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AnswerRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub comment_id: Uuid,
    pub author_id: Option<Uuid>,
    /// Sealed text.
    pub body: Vec<u8>,
}

pub struct NewComment<'a> {
    pub id: Uuid,
    pub project_id: Uuid,
    pub author_id: Option<Uuid>,
    pub field_path: &'a str,
    pub status: &'a str,
    pub text_range: Option<&'a serde_json::Value>,
    pub quoted: Option<&'a [u8]>,
    pub body: &'a [u8],
    /// Keep the creation time (imports); `None` = now.
    pub created: Option<DateTime<Utc>>,
}

pub async fn insert<'e>(exec: impl PgExecutor<'e>, c: &NewComment<'_>) -> DbResult<CommentRow> {
    Ok(sqlx::query_as(
        "INSERT INTO comments (id, project_id, author_id, field_path, status, text_range, quoted, body, \
           created, updated) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, COALESCE($9, now()), COALESCE($9, now())) RETURNING *",
    )
    .bind(c.id)
    .bind(c.project_id)
    .bind(c.author_id)
    .bind(c.field_path)
    .bind(c.status)
    .bind(c.text_range)
    .bind(c.quoted)
    .bind(c.body)
    .bind(c.created)
    .fetch_one(exec)
    .await?)
}

/// Comments of a project, oldest first; `path_prefix` limits them to paths starting with it.
pub async fn list<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    path_prefix: Option<&str>,
    status: Option<&str>,
) -> DbResult<Vec<CommentRow>> {
    let like = path_prefix.map(|p| {
        format!(
            "{}%",
            p.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        )
    });
    Ok(sqlx::query_as(
        "SELECT * FROM comments WHERE project_id = $1 \
           AND ($2::text IS NULL OR field_path LIKE $2) \
           AND ($3::text IS NULL OR status = $3) \
         ORDER BY created, id",
    )
    .bind(project_id)
    .bind(like)
    .bind(status)
    .fetch_all(exec)
    .await?)
}

pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
) -> DbResult<Option<CommentRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM comments WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// Changes text and/or status (each `None` keeps the stored value).
pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
    body: Option<&[u8]>,
    status: Option<&str>,
) -> DbResult<Option<CommentRow>> {
    Ok(sqlx::query_as(
        "UPDATE comments SET body = COALESCE($3, body), status = COALESCE($4, status), updated = now() \
         WHERE project_id = $1 AND id = $2 RETURNING *",
    )
    .bind(project_id)
    .bind(id)
    .bind(body)
    .bind(status)
    .fetch_optional(exec)
    .await?)
}

/// Stores a moved text range (collaboration maps ranges through text edits); `None` clears it
/// (the commented text was removed).
pub async fn set_text_range<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    range: Option<&serde_json::Value>,
) -> DbResult<()> {
    sqlx::query("UPDATE comments SET text_range = $2 WHERE id = $1")
        .bind(id)
        .bind(range)
        .execute(exec)
        .await?;
    Ok(())
}

/// The field of a comment is at another place now.
pub async fn set_path<'e>(exec: impl PgExecutor<'e>, id: Uuid, path: &str) -> DbResult<()> {
    sqlx::query("UPDATE comments SET field_path = $2 WHERE id = $1")
        .bind(id)
        .bind(path)
        .execute(exec)
        .await?;
    Ok(())
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, project_id: Uuid, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM comments WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}

/// Deletes the comments on an object that is being removed (`findings.<id>.`).
pub async fn delete_with_prefix<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    prefix: &str,
) -> DbResult<u64> {
    let like = format!(
        "{}%",
        prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    Ok(
        sqlx::query("DELETE FROM comments WHERE project_id = $1 AND field_path LIKE $2")
            .bind(project_id)
            .bind(like)
            .execute(exec)
            .await?
            .rows_affected(),
    )
}

// ---- answers ----

pub async fn answers<'e>(
    exec: impl PgExecutor<'e>,
    comment_ids: &[Uuid],
) -> DbResult<Vec<AnswerRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM comment_answers WHERE comment_id = ANY($1) ORDER BY created, id",
    )
    .bind(comment_ids)
    .fetch_all(exec)
    .await?)
}

pub async fn insert_answer<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    comment_id: Uuid,
    author_id: Option<Uuid>,
    body: &[u8],
    created: Option<DateTime<Utc>>,
) -> DbResult<AnswerRow> {
    Ok(sqlx::query_as(
        "INSERT INTO comment_answers (id, comment_id, author_id, body, created, updated) \
         VALUES ($1, $2, $3, $4, COALESCE($5, now()), COALESCE($5, now())) RETURNING *",
    )
    .bind(id)
    .bind(comment_id)
    .bind(author_id)
    .bind(body)
    .bind(created)
    .fetch_one(exec)
    .await?)
}

pub async fn get_answer<'e>(
    exec: impl PgExecutor<'e>,
    comment_id: Uuid,
    id: Uuid,
) -> DbResult<Option<AnswerRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM comment_answers WHERE comment_id = $1 AND id = $2")
            .bind(comment_id)
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

pub async fn update_answer<'e>(
    exec: impl PgExecutor<'e>,
    comment_id: Uuid,
    id: Uuid,
    body: &[u8],
) -> DbResult<Option<AnswerRow>> {
    Ok(sqlx::query_as(
        "UPDATE comment_answers SET body = $3, updated = now() WHERE comment_id = $1 AND id = $2 \
         RETURNING *",
    )
    .bind(comment_id)
    .bind(id)
    .bind(body)
    .fetch_optional(exec)
    .await?)
}

pub async fn delete_answer<'e>(
    exec: impl PgExecutor<'e>,
    comment_id: Uuid,
    id: Uuid,
) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM comment_answers WHERE comment_id = $1 AND id = $2")
            .bind(comment_id)
            .bind(id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}

/// Marks a comment as changed (an answer was added or edited).
pub async fn touch<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE comments SET updated = now() WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?;
    Ok(())
}

/// Which of `ids` are used already by comments or answers (imports keep free ids only).
pub async fn taken_ids<'e>(exec: impl PgExecutor<'e>, ids: &[Uuid]) -> DbResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM comments WHERE id = ANY($1) UNION SELECT id FROM comment_answers WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(exec)
    .await?)
}
