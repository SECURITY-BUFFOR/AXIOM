//! `mfa_methods`: second factors of a user. The secrets are sealed JSON whose shape belongs to
//! the service layer (TOTP secret, digests of backup codes, FIDO2 credential).

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct MfaRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub kind: String,
    pub name: String,
    pub is_primary: bool,
    pub secrets: Vec<u8>,
}

/// Methods of a user: primary first, then oldest first.
pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<MfaRow>> {
    Ok(sqlx::query_as(
        "SELECT * FROM mfa_methods WHERE user_id = $1 ORDER BY is_primary DESC, created, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

pub async fn get(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<Option<MfaRow>> {
    Ok(
        sqlx::query_as("SELECT * FROM mfa_methods WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// Two methods that are stored at the same moment would both be the primary one, or both stay.
async fn one_at_a_time(tx: &mut sqlx::PgConnection, user_id: Uuid) -> DbResult<()> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(tx)
        .await?;
    Ok(())
}

/// Add a method. With `primary` it becomes the only primary method of the user.
pub async fn insert(
    pool: &PgPool,
    user_id: Uuid,
    kind: &str,
    name: &str,
    primary: bool,
    secrets: &[u8],
) -> DbResult<MfaRow> {
    let mut tx = pool.begin().await?;
    one_at_a_time(&mut tx, user_id).await?;
    if primary {
        sqlx::query("UPDATE mfa_methods SET is_primary = false WHERE user_id = $1 AND is_primary")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }
    let row = sqlx::query_as(
        "INSERT INTO mfa_methods (id, user_id, kind, name, is_primary, secrets) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(kind)
    .bind(name)
    .bind(primary)
    .bind(secrets)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Store a method in place of those of its kind, which count until it is there. It is the primary
/// one if one of them was.
pub async fn replace(
    pool: &PgPool,
    user_id: Uuid,
    kind: &str,
    name: &str,
    secrets: &[u8],
) -> DbResult<MfaRow> {
    let mut tx = pool.begin().await?;
    one_at_a_time(&mut tx, user_id).await?;
    let primary: Vec<bool> = sqlx::query_scalar(
        "DELETE FROM mfa_methods WHERE user_id = $1 AND kind = $2 RETURNING is_primary",
    )
    .bind(user_id)
    .bind(kind)
    .fetch_all(&mut *tx)
    .await?;
    let row = sqlx::query_as(
        "INSERT INTO mfa_methods (id, user_id, kind, name, is_primary, secrets) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(kind)
    .bind(name)
    .bind(primary.contains(&true))
    .bind(secrets)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Replace the sealed secrets (counters, consumed backup codes).
pub async fn update_secrets(pool: &PgPool, id: Uuid, secrets: &[u8]) -> DbResult<()> {
    sqlx::query("UPDATE mfa_methods SET secrets = $2, updated = now() WHERE id = $1")
        .bind(id)
        .bind(secrets)
        .execute(pool)
        .await?;
    Ok(())
}

/// Replace the sealed secrets only if they are still `old`. `false`: another request changed
/// them first; read them again.
pub async fn replace_secrets(pool: &PgPool, id: Uuid, old: &[u8], new: &[u8]) -> DbResult<bool> {
    Ok(sqlx::query(
        "UPDATE mfa_methods SET secrets = $3, updated = now() WHERE id = $1 AND secrets = $2",
    )
    .bind(id)
    .bind(old)
    .bind(new)
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

pub async fn rename(pool: &PgPool, id: Uuid, name: &str) -> DbResult<()> {
    sqlx::query("UPDATE mfa_methods SET name = $2, updated = now() WHERE id = $1")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await?;
    Ok(())
}

/// Make `id` the primary method of its user.
pub async fn make_primary(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE mfa_methods SET is_primary = false, updated = now() WHERE user_id = $1 AND is_primary AND id <> $2")
        .bind(user_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE mfa_methods SET is_primary = true, updated = now() WHERE user_id = $1 AND id = $2",
    )
    .bind(user_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn delete(pool: &PgPool, user_id: Uuid, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query("DELETE FROM mfa_methods WHERE user_id = $1 AND id = $2")
            .bind(user_id)
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}

pub async fn delete_all(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<MfaRow>> {
    Ok(
        sqlx::query_as("DELETE FROM mfa_methods WHERE user_id = $1 RETURNING *")
            .bind(user_id)
            .fetch_all(pool)
            .await?,
    )
}
