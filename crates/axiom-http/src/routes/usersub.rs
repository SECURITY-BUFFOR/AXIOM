//! Credentials and personal resources of an account (`/pentestusers/{uid}/…`, where `uid` is
//! `self` or an id): second factors, API tokens, sign-in identities, OpenPGP keys and
//! notifications.
//!
//! Who may do what:
//! * second factors and API tokens: the owner (browser session only; changes need a recent
//!   re-authentication); user managers and superusers in admin mode may list and remove them
//!   (not create them);
//! * identities: listed by the owner and administrators, linked and unlinked by user
//!   managers and superusers in admin mode only (linking one to their own account needs a
//!   recent re-authentication);
//! * OpenPGP keys: the owner; superusers in admin mode may list them;
//! * notifications: the owner only.

use axiom_core::users::User;
use axiom_core::{
    ApiError, AppContext, apitoken, identities, login, mfa, notifications, public_keys,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDate;
use serde_json::{Value, json};

use super::support::{
    created, no_content, optional_bool, optional_str, parse_id, path_user,
    require_confirmed_identity, required_str,
};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;
use crate::session::Session;

fn is_self(auth: &AuthUser, target: &User) -> bool {
    auth.user.id == target.id
}

/// Owner, or an administrator of the target account.
fn require_owner_or_manager(auth: &AuthUser, target: &User) -> Result<(), ApiError> {
    if is_self(auth, target) || auth.user.can_manage(target, auth.admin_enabled) {
        Ok(())
    } else {
        Err(ApiError::denied())
    }
}

fn require_owner(auth: &AuthUser, target: &User) -> Result<(), ApiError> {
    if is_self(auth, target) {
        Ok(())
    } else {
        Err(ApiError::denied())
    }
}

/// Changes to one's own credentials need a recent re-authentication.
async fn require_reauth_if_self(
    ctx: &AppContext,
    auth: &AuthUser,
    target: &User,
    session: &Session,
) -> Result<(), ApiError> {
    if is_self(auth, target) {
        let s = session.0.lock().await;
        login::require_recent_auth(ctx, &s)?;
    }
    Ok(())
}

// ---- second factors ----

pub async fn mfa_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    Ok(Json(json!(mfa::methods_json(&ctx, target.id).await?)))
}

pub async fn mfa_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    let row = mfa::get(&ctx, target.id, parse_id(&id)?).await?;
    Ok(Json(mfa::method_json(&row)))
}

pub async fn mfa_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    require_reauth_if_self(&ctx, &auth, &target, &session).await?;
    let name = optional_str(&body, "name")?;
    let primary = optional_bool(&body, "is_primary")?;
    Ok(Json(
        mfa::update(
            &ctx,
            &target,
            parse_id(&id)?,
            name.as_deref(),
            primary,
            &auth.user,
        )
        .await?,
    ))
}

pub async fn mfa_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    require_reauth_if_self(&ctx, &auth, &target, &session).await?;
    mfa::delete(&ctx, &target, parse_id(&id)?, &auth.user).await?;
    Ok(no_content())
}

pub async fn mfa_delete_all(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
) -> ApiResult<Response> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    require_reauth_if_self(&ctx, &auth, &target, &session).await?;
    mfa::delete_all(&ctx, &target, &auth.user).await?;
    Ok(no_content())
}

/// Registration is only for oneself, from a browser session, shortly after signing in.
async fn registering(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    session: &Session,
) -> Result<User, ApiError> {
    auth.forbid_token()?;
    let target = path_user(ctx, auth, uid).await?;
    require_owner(auth, &target)?;
    require_reauth_if_self(ctx, auth, &target, session).await?;
    Ok(target)
}

pub async fn mfa_totp_begin(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let mut s = session.0.lock().await;
    Ok(Json(mfa::totp_begin(&ctx, &mut s, &user)?))
}

pub async fn mfa_totp_complete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let code = required_str(&body, "code")?;
    let name = optional_str(&body, "name")?;
    let mut s = session.0.lock().await;
    let method = mfa::totp_complete(&ctx, &mut s, &user, &code, name.as_deref()).await?;
    Ok(created(method))
}

pub async fn mfa_backup_begin(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let mut s = session.0.lock().await;
    Ok(Json(mfa::backup_begin(&ctx, &mut s, &user).await?))
}

pub async fn mfa_backup_complete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let name = optional_str(&body, "name")?;
    let mut s = session.0.lock().await;
    let method = mfa::backup_complete(&ctx, &mut s, &user, name.as_deref()).await?;
    Ok(created(method))
}

pub async fn mfa_fido2_begin(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let mut s = session.0.lock().await;
    Ok(Json(mfa::fido2_begin(&ctx, &mut s, &user).await?))
}

pub async fn mfa_fido2_complete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let mut s = session.0.lock().await;
    let method = mfa::fido2_complete(&ctx, &mut s, &user, body).await?;
    Ok(created(method))
}

// ---- API tokens ----

pub async fn apitoken_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    Ok(Json(json!(apitoken::list(&ctx, &target).await?)))
}

pub async fn apitoken_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    let row = apitoken::get(&ctx, &target, parse_id(&id)?).await?;
    Ok(Json(apitoken::token_json(&row, None)))
}

