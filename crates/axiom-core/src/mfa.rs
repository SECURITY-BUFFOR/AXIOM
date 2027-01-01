//! Second factors: TOTP apps (RFC 6238), one-time backup codes and FIDO2 security keys.
//!
//! Secrets are sealed in `mfa_methods.secrets`:
//! * `totp`: `{"secret": <base32>, "last_step": <time step of the last accepted code>}`.
//!   Codes are accepted one step before and after the current one, and a step is never
//!   accepted twice for signing in.
//! * `backup`: `{"digests": [<sha3 of each unused code>]}`; a code is removed when used.
//! * `fido2`: `{"key": <webauthn-rs security key credential>}`.
//!
//! Registration is two steps (begin → complete) with the pending secret or challenge kept in
//! the session under [`MFA_REGISTER_KEY`].

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use totp_rs::{Algorithm, Secret, TOTP};
use uuid::Uuid;
use webauthn_rs::prelude::{
    PublicKeyCredential, RegisterPublicKeyCredential, SecurityKey, SecurityKeyAuthentication,
    SecurityKeyRegistration, Url,
};
use webauthn_rs::{Webauthn, WebauthnBuilder};

use axiom_db::mfa::MfaRow;

use crate::audit::{self, Event, Subject};
use crate::session::MFA_REGISTER_KEY;
use crate::users::User;
use crate::{ApiError, AppContext, SessionData};

pub const TOTP: &str = "totp";
pub const BACKUP: &str = "backup";
pub const FIDO2: &str = "fido2";

const STEP_SECS: u64 = 30;
const DIGITS: usize = 6;
const BACKUP_CODES: usize = 10;
const BACKUP_ALPHABET: &str = "abcdefghjkmnpqrstuvwxyz23456789";
/// Time allowed between registration begin and complete.
const REGISTRATION_MINUTES: i64 = 10;

/// API representation of a method.
pub fn method_json(row: &MfaRow) -> Value {
    json!({
        "id": row.id,
        "created": row.created,
        "updated": row.updated,
        "method_type": row.kind,
        "is_primary": row.is_primary,
        "name": row.name,
    })
}

/// Methods of a user (primary first).
pub async fn methods_json(ctx: &AppContext, user_id: Uuid) -> Result<Vec<Value>, ApiError> {
    Ok(axiom_db::mfa::list_for_user(&ctx.db.pool, user_id)
        .await?
        .iter()
        .map(method_json)
        .collect())
}

fn default_name(kind: &str) -> &'static str {
    match kind {
        TOTP => "Authenticator app",
        BACKUP => "Backup codes",
        _ => "Security key",
    }
}

fn totp_for(secret_b32: &str, issuer: &str, account: &str) -> Result<TOTP, ApiError> {
    let bytes = Secret::Encoded(secret_b32.to_string())
        .to_bytes()
        .map_err(|_| ApiError::internal("stored TOTP secret is not valid base32"))?;
    Ok(TOTP::new_unchecked(
        Algorithm::SHA1,
        DIGITS,
        1,
        STEP_SECS,
        bytes,
        Some(issuer.replace(':', " ")),
        account.replace(':', " "),
    ))
}

/// The time step of `code` within one step of now, if it matches.
fn totp_step(totp: &TOTP, code: &str) -> Option<u64> {
    let code = code.trim().replace(' ', "");
    if code.len() != DIGITS || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let now = Utc::now().timestamp().max(0) as u64 / STEP_SECS;
    (now.saturating_sub(1)..=now + 1).find(|step| {
        let expected = totp.generate(step * STEP_SECS);
        axiom_crypto::hash::constant_time_eq(expected.as_bytes(), code.as_bytes())
    })
}

fn normalize_backup_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn backup_digest(code: &str) -> String {
    axiom_crypto::hash::sha3_256_hex(normalize_backup_code(code).as_bytes())
}

fn new_backup_code() -> String {
    let raw = axiom_crypto::hash::random_string(12, BACKUP_ALPHABET);
    format!("{}-{}-{}", &raw[0..4], &raw[4..8], &raw[8..12])
}

// ---- FIDO2 ----

