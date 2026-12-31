//! API tokens: `Authorization: Bearer axiom_<base64(uuid:hex)>`.
//! Stored as unsalted SHA3-256 (`sha3_256$$<hex>`); the plaintext is 256 random bits so salting adds nothing.

use axiom_db::api_tokens::ApiTokenRow;
use base64::Engine;
use chrono::{NaiveDate, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::users::User;
use crate::{ApiError, AppContext};

pub const PREFIXES: &[&str] = &["axiom_"];
const HASH_PREFIX: &str = "sha3_256$$";

pub fn hash_token(plaintext: &str) -> String {
    format!(
        "{HASH_PREFIX}{}",
        axiom_crypto::hash::sha3_256_hex(plaintext.as_bytes())
    )
}

pub fn verify_token(plaintext: &str, stored: &str) -> bool {
    axiom_crypto::hash::constant_time_eq(hash_token(plaintext).as_bytes(), stored.as_bytes())
}

pub fn format_token(id: Uuid, plaintext: &str) -> String {
    format!(
        "axiom_{}",
        base64::engine::general_purpose::STANDARD.encode(format!("{id}:{plaintext}"))
    )
}

/// Split a presented token into `(id, secret)`.
pub fn parse_token(token: &str) -> Option<(Uuid, String)> {
    let rest = PREFIXES.iter().find_map(|p| token.strip_prefix(p))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(rest.as_bytes())
        .ok()?;
    let s = String::from_utf8(decoded).ok()?;
    let (id, secret) = s.split_once(':')?;
    Some((Uuid::parse_str(id).ok()?, secret.to_string()))
}

const INACTIVE_OWNER: &str =
    "The account this API token belongs to is deactivated or no longer exists.";

/// Authenticate a bearer token. Always performs a hash comparison to keep timing uniform.
pub async fn authenticate(ctx: &AppContext, bearer: &str) -> Result<(User, ApiTokenRow), ApiError> {
    let (id, secret) = parse_token(bearer.trim())
        .ok_or_else(|| ApiError::auth_failed("The API token is malformed."))?;
    let row = axiom_db::api_tokens::find_by_id(&ctx.db.pool, id).await?;
    let stored = row
        .as_ref()
        .map(|r| r.token_hash.as_str())
        .unwrap_or("sha3_256$$0000000000000000000000000000000000000000000000000000000000000000");
    if !verify_token(&secret, stored) {
        return Err(ApiError::auth_failed("The API token is not valid."));
    }
    let row = row.expect("verified token exists");
    let user = crate::users::UserService::get(ctx, row.user_id)
        .await?
        .ok_or_else(|| ApiError::auth_failed(INACTIVE_OWNER))?;
    if !user.is_active {
        return Err(ApiError::auth_failed(INACTIVE_OWNER));
    }
    if has_expired(&row) {
        return Err(ApiError::auth_failed("The API token has expired."));
    }
    if row
        .last_used
        .is_none_or(|t| t < Utc::now() - chrono::Duration::minutes(5))
    {
        let _ = axiom_db::api_tokens::touch_last_used(&ctx.db.pool, row.id).await;
    }
    Ok((user, row))
}

/// Whether a token has administrator rights now; nothing when it was removed or has expired.
pub async fn still_allows(ctx: &AppContext, id: Uuid) -> Result<Option<bool>, ApiError> {
    let row = axiom_db::api_tokens::find_by_id(&ctx.db.pool, id).await?;
    Ok(row
        .filter(|r| !has_expired(r))
        .map(|r| r.admin_permissions_enabled))
}

fn has_expired(row: &ApiTokenRow) -> bool {
    row.expire_date.is_some_and(|d| d < Utc::now().date_naive())
}

pub struct CreatedToken {
    pub row: ApiTokenRow,
    pub token: String,
}

pub async fn create(
    ctx: &AppContext,
    user: &User,
    name: &str,
    expire_date: Option<NaiveDate>,
    admin_permissions_enabled: bool,
    actor: Option<&User>,
) -> Result<CreatedToken, ApiError> {
    if name.chars().count() > 255 {
        return Err(ApiError::field(
            "name",
            "Names can have at most 255 characters.",
        ));
    }
    if expire_date.is_some_and(|d| d < Utc::now().date_naive()) {
        return Err(ApiError::field(
            "expire_date",
            "The expiry date is in the past.",
        ));
    }
    if admin_permissions_enabled && !user.is_superuser {
        return Err(ApiError::field_errors(vec![(
            "admin_permissions_enabled".into(),
            "Only superusers can create admin tokens.".into(),
        )]));
    }
    let secret = axiom_crypto::hash::random_hex(32);
    let row = axiom_db::api_tokens::insert(
        &ctx.db.pool,
        user.id,
        &hash_token(&secret),
        name,
        expire_date,
        admin_permissions_enabled,
    )
    .await?;
    crate::audit::record(ctx, crate::audit::Event::ApiTokenCreated, actor, Some(crate::audit::Subject::user(user)), json!({
        "api_token": {"id": row.id, "name": row.name, "expire_date": row.expire_date, "admin_permissions_enabled": row.admin_permissions_enabled}
    }))
    .await;
    let token = format_token(row.id, &secret);
    Ok(CreatedToken { row, token })
}

/// Tokens of a user (secrets are never shown again).
pub async fn list(ctx: &AppContext, owner: &User) -> Result<Vec<serde_json::Value>, ApiError> {
    Ok(axiom_db::api_tokens::list_for_user(&ctx.db.pool, owner.id)
        .await?
        .iter()
        .map(|r| token_json(r, None))
        .collect())
}

pub async fn get(ctx: &AppContext, owner: &User, id: Uuid) -> Result<ApiTokenRow, ApiError> {
    axiom_db::api_tokens::find_by_id(&ctx.db.pool, id)
        .await?
        .filter(|r| r.user_id == owner.id)
        .ok_or_else(ApiError::not_found)
}

/// Revoke a token.
pub async fn delete(
    ctx: &AppContext,
    owner: &User,
    id: Uuid,
    actor: &User,
) -> Result<(), ApiError> {
    let row = get(ctx, owner, id).await?;
    axiom_db::api_tokens::delete(&ctx.db.pool, owner.id, id).await?;
    crate::audit::record(
        ctx,
        crate::audit::Event::ApiTokenRevoked,
        Some(actor),
        Some(crate::audit::Subject::user(owner)),
        json!({"api_token": {"id": row.id, "name": row.name}}),
    )
    .await;
    Ok(())
}

pub fn token_json(row: &ApiTokenRow, plaintext: Option<&str>) -> serde_json::Value {
    let mut v = json!({
        "id": row.id, "created": row.created, "name": row.name, "expire_date": row.expire_date,
        "last_used": row.last_used, "admin_permissions_enabled": row.admin_permissions_enabled,
    });
    if let Some(t) = plaintext {
        v["token"] = json!(t);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_format_roundtrip() {
        let id = Uuid::new_v4();
        let secret = axiom_crypto::hash::random_hex(32);
        let formatted = format_token(id, &secret);
        let (pid, psecret) = parse_token(&formatted).unwrap();
        assert_eq!(pid, id);
        assert_eq!(psecret, secret);
        assert!(parse_token(&formatted.replacen("axiom_", "other_", 1)).is_none());
        assert!(parse_token("Bearer nope").is_none());
        assert!(verify_token(&secret, &hash_token(&secret)));
        assert!(!verify_token("x", &hash_token(&secret)));
    }
}
