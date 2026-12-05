//! Live collaboration: the event log (`collab_events`), the pruning watermark per stream
//! (`collab_pruned`) and the connected clients (`collab_clients`).
//!
//! A stream is identified by `related_id` (a project, or a user for personal notes). Versions
//! are allocated by the caller while it holds the stream's advisory lock ([`lock`]): the next
//! version is [`head`] + 1, so versions of a stream are gap-free and commit in order.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct EventRow {
    pub id: i64,
    pub created: DateTime<Utc>,
    pub related_id: Uuid,
    pub version: i64,
    pub path: String,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub client_id: Option<String>,
    /// Sealed JSON.
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ClientRow {
    pub client_id: String,
    pub channel: String,
    pub user_id: Option<Uuid>,
    pub transport: String,
    pub created: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

/// Lock key of a stream (namespaced so it cannot collide with other advisory locks).
fn lock_key(related_id: Uuid) -> String {
    format!("axiom-collab:{related_id}")
}

/// Takes the stream's advisory lock until the end of the current transaction: exclusive for
/// writers, shared for readers that need a consistent snapshot and version.
pub async fn lock(conn: &mut PgConnection, related_id: Uuid, shared: bool) -> DbResult<()> {
    let sql = if shared {
        "SELECT pg_advisory_xact_lock_shared(hashtextextended($1, 0))"
    } else {
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))"
    };
    sqlx::query(sql)
        .bind(lock_key(related_id))
        .execute(conn)
        .await?;
    Ok(())
}

/// The current version of a stream: the newest event, or the pruning watermark (0 when the
/// stream never had events).
pub async fn head<'e>(exec: impl PgExecutor<'e>, related_id: Uuid) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT GREATEST( \
           COALESCE((SELECT max(version) FROM collab_events WHERE related_id = $1), 0), \
           COALESCE((SELECT version FROM collab_pruned WHERE related_id = $1), 0))::bigint",
    )
    .bind(related_id)
    .fetch_one(exec)
    .await?)
}

/// Highest version removed from the stream (0 when nothing was pruned).
pub async fn pruned<'e>(exec: impl PgExecutor<'e>, related_id: Uuid) -> DbResult<i64> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE((SELECT version FROM collab_pruned WHERE related_id = $1), 0)::bigint",
    )
    .bind(related_id)
    .fetch_one(exec)
    .await?)
}

pub struct NewEvent<'a> {
    pub related_id: Uuid,
    pub version: i64,
    pub path: &'a str,
    pub kind: &'a str,
    pub client_id: Option<&'a str>,
    pub data: &'a [u8],
}

pub async fn insert<'e>(exec: impl PgExecutor<'e>, e: &NewEvent<'_>) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO collab_events (related_id, version, path, type, client_id, data) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(e.related_id)
    .bind(e.version)
    .bind(e.path)
    .bind(e.kind)
    .bind(e.client_id)
    .bind(e.data)
    .execute(exec)
    .await?;
    Ok(())
}

/// Events of a stream with `after < version <= upto` (all newer ones without `upto`), oldest
/// first.
pub async fn since<'e>(
    exec: impl PgExecutor<'e>,
    related_id: Uuid,
    after: i64,
    upto: Option<i64>,
) -> DbResult<Vec<EventRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM collab_events WHERE related_id = $1 AND version > $2 \
           AND ($3::bigint IS NULL OR version <= $3) ORDER BY version",
    )
    .bind(related_id)
    .bind(after)
    .bind(upto)
    .fetch_all(exec)
    .await?)
}

/// Removes events created before `before` and raises the watermark of their streams.
/// Returns the number of removed events.
pub async fn prune<'e>(exec: impl PgExecutor<'e>, before: DateTime<Utc>) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "WITH gone AS ( \
           DELETE FROM collab_events WHERE created < $1 RETURNING related_id, version \
         ), marks AS ( \
           INSERT INTO collab_pruned (related_id, version) \
           SELECT related_id, max(version) FROM gone GROUP BY related_id \
           ON CONFLICT (related_id) DO UPDATE \
             SET version = GREATEST(collab_pruned.version, EXCLUDED.version) \
           RETURNING 1 \
         ) SELECT count(*) FROM gone",
    )
    .bind(before)
    .fetch_one(exec)
    .await?)
}

/// Forgets a stream entirely (its project or user was deleted).
pub async fn forget(pool: &PgPool, related_id: Uuid) -> DbResult<()> {
    sqlx::query("DELETE FROM collab_events WHERE related_id = $1")
        .bind(related_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM collab_pruned WHERE related_id = $1")
        .bind(related_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---- clients ----

/// Registers a client (or marks it as seen again). Returns true when it was not known yet.
pub async fn upsert_client<'e>(
    exec: impl PgExecutor<'e>,
    channel: &str,
    client_id: &str,
    user_id: Option<Uuid>,
    transport: &str,
) -> DbResult<bool> {
    // `xmax = 0` holds for a freshly inserted row.
    Ok(sqlx::query_scalar(
        "INSERT INTO collab_clients (channel, client_id, user_id, transport) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (channel, client_id) DO UPDATE \
           SET last_seen = now(), transport = EXCLUDED.transport \
         RETURNING (xmax = 0)",
    )
    .bind(channel)
    .bind(client_id)
    .bind(user_id)
    .bind(transport)
    .fetch_one(exec)
    .await?)
}

/// Marks a client as alive.
pub async fn touch_client<'e>(
    exec: impl PgExecutor<'e>,
    channel: &str,
    client_id: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE collab_clients SET last_seen = now() WHERE channel = $1 AND client_id = $2",
    )
    .bind(channel)
    .bind(client_id)
    .execute(exec)
    .await?;
    Ok(())
}

pub async fn remove_client<'e>(
    exec: impl PgExecutor<'e>,
    channel: &str,
    client_id: &str,
) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM collab_clients WHERE channel = $1 AND client_id = $2")
            .bind(channel)
            .bind(client_id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}

/// Clients of a channel seen after `alive_since`, oldest first.
pub async fn clients<'e>(
    exec: impl PgExecutor<'e>,
    channel: &str,
    alive_since: DateTime<Utc>,
) -> DbResult<Vec<ClientRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM collab_clients WHERE channel = $1 AND last_seen > $2 \
         ORDER BY created, client_id",
    )
    .bind(channel)
    .bind(alive_since)
    .fetch_all(exec)
    .await?)
}

/// Removes clients not seen since `before`; returns them (so their channels hear about it).
pub async fn prune_clients<'e>(
    exec: impl PgExecutor<'e>,
    before: DateTime<Utc>,
) -> DbResult<Vec<ClientRow>> {
    Ok(
        sqlx::query_as("DELETE FROM collab_clients WHERE last_seen < $1 RETURNING *")
            .bind(before)
            .fetch_all(exec)
            .await?,
    )
}

/// Moves a comment to another field path (list items were reordered).
pub async fn move_comment<'e>(exec: impl PgExecutor<'e>, id: Uuid, path: &str) -> DbResult<()> {
    sqlx::query("UPDATE comments SET field_path = $2 WHERE id = $1")
        .bind(id)
        .bind(path)
        .execute(exec)
        .await?;
    Ok(())
}