fn webauthn(ctx: &AppContext) -> Result<Webauthn, ApiError> {
    let rp_id = ctx.settings.mfa_fido2_rp_id.as_deref().ok_or_else(|| {
        ApiError::bad_request(
            "Security keys are not available: set ALLOWED_HOSTS (or MFA_FIDO2_RP_ID) to the host name of this instance.",
        )
    })?;
    let https = Url::parse(&format!("https://{rp_id}")).map_err(ApiError::internal)?;
    let mut builder = WebauthnBuilder::new(rp_id, &https)
        .map_err(|e| ApiError::internal(format!("FIDO2 configuration: {e}")))?
        .rp_name(&ctx.settings.mfa_server_name)
        .allow_any_port(true);
    if !ctx.settings.secure_cookies
        && let Ok(http) = Url::parse(&format!("http://{rp_id}"))
    {
        builder = builder.append_allowed_origin(&http);
    }
    builder
        .build()
        .map_err(|e| ApiError::internal(format!("FIDO2 configuration: {e}")))
}

fn security_key(row: &MfaRow, ctx: &AppContext) -> Result<SecurityKey, ApiError> {
    let secrets: Value = ctx.cipher.dec_json(&row.secrets)?;
    serde_json::from_value(secrets["key"].clone()).map_err(ApiError::internal)
}

/// Challenge for signing in with one of the user's security keys: `(browser options, state)`.
pub async fn fido2_challenge(ctx: &AppContext, user_id: Uuid) -> Result<(Value, Value), ApiError> {
    let keys: Vec<SecurityKey> = axiom_db::mfa::list_for_user(&ctx.db.pool, user_id)
        .await?
        .iter()
        .filter(|r| r.kind == FIDO2)
        .map(|r| security_key(r, ctx))
        .collect::<Result<_, _>>()?;
    if keys.is_empty() {
        return Err(ApiError::bad_request("This account has no security key."));
    }
    let (options, state) = webauthn(ctx)?
        .start_securitykey_authentication(&keys)
        .map_err(|e| ApiError::bad_request(format!("Security key sign-in failed: {e}")))?;
    Ok((serde_json::to_value(options)?, serde_json::to_value(state)?))
}

