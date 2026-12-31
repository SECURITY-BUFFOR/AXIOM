//! `auth_identities`: links from external sign-in identities (OIDC, remote user) to accounts.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;
use crate::users::{Guarded, SignInWays};

#[derive(Clone, Debug, FromRow)]
pub struct IdentityRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub provider: String,
    pub identifier: String,
}

pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<IdentityRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM auth_identities WHERE user_id = $1 ORDER BY provider, identifier, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

pub async fn get(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<Option<IdentityRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM auth_identities WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// The identity for a provider and claim value (identifier compared case-insensitively).
pub async fn find(
    pool: &PgPool,
    provider: &str,
    identifier: &str,
) -> DbResult<Option<IdentityRow>> {
    let found: Option<IdentityRow> = sqlx::query_as(
        "SELECT * FROM auth_identities WHERE provider = $1 AND lower(identifier) = lower($2)",
    )
    .bind(provider)
    .bind(identifier)
    .fetch_optional(pool)
    .await?;
    // The database can take two letters for the same that are not.
    let same = |r: &IdentityRow| r.identifier.to_lowercase() == identifier.to_lowercase();
    Ok(found.filter(same))
}

/// Insert; a duplicate (provider, identifier) is reported as a unique violation.
pub async fn insert(
    pool: &PgPool,
    user_id: Uuid,
    provider: &str,
    identifier: &str,
) -> DbResult<IdentityRow> {
    Ok(sqlx::query_as(
        "INSERT INTO auth_identities (id, user_id, provider, identifier) VALUES ($1, $2, $3, $4) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(provider)
    .bind(identifier)
    .fetch_one(pool)
    .await?)
}

/// Refused with [`crate::DbError::LastSuperuser`] when no superuser could sign in
/// afterwards.
pub async fn delete(pool: &PgPool, user_id: Uuid, id: Uuid, ways: &SignInWays) -> DbResult<bool> {
    let mut change = Guarded::begin(pool, ways).await?;
    let deleted = sqlx::query("DELETE FROM auth_identities WHERE user_id = $1 AND id = $2")
        .bind(user_id)
        .bind(id)
        .execute(&mut *change.tx)
        .await?
        .rows_affected()
        > 0;
    change.commit().await?;
    Ok(deleted)
}
