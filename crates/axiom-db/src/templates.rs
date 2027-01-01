//! `finding_templates`, `template_translations`: finding templates and their translations
//! (exactly one main translation per template; data sealed).

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct TemplateRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub tags: Vec<String>,
    pub usage_count: i32,
    pub search_dirty: bool,
    pub source: String,
    pub copy_of_id: Option<Uuid>,
}

#[derive(Clone, Debug, FromRow)]
pub struct TranslationRow {
    pub id: Uuid,
    pub template_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub language: String,
    pub is_main: bool,
    pub status: String,
    /// Sealed JSON object.
    pub data: Vec<u8>,
}

/// Filters for template lists. Template data is sealed, so the service applies `search`,
/// `language`, `status` and `risk_level` after opening it; `tags` and `ordering` by usage and
/// dates are applied here.
#[derive(Clone, Debug, Default)]
pub struct TemplateListFilter {
    pub search: Option<String>,
    pub language: Vec<String>,
    pub status: Vec<String>,
    pub risk_level: Vec<String>,
    pub tags: Vec<String>,
    pub ordering: Option<String>,
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    tags: &[String],
    source: &str,
    copy_of_id: Option<Uuid>,
) -> DbResult<TemplateRow> {
    Ok(sqlx::query_as(
        "INSERT INTO finding_templates (id, tags, source, copy_of_id) VALUES ($1, $2, $3, $4) RETURNING *",
    )
    .bind(id)
    .bind(tags)
    .bind(source)
    .bind(copy_of_id)
    .fetch_one(exec)
    .await?)
}

pub async fn get<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<TemplateRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM finding_templates WHERE id = $1")
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// Sets the tags (or only touches `updated` when `tags` is `None`) and marks for re-indexing.
pub async fn touch<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    tags: Option<&[String]>,
) -> DbResult<Option<TemplateRow>> {
    Ok(sqlx::query_as(
        "UPDATE finding_templates SET tags = COALESCE($2, tags), updated = now(), search_dirty = true \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(tags)
    .fetch_optional(exec)
    .await?)
}

pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM finding_templates WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?
        .rows_affected()
        > 0)
}

pub async fn increment_usage<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE finding_templates SET usage_count = usage_count + 1 WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?;
    Ok(())
}

/// The templates with one of the tags, languages and states that are asked for, in order. What
/// is sealed, a search or the risk, is up to the caller. `window` is an offset and a limit.
pub async fn list(
    pool: &PgPool,
    f: &TemplateListFilter,
    window: Option<(i64, i64)>,
) -> DbResult<Vec<TemplateRow>> {
    let order = match f.ordering.as_deref().unwrap_or("") {
        "usage" | "usage_count" => "usage_count ASC, created DESC",
        "-usage" | "-usage_count" => "usage_count DESC, created DESC",
        "created" => "created ASC",
        "updated" => "updated ASC",
        "-updated" => "updated DESC",
        _ => "created DESC",
    };
    let has = |column: &str, n: u8| {
        format!(
            "(cardinality(${n}::text[]) = 0 OR EXISTS (SELECT 1 FROM template_translations t \
             WHERE t.template_id = finding_templates.id AND t.{column} = ANY(${n})))"
        )
    };
    let sql = format!(
        "SELECT * FROM finding_templates \
         WHERE (cardinality($1::text[]) = 0 OR tags && $1) AND {} AND {} \
         ORDER BY {order}, id OFFSET $4 LIMIT $5",
        has("language", 2),
        has("status", 3)
    );
    let (offset, limit) = window.unzip();
    Ok(sqlx::query_as(&sql)
        .bind(&f.tags)
        .bind(&f.language)
        .bind(&f.status)
        .bind(offset.unwrap_or(0))
        .bind(limit)
        .fetch_all(pool)
        .await?)
}

pub async fn tags(pool: &PgPool) -> DbResult<Vec<String>> {
    Ok(
        sqlx::query_scalar(
            "SELECT DISTINCT t FROM finding_templates, unnest(tags) AS t ORDER BY t",
        )
        .fetch_all(pool)
        .await?,
    )
}

/// Translations of the given templates, main translation first.
pub async fn translations<'e>(
    exec: impl PgExecutor<'e>,
    template_ids: &[Uuid],
) -> DbResult<Vec<TranslationRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM template_translations WHERE template_id = ANY($1) \
         ORDER BY template_id, is_main DESC, created, language",
    )
    .bind(template_ids)
    .fetch_all(exec)
    .await?)
}

pub async fn insert_translation<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    template_id: Uuid,
    language: &str,
    is_main: bool,
    status: &str,
    data: &[u8],
) -> DbResult<TranslationRow> {
    Ok(sqlx::query_as(
        "INSERT INTO template_translations (id, template_id, language, is_main, status, data) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(id)
    .bind(template_id)
    .bind(language)
    .bind(is_main)
    .bind(status)
    .bind(data)
    .fetch_one(exec)
    .await?)
}

pub async fn update_translation<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    language: &str,
    is_main: bool,
    status: &str,
    data: &[u8],
) -> DbResult<Option<TranslationRow>> {
    Ok(sqlx::query_as(
        "UPDATE template_translations SET language = $2, is_main = $3, status = $4, data = $5, \
           updated = now() WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(language)
    .bind(is_main)
    .bind(status)
    .bind(data)
    .fetch_optional(exec)
    .await?)
}

/// Clears the main flag of every translation of a template (before another becomes main).
pub async fn clear_main<'e>(exec: impl PgExecutor<'e>, template_id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE template_translations SET is_main = false WHERE template_id = $1")
        .bind(template_id)
        .execute(exec)
        .await?;
    Ok(())
}

/// The template a translation belongs to.
pub async fn of_translation(pool: &PgPool, id: Uuid) -> DbResult<Option<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT template_id FROM template_translations WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn delete_translation<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM template_translations WHERE id = $1")
            .bind(id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}
