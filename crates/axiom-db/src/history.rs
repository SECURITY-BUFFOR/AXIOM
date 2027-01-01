//! `history_entries`: snapshots of projects, sections, findings, notes, designs and templates
//! for timelines, point-in-time views and restoring.
//!
//! `model` names the kind of object, `object_id` its id (section key for sections),
//! `history_type` is `+` (created), `~` (changed) or `-` (deleted), `data` the sealed snapshot.
//! An entry collects the changes of one user within an editing window that starts at
//! `window_start`; `history_date` is the time of its newest change.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct HistoryRow {
    pub id: i64,
    pub history_date: DateTime<Utc>,
    pub window_start: DateTime<Utc>,
    pub project_id: Option<Uuid>,
    pub model: String,
    pub object_id: String,
    pub history_type: String,
    pub user_id: Option<Uuid>,
    /// Sealed JSON.
    pub data: Vec<u8>,
}

/// Identifies one object's history: section keys repeat across projects, so the project is
/// part of the key where there is one.
#[derive(Clone, Copy, Debug)]
pub struct ObjectKey<'a> {
    pub model: &'a str,
    pub object_id: &'a str,
    pub project_id: Option<Uuid>,
}

impl ObjectKey<'_> {
    /// The condition for `$1` to `$3`. PostgreSQL finds neither `IS NOT DISTINCT FROM` nor a
    /// parameter that may be NULL in an index.
    fn condition(&self) -> &'static str {
        match self.project_id {
            Some(_) => "model = $1 AND object_id = $2 AND project_id = $3",
            None => "model = $1 AND object_id = $2 AND project_id IS NULL AND $3::uuid IS NULL",
        }
    }
}

/// The newest entry of an object.
pub async fn latest<'e>(
    exec: impl PgExecutor<'e>,
    key: ObjectKey<'_>,
) -> DbResult<Option<HistoryRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT * FROM history_entries WHERE {} ORDER BY history_date DESC, id DESC LIMIT 1",
        key.condition()
    ))
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .fetch_optional(exec)
    .await?)
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    key: ObjectKey<'_>,
    history_type: &str,
    user_id: Option<Uuid>,
    data: &[u8],
) -> DbResult<HistoryRow> {
    Ok(sqlx::query_as(
        "INSERT INTO history_entries (model, object_id, project_id, history_type, user_id, data) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .bind(history_type)
    .bind(user_id)
    .bind(data)
    .fetch_one(exec)
    .await?)
}

/// Writes a newer snapshot into the last change by this user, when their editing window began
/// after `since` and the object was not created or deleted after it. False: there is none.
pub async fn merge<'e>(
    exec: impl PgExecutor<'e>,
    key: ObjectKey<'_>,
    user_id: Option<Uuid>,
    since: DateTime<Utc>,
    data: &[u8],
) -> DbResult<bool> {
    let of_object = key.condition();
    let merged = sqlx::query(&format!(
        "UPDATE history_entries SET data = $6, history_date = now() WHERE id = ( \
           SELECT id FROM history_entries WHERE {of_object} AND history_type = '~' \
             AND user_id IS NOT DISTINCT FROM $4 AND window_start > $5 \
             AND id > COALESCE((SELECT max(id) FROM history_entries \
                                WHERE {of_object} AND history_type <> '~'), 0) \
           ORDER BY id DESC LIMIT 1)"
    ))
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .bind(user_id)
    .bind(since)
    .bind(data)
    .execute(exec)
    .await?;
    Ok(merged.rows_affected() > 0)
}

/// Filter of a timeline: one object, or every object of a project.
#[derive(Clone, Copy, Debug)]
pub enum Timeline<'a> {
    Object(ObjectKey<'a>),
    /// Every entry of a project (the project itself, sections, findings, notes).
    Project(Uuid),
}

/// Newest first, `limit + 1` rows.
pub async fn timeline(
    pool: &PgPool,
    t: Timeline<'_>,
    offset: i64,
    limit: i64,
) -> DbResult<Vec<HistoryRow>> {
    match t {
        Timeline::Object(key) => Ok(sqlx::query_as(&format!(
            "SELECT * FROM history_entries WHERE {} \
             ORDER BY history_date DESC, id DESC OFFSET $4 LIMIT $5",
            key.condition()
        ))
        .bind(key.model)
        .bind(key.object_id)
        .bind(key.project_id)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(pool)
        .await?),
        Timeline::Project(pid) => Ok(sqlx::query_as(
            "SELECT * FROM history_entries WHERE project_id = $1 \
             ORDER BY history_date DESC, id DESC OFFSET $2 LIMIT $3",
        )
        .bind(pid)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(pool)
        .await?),
    }
}

