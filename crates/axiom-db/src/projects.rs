//! `projects`, `project_members` (and reading `project_groups`): projects and who can open them.
//!
//! The project name and the `extra` JSON are sealed; filtering by name happens in the service
//! after opening them.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;
use crate::designs::project_visible_sql;

#[derive(Clone, Debug, FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    /// Sealed text.
    pub name: Vec<u8>,
    pub design_id: Uuid,
    pub language: String,
    pub tags: Vec<String>,
    pub readonly: bool,
    pub finished: Option<DateTime<Utc>>,
    pub override_finding_order: bool,
    pub copy_of_id: Option<Uuid>,
    /// Sealed JSON.
    pub extra: Option<Vec<u8>>,
    pub search_dirty: bool,
    pub source: String,
}

/// The stored columns of a project besides id, timestamps and the search flag.
#[derive(Clone, Debug)]
pub struct ProjectWrite<'a> {
    pub name: &'a [u8],
    pub design_id: Uuid,
    pub language: &'a str,
    pub tags: &'a [String],
    pub readonly: bool,
    pub finished: Option<DateTime<Utc>>,
    pub override_finding_order: bool,
    pub copy_of_id: Option<Uuid>,
    pub extra: Option<&'a [u8]>,
    pub source: &'a str,
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    p: &ProjectWrite<'_>,
) -> DbResult<ProjectRow> {
    Ok(sqlx::query_as(
        "INSERT INTO projects (id, name, design_id, language, tags, readonly, finished, \
           override_finding_order, copy_of_id, extra, source) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *",
    )
    .bind(id)
    .bind(p.name)
    .bind(p.design_id)
    .bind(p.language)
    .bind(p.tags)
    .bind(p.readonly)
    .bind(p.finished)
    .bind(p.override_finding_order)
    .bind(p.copy_of_id)
    .bind(p.extra)
    .bind(p.source)
    .fetch_one(exec)
    .await?)
}

/// Rewrites the project's columns, touches `updated` and marks it for re-indexing.
pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    p: &ProjectWrite<'_>,
) -> DbResult<Option<ProjectRow>> {
    Ok(sqlx::query_as(
        "UPDATE projects SET name = $2, design_id = $3, language = $4, tags = $5, readonly = $6, \
           finished = $7, override_finding_order = $8, copy_of_id = $9, extra = $10, source = $11, \
           updated = now(), search_dirty = true \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(p.name)
    .bind(p.design_id)
    .bind(p.language)
    .bind(p.tags)
    .bind(p.readonly)
    .bind(p.finished)
    .bind(p.override_finding_order)
    .bind(p.copy_of_id)
    .bind(p.extra)
    .bind(p.source)
    .fetch_optional(exec)
    .await?)
}

/// Touches `updated` and marks the project for re-indexing (after content changes).
pub async fn touch<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE projects SET updated = now(), search_dirty = true WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?;
    Ok(())
}

pub async fn find_by_id<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<ProjectRow>> {
    Ok(sqlx::query_as("SELECT * FROM projects WHERE id = $1")
        .bind(id)
        .fetch_optional(exec)
        .await?)
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?
        .rows_affected()
        > 0)
}

/// Filters of [`list`].
#[derive(Clone, Debug, Default)]
pub struct ProjectFilter {
    pub viewer: Uuid,
    /// See every project (project admins, superusers in admin mode).
    pub all: bool,
    pub readonly: Option<bool>,
    pub tags: Vec<String>,
}

/// Visible projects, newest first (all of them: names are sealed, so search and paging happen
/// in the service).
pub async fn list(pool: &PgPool, f: &ProjectFilter) -> DbResult<Vec<ProjectRow>> {
    let sql = format!(
        "SELECT * FROM projects WHERE ($2 OR {visible}) \
           AND ($3::boolean IS NULL OR readonly = $3) \
           AND (cardinality($4::text[]) = 0 OR tags && $4) \
         ORDER BY created DESC, id",
        visible = project_visible_sql("projects.id"),
    );
    Ok(sqlx::query_as(&sql)
        .bind(f.viewer)
        .bind(f.all)
        .bind(f.readonly)
        .bind(&f.tags)
        .fetch_all(pool)
        .await?)
}

/// True when `user_id` is a member of the project, directly or through a group.
pub async fn is_member(pool: &PgPool, project_id: Uuid, user_id: Uuid) -> DbResult<bool> {
    let sql = format!("SELECT {}", project_visible_sql("$2"));
    Ok(sqlx::query_scalar(&sql)
        .bind(user_id)
        .bind(project_id)
        .fetch_one(pool)
        .await?)
}

/// Distinct tags of the visible projects.
pub async fn tags(pool: &PgPool, viewer: Uuid, all: bool) -> DbResult<Vec<String>> {
    let sql = format!(
        "SELECT DISTINCT t FROM projects, unnest(tags) AS t WHERE $2 OR {} ORDER BY t",
        project_visible_sql("projects.id")
    );
    Ok(sqlx::query_scalar(&sql)
        .bind(viewer)
        .bind(all)
        .fetch_all(pool)
        .await?)
}