pub async fn apitoken_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let user = registering(&ctx, &auth, &uid, &session).await?;
    let name = optional_str(&body, "name")?.unwrap_or_default();
    let expire_date = match optional_str(&body, "expire_date")?.filter(|s| !s.is_empty()) {
        Some(d) => Some(
            NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                .map_err(|_| ApiError::field("expire_date", "Use the date format YYYY-MM-DD."))?,
        ),
        None => None,
    };
    let admin = optional_bool(&body, "admin_permissions_enabled")?.unwrap_or(false);
    let made = apitoken::create(
        &ctx,
        &user,
        name.trim(),
        expire_date,
        admin,
        Some(&auth.user),
    )
    .await?;
    Ok(created(apitoken::token_json(&made.row, Some(&made.token))))
}

pub async fn apitoken_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    auth.forbid_token()?;
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    require_reauth_if_self(&ctx, &auth, &target, &session).await?;
    apitoken::delete(&ctx, &target, parse_id(&id)?, &auth.user).await?;
    Ok(no_content())
}

// ---- sign-in identities ----

pub async fn identity_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    Ok(Json(json!(identities::list(&ctx, &target).await?)))
}

pub async fn identity_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner_or_manager(&auth, &target)?;
    Ok(Json(identities::get(&ctx, &target, parse_id(&id)?).await?))
}

fn require_identity_admin(auth: &AuthUser, target: &User) -> Result<(), ApiError> {
    if auth.user.can_manage(target, auth.admin_enabled) {
        Ok(())
    } else {
        Err(ApiError::permission_denied(
            "Only user managers and superusers can link or unlink sign-in identities.",
        ))
    }
}

pub async fn identity_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_identity_admin(&auth, &target)?;
    if is_self(&auth, &target) {
        require_confirmed_identity(&ctx, &auth, &session).await?;
    }
    let provider = required_str(&body, "provider")?;
    let identifier = required_str(&body, "identifier")?;
    let v = identities::create(&ctx, &target, &provider, &identifier, &auth.user).await?;
    Ok(created(v))
}

pub async fn identity_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_identity_admin(&auth, &target)?;
    if is_self(&auth, &target) {
        require_confirmed_identity(&ctx, &auth, &session).await?;
    }
    identities::delete(&ctx, &target, parse_id(&id)?, &auth.user).await?;
    Ok(no_content())
}

// ---- OpenPGP public keys ----

fn require_key_reader(auth: &AuthUser, target: &User) -> Result<(), ApiError> {
    if is_self(auth, target) || auth.is_admin() {
        Ok(())
    } else {
        Err(ApiError::denied())
    }
}

/// Whoever holds such a key can open archives, so changes need a confirmed identity.
async fn key_owner(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    session: &Session,
) -> Result<User, ApiError> {
    let target = path_user(ctx, auth, uid).await?;
    require_owner(auth, &target)?;
    require_confirmed_identity(ctx, auth, session).await?;
    Ok(target)
}

pub async fn publickey_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_key_reader(&auth, &target)?;
    Ok(Json(json!(public_keys::list(&ctx, &target).await?)))
}

pub async fn publickey_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_key_reader(&auth, &target)?;
    let row = public_keys::get(&ctx, &target, parse_id(&id)?).await?;
    Ok(Json(public_keys::key_json(&row)))
}

pub async fn publickey_register_begin(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    key_owner(&ctx, &auth, &uid, &session).await?;
    let name = optional_str(&body, "name")?.unwrap_or_default();
    let key = required_str(&body, "public_key")?;
    let mut s = session.0.lock().await;
    Ok(Json(public_keys::register_begin(&mut s, &name, &key)?))
}

pub async fn publickey_register_complete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let target = key_owner(&ctx, &auth, &uid, &session).await?;
    let verification = required_str(&body, "verification")?;
    let mut s = session.0.lock().await;
    let key = public_keys::register_complete(&ctx, &mut s, &target, &verification).await?;
    Ok(created(key))
}

pub async fn publickey_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let target = key_owner(&ctx, &auth, &uid, &session).await?;
    let name = optional_str(&body, "name")?;
    let enabled = optional_bool(&body, "enabled")?;
    Ok(Json(
        public_keys::update(&ctx, &target, parse_id(&id)?, name.as_deref(), enabled).await?,
    ))
}

pub async fn publickey_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    session: Session,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let target = key_owner(&ctx, &auth, &uid, &session).await?;
    public_keys::delete(&ctx, &target, parse_id(&id)?).await?;
    Ok(no_content())
}

// ---- notifications ----

pub async fn notification_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    q: QueryParams,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner(&auth, &target)?;
    Ok(Json(json!(
        notifications::list(&ctx, target.id, q.get_bool("read")).await?
    )))
}

pub async fn notification_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner(&auth, &target)?;
    Ok(Json(
        notifications::get(&ctx, target.id, parse_id(&id)?).await?,
    ))
}

pub async fn notification_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner(&auth, &target)?;
    let id = parse_id(&id)?;
    match optional_bool(&body, "read")? {
        Some(read) => Ok(Json(
            notifications::set_read(&ctx, target.id, id, read).await?,
        )),
        None => Ok(Json(notifications::get(&ctx, target.id, id).await?)),
    }
}

pub async fn notification_readall(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    let target = path_user(&ctx, &auth, &uid).await?;
    require_owner(&auth, &target)?;
    notifications::read_all(&ctx, target.id).await?;
    Ok(Json(json!(
        notifications::list(&ctx, target.id, None).await?
    )))
}
