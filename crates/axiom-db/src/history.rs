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

/// The newest entry of an object.
pub async fn latest<'e>(
    exec: impl PgExecutor<'e>,
    key: ObjectKey<'_>,
) -> DbResult<Option<HistoryRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM history_entries WHERE model = $1 AND object_id = $2 \
           AND project_id IS NOT DISTINCT FROM $3 \
         ORDER BY history_date DESC, id DESC LIMIT 1",
    )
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

/// Replaces the snapshot of an entry with a newer one (same user, same editing window).
pub async fn merge<'e>(exec: impl PgExecutor<'e>, id: i64, data: &[u8]) -> DbResult<()> {
    sqlx::query("UPDATE history_entries SET data = $2, history_date = now() WHERE id = $1")
        .bind(id)
        .bind(data)
        .execute(exec)
        .await?;
    Ok(())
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
        Timeline::Object(key) => Ok(sqlx::query_as(
            "SELECT * FROM history_entries WHERE model = $1 AND object_id = $2 \
               AND project_id IS NOT DISTINCT FROM $3 \
             ORDER BY history_date DESC, id DESC OFFSET $4 LIMIT $5",
        )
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
    Ok(sqlx::query_as(
        "SELECT * FROM history_entries WHERE model = $1 AND object_id = $2 \
           AND project_id IS NOT DISTINCT FROM $3 AND history_date <= $4 \
         ORDER BY history_date DESC, id DESC LIMIT 1",
    )
    .bind(key.model)
    .bind(key.object_id)
    .bind(key.project_id)
    .bind(at)
    .fetch_optional(pool)
    .await?)
}

/// The oldest entry of an object.
pub async fn first(pool: &PgPool, key: ObjectKey<'_>) -> DbResult<Option<HistoryRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM history_entries WHERE model = $1 AND object_id = $2 \
           AND project_id IS NOT DISTINCT FROM $3 \
         ORDER BY history_date, id LIMIT 1",
    )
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
/// and hour is kept, for entries older than `daily_before` one per object and day.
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
               WHERE history_date < $2 AND ($1::timestamptz IS NULL OR history_date >= $1)) x \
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

/// Id and sealed snapshot of the next `limit` history entries of a project after the entry
/// `after` (sections, findings, notes, the project itself), for finding uploads that older
/// versions still reference.
pub async fn project_snapshots(
    pool: &PgPool,
    project_id: Uuid,
    after: i64,
    limit: i64,
) -> DbResult<Vec<(i64, Vec<u8>)>> {
    Ok(sqlx::query_as(
        "SELECT id, data FROM history_entries WHERE project_id = $1 AND id > $2 \
         ORDER BY id LIMIT $3",
    )
    .bind(project_id)
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}
