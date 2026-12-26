//! `audit_log`: security-relevant events. Details are sealed JSON.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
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

pub async fn insert(
    pool: &PgPool,
    event: &str,
    actor_id: Option<Uuid>,
    details: &[u8],
    subject_type: Option<&str>,
    subject_id: Option<Uuid>,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO audit_log (event, actor_id, details, subject_type, subject_id) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(event)
    .bind(actor_id)
    .bind(details)
    .bind(subject_type)
    .bind(subject_id)
    .execute(pool)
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

/// Newest first; fetches `limit + 1` rows so the caller can tell whether more follow.
pub async fn list(
    pool: &PgPool,
    filter: EventFilter<'_>,
    offset: i64,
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
         ORDER BY created DESC, id OFFSET $3 LIMIT $4",
    )
    .bind(code)
    .bind(area)
    .bind(offset)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?)
}
