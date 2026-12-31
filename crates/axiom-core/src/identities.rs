//! Links between accounts and external sign-in identities (an OIDC provider id or
//! `remoteuser`, and the identifier the provider reports). Only user managers and superusers
//! create or remove them; users can see their own.

use serde_json::{Value, json};
use uuid::Uuid;

use axiom_db::identities::IdentityRow;

use crate::audit::{self, Event, Subject};
use crate::users::User;
use crate::{ApiError, AppContext};

pub fn identity_json(r: &IdentityRow) -> Value {
    json!({
        "id": r.id,
        "created": r.created,
        "updated": r.updated,
        "provider": r.provider,
        "identifier": r.identifier,
    })
}

pub async fn list(ctx: &AppContext, owner: &User) -> Result<Vec<Value>, ApiError> {
    Ok(axiom_db::identities::list_for_user(&ctx.db.pool, owner.id)
        .await?
        .iter()
        .map(identity_json)
        .collect())
}

pub async fn get(ctx: &AppContext, owner: &User, id: Uuid) -> Result<Value, ApiError> {
    axiom_db::identities::get(&ctx.db.pool, owner.id, id)
        .await?
        .map(|r| identity_json(&r))
        .ok_or_else(ApiError::not_found)
}

fn valid_provider(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 100
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub async fn create(
    ctx: &AppContext,
    owner: &User,
    provider: &str,
    identifier: &str,
    actor: &User,
) -> Result<Value, ApiError> {
    let provider = provider.trim();
    let identifier = identifier.trim();
    let mut errors = Vec::new();
    if !valid_provider(provider) {
        errors.push((
            "provider".to_string(),
            "Enter the id of a sign-in provider (letters, digits, - _ .).".to_string(),
        ));
    }
    if identifier.is_empty() || identifier.len() > 255 {
        errors.push((
            "identifier".to_string(),
            "Enter the identifier the provider reports (1 to 255 characters).".to_string(),
        ));
    }
    if !errors.is_empty() {
        return Err(ApiError::field_errors(errors));
    }
    let row = axiom_db::identities::insert(&ctx.db.pool, owner.id, provider, identifier)
        .await
        .map_err(|e| {
            if e.is_unique_violation() {
                ApiError::validation("This identity is already linked to an account.")
            } else {
                e.into()
            }
        })?;
    audit::record(
        ctx,
        Event::IdentityLinked,
        Some(actor),
        Some(Subject::user(owner)),
        json!({"identity": {"provider": provider, "identifier": identifier}}),
    )
    .await;
    Ok(identity_json(&row))
}

pub async fn delete(
    ctx: &AppContext,
    owner: &User,
    id: Uuid,
    actor: &User,
) -> Result<(), ApiError> {
    let row = axiom_db::identities::get(&ctx.db.pool, owner.id, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    axiom_db::identities::delete(&ctx.db.pool, owner.id, id, &crate::sso::ways(ctx)).await?;
    audit::record(
        ctx,
        Event::IdentityUnlinked,
        Some(actor),
        Some(Subject::user(owner)),
        json!({"identity": {"provider": row.provider, "identifier": row.identifier}}),
    )
    .await;
    Ok(())
}

/// The active account linked to `(provider, identifier)`.
pub async fn find_user(
    ctx: &AppContext,
    provider: &str,
    identifier: &str,
) -> Result<Option<User>, ApiError> {
    let Some(row) = axiom_db::identities::find(&ctx.db.pool, provider, identifier.trim()).await?
    else {
        return Ok(None);
    };
    Ok(crate::users::UserService::get(ctx, row.user_id)
        .await?
        .filter(|u| u.is_active))
}
