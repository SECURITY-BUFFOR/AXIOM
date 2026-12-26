//! `sections`: report sections of a project (field data sealed). A section is addressed by the
//! id of the design's report section (`section_key`).

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub section_key: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub status: String,
    pub assignee_id: Option<Uuid>,
    /// Sealed JSON object.
    pub data: Vec<u8>,
}

pub async fn list<'e>(exec: impl PgExecutor<'e>, project_id: Uuid) -> DbResult<Vec<SectionRow>> {
    Ok(
        sqlx::query_as(
            "SELECT * FROM sections WHERE project_id = $1 ORDER BY created, section_key",
        )
        .bind(project_id)
        .fetch_all(exec)
        .await?,
    )
}

pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    key: &str,
) -> DbResult<Option<SectionRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM sections WHERE project_id = $1 AND section_key = $2")
            .bind(project_id)
            .bind(key)
            .fetch_optional(exec)
            .await?,
    )
}

/// Inserts or replaces a section.
pub async fn upsert<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    key: &str,
    status: &str,
    assignee_id: Option<Uuid>,
    data: &[u8],
) -> DbResult<SectionRow> {
    Ok(sqlx::query_as(
        "INSERT INTO sections (project_id, section_key, status, assignee_id, data) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (project_id, section_key) DO UPDATE SET status = EXCLUDED.status, \
           assignee_id = EXCLUDED.assignee_id, data = EXCLUDED.data, updated = now() \
         RETURNING *",
    )
    .bind(project_id)
    .bind(key)
    .bind(status)
    .bind(assignee_id)
    .bind(data)
    .fetch_one(exec)
    .await?)
}

/// Removes the sections whose key is not in `keep`.
pub async fn delete_others<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    keep: &[String],
) -> DbResult<()> {
    sqlx::query("DELETE FROM sections WHERE project_id = $1 AND NOT (section_key = ANY($2))")
        .bind(project_id)
        .bind(keep)
        .execute(exec)
        .await?;
    Ok(())
}