/// Check a signed challenge. `Ok(false)` when the signature does not verify.
pub async fn fido2_verify(
    ctx: &AppContext,
    user_id: Uuid,
    state: Value,
    credential: Value,
) -> Result<bool, ApiError> {
    let state: SecurityKeyAuthentication = serde_json::from_value(state)
        .map_err(|_| ApiError::bad_request("Start the security key sign-in again."))?;
    let credential: PublicKeyCredential = serde_json::from_value(credential)
        .map_err(|e| ApiError::bad_request(format!("Invalid security key response: {e}")))?;
    let result = match webauthn(ctx)?.finish_securitykey_authentication(&credential, &state) {
        Ok(r) => r,
        Err(e) => {
            tracing::info!("security key sign-in rejected: {e}");
            return Ok(false);
        }
    };
    // Store the new signature counter of the key that was used.
    for row in axiom_db::mfa::list_for_user(&ctx.db.pool, user_id).await? {
        if row.kind != FIDO2 {
            continue;
        }
        let mut key = security_key(&row, ctx)?;
        if key.cred_id() == result.cred_id() {
            if key.update_credential(&result) == Some(true) {
                let sealed = ctx.cipher.enc_json(&json!({"key": key}))?;
                axiom_db::mfa::update_secrets(&ctx.db.pool, row.id, &sealed).await?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

/// Check a TOTP or backup code for sign-in (consumes backup codes and TOTP steps).
///
/// A code is used up by replacing the secrets it was checked against. When a parallel request
/// replaced them first, the code is checked again against the new ones, so it works only once.
pub async fn verify_code(
    ctx: &AppContext,
    user_id: Uuid,
    method_id: Uuid,
    code: &str,
) -> Result<bool, ApiError> {
    loop {
        let Some(row) = axiom_db::mfa::get(&ctx.db.pool, user_id, method_id).await? else {
            return Ok(false);
        };
        let Some(remaining) = use_code(ctx, &row, code)? else {
            return Ok(false);
        };
        let sealed = ctx.cipher.enc_json(&remaining)?;
        if axiom_db::mfa::replace_secrets(&ctx.db.pool, row.id, &row.secrets, &sealed).await? {
            return Ok(true);
        }
    }
}

/// The method's secrets after using `code`, or `None` when the code is not valid.
fn use_code(ctx: &AppContext, row: &MfaRow, code: &str) -> Result<Option<Value>, ApiError> {
    let mut secrets: Value = ctx.cipher.dec_json(&row.secrets)?;
    match row.kind.as_str() {
        TOTP => {
            let secret = secrets["secret"].as_str().unwrap_or_default().to_string();
            let totp = totp_for(&secret, &ctx.settings.mfa_server_name, "")?;
            let Some(step) = totp_step(&totp, code) else {
                return Ok(None);
            };
            let last = secrets["last_step"].as_u64().unwrap_or(0);
            if step <= last {
                return Ok(None);
            }
            secrets["last_step"] = json!(step);
            Ok(Some(secrets))
        }
        BACKUP => {
            let digest = backup_digest(code);
            let mut digests: Vec<String> =
                serde_json::from_value(secrets["digests"].clone()).unwrap_or_default();
            let Some(pos) = digests.iter().position(|d| {
                axiom_crypto::hash::constant_time_eq(d.as_bytes(), digest.as_bytes())
            }) else {
                return Ok(None);
            };
            digests.remove(pos);
            Ok(Some(json!({"digests": digests})))
        }
        _ => Ok(None),
    }
}

// ---- registration ----

fn pending_registration(session: &SessionData, kind: &str) -> Result<Value, ApiError> {
    let reg = session.get_object(MFA_REGISTER_KEY);
    let started = reg
        .get("started")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    match (reg.get("kind").and_then(Value::as_str), started) {
        (Some(k), Some(t))
            if k == kind
                && Utc::now() - t.with_timezone(&Utc)
                    <= Duration::minutes(REGISTRATION_MINUTES) =>
        {
            Ok(Value::Object(reg))
        }
        _ => Err(ApiError::bad_request(
            "Start the registration first (it is valid for 10 minutes).",
        )),
    }
}

fn start_registration(session: &mut SessionData, kind: &str, data: Value) {
    let mut v = json!({"kind": kind, "started": Utc::now().to_rfc3339()});
    if let (Value::Object(m), Value::Object(d)) = (&mut v, data) {
        m.extend(d);
    }
    session.set(MFA_REGISTER_KEY, v);
}

/// TOTP registration, step 1: a new secret and its QR code.
pub fn totp_begin(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
) -> Result<Value, ApiError> {
    let secret = Secret::Raw(axiom_crypto::hash::random_bytes(20))
        .to_encoded()
        .to_string();
    let totp = totp_for(&secret, &ctx.settings.mfa_server_name, &user.username)?;
    let qr = totp
        .get_qr_base64()
        .map_err(|e| ApiError::internal(format!("QR code: {e}")))?;
    start_registration(session, TOTP, json!({"secret": secret}));
    Ok(json!({
        "s": secret,
        "qrcode": format!("data:image/png;base64,{qr}"),
        "otpauth_url": totp.get_url(),
    }))
}

/// TOTP registration, step 2: a current code proves the app has the secret.
pub async fn totp_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
    code: &str,
    name: Option<&str>,
) -> Result<Value, ApiError> {
    let reg = pending_registration(session, TOTP)?;
    let secret = reg["secret"].as_str().unwrap_or_default().to_string();
    let totp = totp_for(&secret, &ctx.settings.mfa_server_name, &user.username)?;
    let Some(step) = totp_step(&totp, code) else {
        return Err(ApiError::field("code", "The code is not valid."));
    };
    let row = add_method(
        ctx,
        user,
        TOTP,
        name,
        // This code has been used.
        json!({"secret": secret, "last_step": step}),
    )
    .await?;
    session.remove(MFA_REGISTER_KEY);
    Ok(method_json(&row))
}

/// Backup codes replace a phone or a key that somebody does not have with them. Alone they would be
/// a second password.
async fn has_other_method(ctx: &AppContext, user: &User) -> Result<(), ApiError> {
    let methods = axiom_db::mfa::list_for_user(&ctx.db.pool, user.id).await?;
    if methods.iter().any(|m| m.kind != BACKUP) {
        return Ok(());
    }
    Err(ApiError::bad_request(
        "Add an authenticator app or a security key first. Backup codes are for the day when you \
         do not have it with you.",
    ))
}

/// Backup codes, step 1: new codes (shown once).
pub async fn backup_begin(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
) -> Result<Value, ApiError> {
    has_other_method(ctx, user).await?;
    let codes: Vec<String> = (0..BACKUP_CODES).map(|_| new_backup_code()).collect();
    let digests: Vec<String> = codes.iter().map(|c| backup_digest(c)).collect();
    start_registration(session, BACKUP, json!({"digests": digests}));
    Ok(json!({"backup_codes": codes}))
}

/// Backup codes, step 2: store them (replacing earlier backup codes).
pub async fn backup_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
    name: Option<&str>,
) -> Result<Value, ApiError> {
    let reg = pending_registration(session, BACKUP)?;
    has_other_method(ctx, user).await?;
    let row = add_method(ctx, user, BACKUP, name, json!({"digests": reg["digests"]})).await?;
    session.remove(MFA_REGISTER_KEY);
    Ok(method_json(&row))
}

/// Security key registration, step 1: the browser options.
pub async fn fido2_begin(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
) -> Result<Value, ApiError> {
    let existing: Vec<_> = axiom_db::mfa::list_for_user(&ctx.db.pool, user.id)
        .await?
        .iter()
        .filter(|r| r.kind == FIDO2)
        .map(|r| security_key(r, ctx).map(|k| k.cred_id().clone()))
        .collect::<Result<_, _>>()?;
    let (options, state) = webauthn(ctx)?
        .start_securitykey_registration(
            user.id,
            &user.username,
            &user.name(),
            (!existing.is_empty()).then_some(existing),
            None,
            None,
        )
        .map_err(|e| ApiError::bad_request(format!("Security key registration failed: {e}")))?;
    start_registration(session, FIDO2, json!({"state": state}));
    Ok(serde_json::to_value(options)?)
}

/// Security key registration, step 2: the attestation from the browser (`name` may be
/// included in the same object).
pub async fn fido2_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
    body: Value,
) -> Result<Value, ApiError> {
    let reg = pending_registration(session, FIDO2)?;
    let name = body.get("name").and_then(Value::as_str).map(str::to_string);
    let credential: RegisterPublicKeyCredential = serde_json::from_value(body)
        .map_err(|e| ApiError::bad_request(format!("Invalid security key response: {e}")))?;
    let state: SecurityKeyRegistration = serde_json::from_value(reg["state"].clone())
        .map_err(|_| ApiError::bad_request("Start the registration again."))?;
    let key = webauthn(ctx)?
        .finish_securitykey_registration(&credential, &state)
        .map_err(|e| ApiError::bad_request(format!("The security key was not accepted: {e}")))?;
    let row = add_method(ctx, user, FIDO2, name.as_deref(), json!({"key": key})).await?;
    session.remove(MFA_REGISTER_KEY);
    Ok(method_json(&row))
}

/// New backup codes take the place of earlier ones.
async fn add_method(
    ctx: &AppContext,
    user: &User,
    kind: &str,
    name: Option<&str>,
    secrets: Value,
) -> Result<MfaRow, ApiError> {
    let pool = &ctx.db.pool;
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(default_name(kind));
    let sealed = ctx.cipher.enc_json(&secrets)?;
    let row = if kind == BACKUP {
        axiom_db::mfa::replace(pool, user.id, kind, name, &sealed).await?
    } else {
        let existing = axiom_db::mfa::list_for_user(pool, user.id).await?;
        let primary = !existing.iter().any(|m| m.is_primary && m.kind != BACKUP);
        axiom_db::mfa::insert(pool, user.id, kind, name, primary, &sealed).await?
    };
    audit::record(
        ctx,
        Event::MfaMethodAdded,
        Some(user),
        Some(Subject::user(user)),
        json!({"mfa_method": about(&row)}),
    )
    .await;
    Ok(row)
}

/// What the audit log says about a method.
fn about(row: &MfaRow) -> Value {
    json!({"id": row.id, "method_type": row.kind, "name": row.name})
}

// ---- management ----

pub async fn get(ctx: &AppContext, user_id: Uuid, id: Uuid) -> Result<MfaRow, ApiError> {
    axiom_db::mfa::get(&ctx.db.pool, user_id, id)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Rename a method or make it the primary one.
pub async fn update(
    ctx: &AppContext,
    target: &User,
    id: Uuid,
    name: Option<&str>,
    is_primary: Option<bool>,
    actor: &User,
) -> Result<Value, ApiError> {
    let row = get(ctx, target.id, id).await?;
    if let Some(n) = name.map(str::trim) {
        if n.is_empty() {
            return Err(ApiError::field("name", "This field may not be blank."));
        }
        axiom_db::mfa::rename(&ctx.db.pool, id, n).await?;
    }
    if is_primary == Some(true) && !row.is_primary {
        axiom_db::mfa::make_primary(&ctx.db.pool, target.id, id).await?;
    }
    let (before, now) = (
        method_json(&row),
        method_json(&get(ctx, target.id, id).await?),
    );
    if let Some(mut details) = audit::changes(&before, &now, &["name", "is_primary"]) {
        details["mfa_method"] = about(&row);
        let about = Some(Subject::user(target));
        audit::record(ctx, Event::MfaMethodUpdated, Some(actor), about, details).await;
    }
    Ok(now)
}

/// Remove a method. Backup codes go too when no other factor is left; a new primary method
/// is chosen when the primary one is removed.
pub async fn delete(
    ctx: &AppContext,
    target: &User,
    id: Uuid,
    actor: &User,
) -> Result<(), ApiError> {
    let row = get(ctx, target.id, id).await?;
    axiom_db::mfa::delete(&ctx.db.pool, target.id, id).await?;
    let rest = axiom_db::mfa::list_for_user(&ctx.db.pool, target.id).await?;
    if rest.iter().all(|m| m.kind == BACKUP) {
        for m in &rest {
            axiom_db::mfa::delete(&ctx.db.pool, target.id, m.id).await?;
        }
    } else if row.is_primary
        && let Some(next) = rest
            .iter()
            .find(|m| m.kind != BACKUP)
            .or_else(|| rest.first())
    {
        axiom_db::mfa::make_primary(&ctx.db.pool, target.id, next.id).await?;
    }
    record_removal(ctx, target, &row, actor).await;
    Ok(())
}

/// Remove all methods of an account, for somebody who lost them.
pub async fn delete_all(ctx: &AppContext, target: &User, actor: &User) -> Result<(), ApiError> {
    for row in axiom_db::mfa::delete_all(&ctx.db.pool, target.id).await? {
        record_removal(ctx, target, &row, actor).await;
    }
    Ok(())
}

async fn record_removal(ctx: &AppContext, target: &User, row: &MfaRow, actor: &User) {
    audit::record(
        ctx,
        Event::MfaMethodRemoved,
        Some(actor),
        Some(Subject::user(target)),
        json!({"mfa_method": about(row)}),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_accepts_neighbouring_steps_only() {
        let secret = Secret::Raw(axiom_crypto::hash::random_bytes(20))
            .to_encoded()
            .to_string();
        let t = totp_for(&secret, "AXIOM", "alice").unwrap();
        let now = Utc::now().timestamp() as u64;
        assert!(totp_step(&t, &t.generate(now)).is_some());
        assert!(totp_step(&t, &t.generate(now - STEP_SECS)).is_some());
        assert!(totp_step(&t, &t.generate(now - 5 * STEP_SECS)).is_none());
        assert!(totp_step(&t, "12345").is_none());
        assert!(totp_step(&t, "abcdef").is_none());
    }

    #[test]
    fn backup_codes_normalise() {
        let c = new_backup_code();
        assert_eq!(c.len(), 14);
        assert_eq!(
            backup_digest(&c),
            backup_digest(&c.to_uppercase().replace('-', " "))
        );
    }
}