#[derive(Clone, Debug, FromRow)]
pub struct MemberRow {
    pub project_id: Uuid,
    pub user_id: Uuid,
    pub roles: Vec<String>,
}

/// Direct members of the given projects.
pub async fn members(pool: &PgPool, project_ids: &[Uuid]) -> DbResult<Vec<MemberRow>> {
    Ok(sqlx::query_as(
        "SELECT pm.project_id, pm.user_id, pm.roles FROM project_members pm \
         JOIN users u ON u.id = pm.user_id \
         WHERE pm.project_id = ANY($1) ORDER BY pm.project_id, lower(u.username)",
    )
    .bind(project_ids)
    .fetch_all(pool)
    .await?)
}

/// Replaces the direct members of a project. Returns `(added, removed)` user ids.
pub async fn set_members(
    pool: &PgPool,
    project_id: Uuid,
    members: &[(Uuid, Vec<String>)],
) -> DbResult<(Vec<Uuid>, Vec<Uuid>)> {
    let mut tx = pool.begin().await?;
    let before: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM project_members WHERE project_id = $1")
            .bind(project_id)
            .fetch_all(&mut *tx)
            .await?;
    let ids: Vec<Uuid> = members.iter().map(|(u, _)| *u).collect();
    sqlx::query("DELETE FROM project_members WHERE project_id = $1 AND NOT (user_id = ANY($2))")
        .bind(project_id)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    for (user_id, roles) in members {
        sqlx::query(
            "INSERT INTO project_members (project_id, user_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, user_id) DO UPDATE SET roles = EXCLUDED.roles",
        )
        .bind(project_id)
        .bind(user_id)
        .bind(roles)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let added = ids
        .iter()
        .filter(|u| !before.contains(u))
        .copied()
        .collect();
    let removed = before.into_iter().filter(|u| !ids.contains(u)).collect();
    Ok((added, removed))
}

/// A group attached to a project.
#[derive(Clone, Debug, FromRow)]
pub struct ProjectGroupRow {
    pub project_id: Uuid,
    pub group_id: Uuid,
    pub name: String,
    pub roles: Vec<String>,
}

pub async fn groups(pool: &PgPool, project_ids: &[Uuid]) -> DbResult<Vec<ProjectGroupRow>> {
    Ok(sqlx::query_as(
        "SELECT pg.project_id, pg.group_id, g.name, pg.roles FROM project_groups pg \
         JOIN user_groups g ON g.id = pg.group_id \
         WHERE pg.project_id = ANY($1) ORDER BY pg.project_id, lower(g.name)",
    )
    .bind(project_ids)
    .fetch_all(pool)
    .await?)
}

/// `(project_id, group_id, user_id)` for every user who reaches a project through a group.
pub async fn group_members(
    pool: &PgPool,
    project_ids: &[Uuid],
) -> DbResult<Vec<(Uuid, Uuid, Uuid)>> {
    Ok(sqlx::query_as(
        "SELECT pg.project_id, pg.group_id, gm.user_id FROM project_groups pg \
         JOIN user_group_members gm ON gm.group_id = pg.group_id \
         WHERE pg.project_id = ANY($1)",
    )
    .bind(project_ids)
    .fetch_all(pool)
    .await?)
}

/// Marks a project as finished at `when`.
pub async fn finish<'e>(exec: impl PgExecutor<'e>, id: Uuid, when: DateTime<Utc>) -> DbResult<()> {
    sqlx::query("UPDATE projects SET readonly = true, finished = $2 WHERE id = $1")
        .bind(id)
        .bind(when)
        .execute(exec)
        .await?;
    Ok(())
}

/// Replaces the groups attached to a project (`(group id, roles)`); unknown group ids are
/// skipped by the caller beforehand.
pub async fn set_groups(
    pool: &PgPool,
    project_id: Uuid,
    groups: &[(Uuid, Vec<String>)],
) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    let ids: Vec<Uuid> = groups.iter().map(|(g, _)| *g).collect();
    sqlx::query("DELETE FROM project_groups WHERE project_id = $1 AND NOT (group_id = ANY($2))")
        .bind(project_id)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    for (group_id, roles) in groups {
        sqlx::query(
            "INSERT INTO project_groups (project_id, group_id, roles) VALUES ($1, $2, $3) \
             ON CONFLICT (project_id, group_id) DO UPDATE SET roles = EXCLUDED.roles",
        )
        .bind(project_id)
        .bind(group_id)
        .bind(roles)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Ids of the existing groups among `ids`.
pub async fn existing_groups(pool: &PgPool, ids: &[Uuid]) -> DbResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM user_groups WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?,
    )
}