/// The entry of an object in effect at `at` (newest with `history_date <= at`).
pub async fn as_of(
    pool: &PgPool,
    key: ObjectKey<'_>,
    at: DateTime<Utc>,
) -> DbResult<Option<HistoryRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT * FROM history_entries WHERE {} AND history_date <= $4 \
         ORDER BY history_date DESC, id DESC LIMIT 1",
        key.condition()
    ))
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .bind(at)
    .fetch_optional(pool)
    .await?)
}

/// The oldest entry of an object.
pub async fn first(pool: &PgPool, key: ObjectKey<'_>) -> DbResult<Option<HistoryRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT * FROM history_entries WHERE {} ORDER BY history_date, id LIMIT 1",
        key.condition()
    ))
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .fetch_optional(pool)
    .await?)
}

/// For every object of `model` in a project: the entry in effect at `at`.
pub async fn project_as_of(
    pool: &PgPool,
    project_id: Uuid,
    model: &str,
    at: DateTime<Utc>,
) -> DbResult<Vec<HistoryRow>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (object_id) * FROM history_entries \
         WHERE project_id = $1 AND model = $2 AND history_date <= $3 \
         ORDER BY object_id, history_date DESC, id DESC",
    )
    .bind(project_id)
    .bind(model)
    .bind(at)
    .fetch_all(pool)
    .await?)
}

/// Thins old history: for entries older than `hourly_before` one entry (the newest) per object
/// and hour is kept, for entries older than `daily_before` one per object and day. The entry of
/// the creation always stays: it says who created the object, and since when it exists.
pub async fn thin(
    pool: &PgPool,
    hourly_before: DateTime<Utc>,
    daily_before: DateTime<Utc>,
) -> DbResult<u64> {
    let mut removed = 0;
    for (unit, from, to) in [
        ("hour", Some(daily_before), hourly_before),
        ("day", None, daily_before),
    ] {
        removed += sqlx::query(&format!(
            "DELETE FROM history_entries h USING ( \
               SELECT id, row_number() OVER ( \
                 PARTITION BY model, object_id, project_id, date_trunc('{unit}', history_date) \
                 ORDER BY history_date DESC, id DESC) AS rn \
               FROM history_entries \
               WHERE history_type <> '+' AND history_date < $2 AND ($1::timestamptz IS NULL OR history_date >= $1)) x \
             WHERE h.id = x.id AND x.rn > 1"
        ))
        .bind(from)
        .bind(to)
        .execute(pool)
        .await?
        .rows_affected();
    }
    Ok(removed)
}

/// Removes the history of a deleted project.
pub async fn delete_project(pool: &PgPool, project_id: Uuid) -> DbResult<u64> {
    Ok(
        sqlx::query("DELETE FROM history_entries WHERE project_id = $1")
            .bind(project_id)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// Id and sealed snapshot of the next `limit` entries of a timeline after the entry `after`, for
/// finding uploads that older versions still reference.
pub async fn snapshots(
    pool: &PgPool,
    t: Timeline<'_>,
    after: i64,
    limit: i64,
) -> DbResult<Vec<(i64, Vec<u8>)>> {
    match t {
        Timeline::Object(key) => Ok(sqlx::query_as(&format!(
            "SELECT id, data FROM history_entries WHERE {} AND id > $4 ORDER BY id LIMIT $5",
            key.condition()
        ))
        .bind(key.model)
        .bind(key.object_id)
        .bind(key.project_id)
        .bind(after)
        .bind(limit)
        .fetch_all(pool)
        .await?),
        Timeline::Project(pid) => Ok(sqlx::query_as(
            "SELECT id, data FROM history_entries WHERE project_id = $1 AND id > $2 \
             ORDER BY id LIMIT $3",
        )
        .bind(pid)
        .bind(after)
        .bind(limit)
        .fetch_all(pool)
        .await?),
    }
}
