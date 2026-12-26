//! `user_groups`, `user_group_members`: named sets of users. Attaching groups to projects
//! (`project_groups`) is in [`crate::projects`] (`groups`, `set_groups`, `group_members`).

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub name: String,
    pub description: String,
}

/// `%text%` for `ILIKE` with the wildcard characters of `text` escaped.
fn like_pattern(text: &str) -> String {
    let escaped = text
        .trim()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// Every group (by name), optionally only those whose name or description contains `search`
/// (ignoring case).
pub async fn list(pool: &PgPool, search: Option<&str>) -> DbResult<Vec<GroupRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM user_groups \
         WHERE $1::text IS NULL OR name ILIKE $1 OR description ILIKE $1 \
         ORDER BY lower(name), id",
    )
    .bind(search.map(like_pattern))
    .fetch_all(pool)
    .await?)
}

pub async fn get<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<GroupRow>> {
    Ok(sqlx::query_as("SELECT * FROM user_groups WHERE id = $1")
        .bind(id)
        .fetch_optional(exec)
        .await?)
}

/// True when a group other than `except` has this name, ignoring case.
pub async fn name_taken(pool: &PgPool, name: &str, except: Option<Uuid>) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_groups \
           WHERE lower(name) = lower($1) AND ($2::uuid IS NULL OR id <> $2))",
    )
    .bind(name)
    .bind(except)
    .fetch_one(pool)
    .await?)
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    name: &str,
    description: &str,
) -> DbResult<GroupRow> {
    Ok(sqlx::query_as(
        "INSERT INTO user_groups (id, name, description) VALUES ($1, $2, $3) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(name)
    .bind(description)
    .fetch_one(exec)
    .await?)
}

pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    id: Uuid,
    name: &str,
    description: &str,
) -> DbResult<Option<GroupRow>> {
    Ok(sqlx::query_as(
        "UPDATE user_groups SET name = $2, description = $3, updated = now() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(name)
    .bind(description)
    .fetch_optional(exec)
    .await?)
}

/// Deletes a group; its memberships and project attachments go with it.
pub async fn delete<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM user_groups WHERE id = $1")
        .bind(id)
        .execute(exec)
        .await?
        .rows_affected()
        > 0)
}

/// `(group id, user id)` for every member of the given groups, by username.
pub async fn members(pool: &PgPool, group_ids: &[Uuid]) -> DbResult<Vec<(Uuid, Uuid)>> {
    Ok(sqlx::query_as(
        "SELECT gm.group_id, gm.user_id FROM user_group_members gm \
         JOIN users u ON u.id = gm.user_id \
         WHERE gm.group_id = ANY($1) ORDER BY lower(u.username), u.id",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await?)
}

/// Replaces the members of a group.
pub async fn set_members(pool: &PgPool, group_id: Uuid, user_ids: &[Uuid]) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM user_group_members WHERE group_id = $1 AND NOT (user_id = ANY($2))")
        .bind(group_id)
        .bind(user_ids)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO user_group_members (group_id, user_id) \
         SELECT $1, u FROM unnest($2::uuid[]) AS u ON CONFLICT (group_id, user_id) DO NOTHING",
    )
    .bind(group_id)
    .bind(user_ids)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE user_groups SET updated = now() WHERE id = $1")
        .bind(group_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Projects the group is attached to.
pub async fn projects(pool: &PgPool, group_id: Uuid) -> DbResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT project_id FROM project_groups WHERE group_id = $1")
            .bind(group_id)
            .fetch_all(pool)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(super::like_pattern(" a%b_c\\ "), "%a\\%b\\_c\\\\%");
    }
}
