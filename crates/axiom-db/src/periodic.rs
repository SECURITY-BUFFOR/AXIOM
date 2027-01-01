//! `periodic_tasks`: one row per maintenance task, used to make sure a task runs once per
//! interval even when several processes run the scheduler.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct PeriodicRow {
    pub id: String,
    pub status: String,
    pub started: Option<DateTime<Utc>>,
    pub completed: Option<DateTime<Utc>>,
    pub last_success: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
}

/// Claim a task when it is due: never started, last started at least `interval_secs` ago and
/// not running, or running for longer than `stale_secs` (a crashed run). Atomic across
/// processes; returns true when this caller got the run.
pub async fn try_claim(
    pool: &PgPool,
    id: &str,
    interval_secs: i64,
    stale_secs: i64,
) -> DbResult<bool> {
    let claimed: Option<String> = sqlx::query_scalar(
        "INSERT INTO periodic_tasks (id, status, started) VALUES ($1, 'running', now()) \
         ON CONFLICT (id) DO UPDATE SET status = 'running', started = now() \
         WHERE (periodic_tasks.status <> 'running' \
                AND (periodic_tasks.started IS NULL \
                     OR periodic_tasks.started <= now() - make_interval(secs => $2))) \
            OR (periodic_tasks.status = 'running' \
                AND periodic_tasks.started <= now() - make_interval(secs => $3)) \
         RETURNING id",
    )
    .bind(id)
    .bind(interval_secs as f64)
    .bind(stale_secs as f64)
    .fetch_optional(pool)
    .await?;
    Ok(claimed.is_some())
}

/// Mark a run as finished (`error` = None for success).
pub async fn finish(pool: &PgPool, id: &str, error: Option<&str>) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO periodic_tasks (id, status, completed, last_success, last_error) \
           VALUES ($1, CASE WHEN $2::text IS NULL THEN 'success' ELSE 'failed' END, now(), \
                   CASE WHEN $2::text IS NULL THEN now() END, $2) \
         ON CONFLICT (id) DO UPDATE SET \
           status = CASE WHEN $2::text IS NULL THEN 'success' ELSE 'failed' END, \
           completed = now(), \
           last_success = CASE WHEN $2::text IS NULL THEN now() ELSE periodic_tasks.last_success END, \
           last_error = $2",
    )
    .bind(id)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

/// A run was cut: the task is due again right away.
pub async fn give_back(pool: &PgPool, id: &str) -> DbResult<()> {
    sqlx::query(
        "UPDATE periodic_tasks SET status = 'idle', started = NULL \
         WHERE id = $1 AND status = 'running'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list(pool: &PgPool) -> DbResult<Vec<PeriodicRow>> {
    Ok(sqlx::query_as("SELECT * FROM periodic_tasks ORDER BY id")
        .fetch_all(pool)
        .await?)
}

/// Keeps what a task found for later, over restarts and for other processes.
pub async fn set_found(pool: &PgPool, id: &str, found: &str) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO periodic_tasks (id, found) VALUES ($1, $2) \
         ON CONFLICT (id) DO UPDATE SET found = $2",
    )
    .bind(id)
    .bind(found)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn found(pool: &PgPool, id: &str) -> DbResult<Option<String>> {
    let found = sqlx::query_scalar("SELECT found FROM periodic_tasks WHERE id = $1");
    Ok(found.bind(id).fetch_optional(pool).await?.flatten())
}
