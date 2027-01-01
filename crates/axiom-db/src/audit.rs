//! `audit_log`: security-relevant events. Details are sealed JSON.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct AuditRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub event: String,
    pub actor_id: Option<Uuid>,
    pub subject_type: Option<String>,
    pub subject_id: Option<Uuid>,
    pub details: Vec<u8>,
}

/// An entry that is not written yet.
#[derive(Clone, Copy, Debug)]
pub struct NewEntry<'a> {
    pub event: &'a str,
    pub actor_id: Option<Uuid>,
    pub subject_type: Option<&'a str>,
    pub subject_id: Option<Uuid>,
    pub details: &'a [u8],
}

pub async fn insert(db: impl PgExecutor<'_>, entry: NewEntry<'_>) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO audit_log (event, actor_id, details, subject_type, subject_id) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(entry.event)
    .bind(entry.actor_id)
    .bind(entry.details)
    .bind(entry.subject_type)
    .bind(entry.subject_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Which events [`list`] returns.
#[derive(Clone, Copy, Debug, Default)]
pub enum EventFilter<'a> {
    #[default]
    All,
    /// Exactly this event code.
    Code(&'a str),
    /// Every code starting with `<area>.`.
    Area(&'a str),
}

/// Newest first, those after the entry `after` in this order.
pub async fn list(
    pool: &PgPool,
    filter: EventFilter<'_>,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> DbResult<Vec<AuditRow>> {
    let (code, area) = match filter {
        EventFilter::All => (None, None),
        EventFilter::Code(c) => (Some(c), None),
        EventFilter::Area(a) => (None, Some(format!("{a}."))),
    };
    Ok(sqlx::query_as(
        "SELECT * FROM audit_log WHERE ($1::text IS NULL OR event = $1) \
         AND ($2::text IS NULL OR starts_with(event, $2)) \
         AND ($3::timestamptz IS NULL OR (created, id) < ($3, $4)) \
         ORDER BY created DESC, id DESC LIMIT $5",
    )
    .bind(code)
    .bind(area)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit)
    .fetch_all(pool)
    .await?)
}
