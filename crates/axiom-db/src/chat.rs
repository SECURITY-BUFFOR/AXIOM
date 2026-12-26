//! `chat_threads`, `chat_messages`: conversations with the AI assistant.
//!
//! A thread belongs to one user (and usually one project). Its *run* columns describe the
//! agent turn that is executing or ran last: `run_state` is `idle` before the first run, then
//! `running` until the run ends as `completed`, `interrupted` (waiting for an answer),
//! `error` or `cancelled`. Only one run per thread can be `running`; [`claim_run`] takes that
//! slot atomically. Titles, run errors and message contents are sealed.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

/// A run whose heartbeat is older than this is considered dead and may be replaced.
pub const STALE_AFTER_SECONDS: i64 = 60;

#[derive(Clone, Debug, FromRow)]
pub struct ThreadRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub user_id: Uuid,
    pub project_id: Option<Uuid>,
    pub model_id: Option<String>,
    /// Sealed text.
    pub title: Vec<u8>,
    pub agent: String,
    pub run_state: String,
    pub run_id: Option<Uuid>,
    pub run_owner: Option<String>,
    pub run_heartbeat: Option<DateTime<Utc>>,
    /// Sealed text.
    pub run_error: Option<Vec<u8>>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MessageRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub thread_id: Uuid,
    pub role: String,
    /// Sealed JSON.
    pub content: Vec<u8>,
    pub seq: i64,
}

pub struct NewThread<'a> {
    pub user_id: Uuid,
    pub project_id: Option<Uuid>,
    pub title: &'a [u8],
    pub agent: &'a str,
    pub model_id: Option<&'a str>,
}

pub async fn insert_thread(pool: &PgPool, t: &NewThread<'_>) -> DbResult<ThreadRow> {
    Ok(sqlx::query_as(
        "INSERT INTO chat_threads (id, user_id, project_id, title, agent, model_id) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(t.user_id)
    .bind(t.project_id)
    .bind(t.title)
    .bind(t.agent)
    .bind(t.model_id)
    .fetch_one(pool)
    .await?)
}

pub async fn get_thread(pool: &PgPool, id: Uuid) -> DbResult<Option<ThreadRow>> {
    Ok(sqlx::query_as("SELECT * FROM chat_threads WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Threads of a user, most recently active first (`project`: only that project's).
pub async fn list_threads(
    pool: &PgPool,
    user_id: Uuid,
    project_id: Option<Uuid>,
) -> DbResult<Vec<ThreadRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM chat_threads WHERE user_id = $1 \
           AND ($2::uuid IS NULL OR project_id = $2) \
         ORDER BY updated DESC, id",
    )
    .bind(user_id)
    .bind(project_id)
    .fetch_all(pool)
    .await?)
}

/// Changes the agent mode and model used for the next runs.
pub async fn set_agent_model(
    pool: &PgPool,
    id: Uuid,
    agent: &str,
    model_id: Option<&str>,
) -> DbResult<()> {
    sqlx::query("UPDATE chat_threads SET agent = $2, model_id = $3, updated = now() WHERE id = $1")
        .bind(id)
        .bind(agent)
        .bind(model_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks `run_id` as the running run of the thread. False when another run is still running
/// (one whose heartbeat is fresh).
pub async fn claim_run(pool: &PgPool, id: Uuid, run_id: Uuid, owner: &str) -> DbResult<bool> {
    let r = sqlx::query(
        "UPDATE chat_threads SET run_state = 'running', run_id = $2, run_owner = $3, \
             run_heartbeat = now(), run_error = NULL, updated = now() \
         WHERE id = $1 AND (run_state <> 'running' \
             OR run_heartbeat IS NULL OR run_heartbeat < now() - make_interval(secs => $4))",
    )
    .bind(id)
    .bind(run_id)
    .bind(owner)
    .bind(STALE_AFTER_SECONDS as f64)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Refreshes the heartbeat of a running run. False when the run is no longer the running one
/// (cancelled, failed as stale, replaced).
pub async fn heartbeat(pool: &PgPool, id: Uuid, run_id: Uuid) -> DbResult<bool> {
    let r = sqlx::query(
        "UPDATE chat_threads SET run_heartbeat = now() \
         WHERE id = $1 AND run_id = $2 AND run_state = 'running'",
    )
    .bind(id)
    .bind(run_id)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Ends a running run with `state` (and a sealed error text). False when it was not running.
pub async fn finish_run(
    pool: &PgPool,
    id: Uuid,
    run_id: Uuid,
    state: &str,
    error: Option<&[u8]>,
) -> DbResult<bool> {
    let r = sqlx::query(
        "UPDATE chat_threads SET run_state = $3, run_error = $4, updated = now() \
         WHERE id = $1 AND run_id = $2 AND run_state = 'running'",
    )
    .bind(id)
    .bind(run_id)
    .bind(state)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

pub async fn delete_thread(pool: &PgPool, id: Uuid) -> DbResult<()> {
    sqlx::query("DELETE FROM chat_threads WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Appends a message (sealed JSON) and marks the thread as active.
pub async fn add_message(
    pool: &PgPool,
    thread_id: Uuid,
    role: &str,
    content: &[u8],
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO chat_messages (id, thread_id, role, content) VALUES ($1, $2, $3, $4)")
        .bind(Uuid::new_v4())
        .bind(thread_id)
        .bind(role)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE chat_threads SET updated = now() WHERE id = $1")
        .bind(thread_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Messages of a thread in the order they were added.
pub async fn messages(pool: &PgPool, thread_id: Uuid) -> DbResult<Vec<MessageRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM chat_messages WHERE thread_id = $1 ORDER BY seq")
            .bind(thread_id)
            .fetch_all(pool)
            .await?,
    )
}
