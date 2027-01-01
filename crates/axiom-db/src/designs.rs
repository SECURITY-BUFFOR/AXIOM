//! `designs`: report designs ("projecttypes") in global, private and project scope.
//!
//! The body (field definitions, sections, template, styles, preview data, default notes) is
//! sealed JSON; name, scope, status, language and tags are plain for listing and filtering.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct DesignRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub scope: String,
    pub status: String,
    pub language: String,
    pub name: String,
    pub tags: Vec<String>,
    pub owner_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub copy_of_id: Option<Uuid>,
    pub usage_count: i32,
    pub source: String,
    /// Sealed JSON.
    pub body: Vec<u8>,
}

/// Everything a design row stores besides its id, usage count and timestamps.
#[derive(Clone, Debug)]
pub struct DesignWrite<'a> {
    pub scope: &'a str,
    pub status: &'a str,
    pub language: &'a str,
    pub name: &'a str,
    pub tags: &'a [String],
    pub owner_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub copy_of_id: Option<Uuid>,
    pub source: &'a str,
    pub body: &'a [u8],
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    d: &DesignWrite<'_>,
) -> DbResult<DesignRow> {
    Ok(sqlx::query_as(
        "INSERT INTO designs (id, scope, status, language, name, tags, owner_id, project_id, \
           copy_of_id, source, body) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *",
    )
    .bind(id)
    .bind(d.scope)
    .bind(d.status)
    .bind(d.language)
    .bind(d.name)
    .bind(d.tags)
    .bind(d.owner_id)
    .bind(d.project_id)
    .bind(d.copy_of_id)
    .bind(d.source)
    .bind(d.body)
    .fetch_one(exec)
    .await?)
}

/// Rewrites a design (usage count excepted) and touches `updated`.
pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    d: &DesignWrite<'_>,
) -> DbResult<Option<DesignRow>> {
    Ok(sqlx::query_as(
        "UPDATE designs SET scope = $2, status = $3, language = $4, name = $5, tags = $6, \
           owner_id = $7, project_id = $8, copy_of_id = $9, source = $10, body = $11, \
           updated = now() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(d.scope)
    .bind(d.status)
    .bind(d.language)
    .bind(d.name)
    .bind(d.tags)
    .bind(d.owner_id)
    .bind(d.project_id)
    .bind(d.copy_of_id)
    .bind(d.source)
    .bind(d.body)
    .fetch_optional(exec)
    .await?)
}

pub async fn get<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<DesignRow>> {
    Ok(sqlx::query_as("SELECT * FROM designs WHERE id = $1")
        .bind(id)
        .fetch_optional(exec)
        .await?)
}

/// Where the design comes from.
pub async fn set_source<'e>(exec: impl PgExecutor<'e>, id: Uuid, source: &str) -> DbResult<()> {
    sqlx::query("UPDATE designs SET source = $2 WHERE id = $1")
        .bind(id)
        .bind(source)
        .execute(exec)
        .await?;
    Ok(())
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM designs WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?
        .rows_affected()
        > 0)
}

pub async fn increment_usage<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE designs SET usage_count = usage_count + 1 WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?;
    Ok(())
}

/// True when a project currently uses the design.
pub async fn in_use(pool: &PgPool, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE design_id = $1)")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

/// Filters of [`list`]. Visibility: global designs for everyone, private designs for their
/// owner, project designs for those who can see the project; `all` lifts the restriction.
#[derive(Clone, Debug, Default)]
pub struct DesignFilter {
    pub viewer: Uuid,
    pub all: bool,
    /// Empty: global and private designs.
    pub scopes: Vec<String>,
    pub search: Option<String>,
    pub status: Vec<String>,
    pub language: Vec<String>,
    pub tags: Vec<String>,
    pub ordering: Option<String>,
}

/// SQL condition: the viewer (parameter `$1`) can see project `col`, as a direct member or
/// through a group.
pub fn project_visible_sql(col: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM project_members pm WHERE pm.project_id = {col} AND pm.user_id = $1) \
          OR EXISTS (SELECT 1 FROM project_groups pg JOIN user_group_members gm \
             ON gm.group_id = pg.group_id WHERE pg.project_id = {col} AND gm.user_id = $1))"
    )
}

fn order_clause(ordering: Option<&str>) -> &'static str {
    match ordering.unwrap_or("") {
        "name" => "lower(name) ASC, created DESC",
        "-name" => "lower(name) DESC, created DESC",
        "created" => "created ASC",
        "updated" => "updated ASC",
        "-updated" => "updated DESC",
        "usage" | "usage_count" => "usage_count ASC, created DESC",
        "-usage" | "-usage_count" => "usage_count DESC, created DESC",
        _ => "created DESC",
    }
}

/// One page of designs (`limit + 1` rows so the caller can tell whether more exist).
pub async fn list(
    pool: &PgPool,
    f: &DesignFilter,
    offset: i64,
    limit: i64,
) -> DbResult<Vec<DesignRow>> {
    let scopes: Vec<String> = if f.scopes.is_empty() {
        vec!["global".into(), "private".into()]
    } else {
        f.scopes.clone()
    };
    let sql = format!(
        "SELECT * FROM designs WHERE scope = ANY($2) \
           AND ($3 OR scope = 'global' \
                OR (scope = 'private' AND owner_id = $1) \
                OR (scope = 'project' AND {visible})) \
           AND ($4::text IS NULL OR name ILIKE '%' || $4 || '%' \
                OR EXISTS (SELECT 1 FROM unnest(tags) t WHERE t ILIKE '%' || $4 || '%')) \
           AND (cardinality($5::text[]) = 0 OR status = ANY($5)) \
           AND (cardinality($6::text[]) = 0 OR language = ANY($6)) \
           AND (cardinality($7::text[]) = 0 OR tags && $7) \
         ORDER BY {order}, id LIMIT $8 OFFSET $9",
        visible = project_visible_sql("designs.project_id"),
        order = order_clause(f.ordering.as_deref()),
    );
    Ok(sqlx::query_as(&sql)
        .bind(f.viewer)
        .bind(&scopes)
        .bind(f.all)
        .bind(f.search.as_deref().map(escape_like))
        .bind(&f.status)
        .bind(&f.language)
        .bind(&f.tags)
        .bind(limit + 1)
        .bind(offset)
        .fetch_all(pool)
        .await?)
}

/// Global designs, oldest first (the template field definition is their union).
pub async fn list_global(pool: &PgPool) -> DbResult<Vec<DesignRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM designs WHERE scope = 'global' ORDER BY created, id")
            .fetch_all(pool)
            .await?,
    )
}

/// Distinct tags of global designs and of the viewer's private designs (all with `all`).
pub async fn tags(pool: &PgPool, viewer: Uuid, all: bool) -> DbResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT t FROM designs, unnest(tags) AS t \
         WHERE scope = 'global' OR (scope = 'private' AND ($2 OR owner_id = $1)) ORDER BY t",
    )
    .bind(viewer)
    .bind(all)
    .fetch_all(pool)
    .await?)
}

/// Escapes `%`, `_` and `\` for use inside an ILIKE pattern.
pub fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
