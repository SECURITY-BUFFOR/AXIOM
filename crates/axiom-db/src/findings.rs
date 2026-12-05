//! `findings`: findings of a project (field data sealed). `position` is the manual order.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct FindingRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub status: String,
    pub assignee_id: Option<Uuid>,
    pub template_id: Option<Uuid>,
    pub position: i32,
    /// Sealed JSON object.
    pub data: Vec<u8>,
}

/// A new finding. `position: None` appends it after the last one.
pub struct NewFinding<'a> {
    pub id: Uuid,
    pub project_id: Uuid,
    pub status: &'a str,
    pub assignee_id: Option<Uuid>,
    pub template_id: Option<Uuid>,
    pub position: Option<i32>,
    pub data: &'a [u8],
    /// Keep the creation time (copies); `None` = now.
    pub created: Option<DateTime<Utc>>,
}

pub async fn insert<'e>(exec: impl PgExecutor<'e>, f: &NewFinding<'_>) -> DbResult<FindingRow> {
    Ok(sqlx::query_as(
        "INSERT INTO findings (id, project_id, status, assignee_id, template_id, position, data, created) \
         VALUES ($1, $2, $3, $4, $5, \
           COALESCE($6, (SELECT COALESCE(max(position), 0) + 1 FROM findings WHERE project_id = $2)), \
           $7, COALESCE($8, now())) \
         RETURNING *",
    )
    .bind(f.id)
    .bind(f.project_id)
    .bind(f.status)
    .bind(f.assignee_id)
    .bind(f.template_id)
    .bind(f.position)
    .bind(f.data)
    .bind(f.created)
    .fetch_one(exec)
    .await?)
}

pub async fn list<'e>(exec: impl PgExecutor<'e>, project_id: Uuid) -> DbResult<Vec<FindingRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM findings WHERE project_id = $1 ORDER BY position, created, id",
    )
    .bind(project_id)
    .fetch_all(exec)
    .await?)
}

pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
) -> DbResult<Option<FindingRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM findings WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    project_id: Uuid,
    id: Uuid,
    status: &str,
    assignee_id: Option<Uuid>,
    data: &[u8],
) -> DbResult<Option<FindingRow>> {
    Ok(sqlx::query_as(
        "UPDATE findings SET status = $3, assignee_id = $4, data = $5, updated = now() \
         WHERE project_id = $1 AND id = $2 RETURNING *",
    )
    .bind(project_id)
    .bind(id)
    .bind(status)
    .bind(assignee_id)
    .bind(data)
    .fetch_optional(exec)
    .await?)
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, project_id: Uuid, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM findings WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}

/// Sets the manual positions (`(finding id, position)`) in one transaction.
pub async fn set_positions(
    pool: &PgPool,
    project_id: Uuid,
    positions: &[(Uuid, i32)],
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    for (id, pos) in positions {
        sqlx::query("UPDATE findings SET position = $3 WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .bind(pos)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Which of `ids` are used already (imports keep an archive's ids only when they are free).
pub async fn taken_ids<'e>(exec: impl PgExecutor<'e>, ids: &[Uuid]) -> DbResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM findings WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(exec)
            .await?,
    )
}
