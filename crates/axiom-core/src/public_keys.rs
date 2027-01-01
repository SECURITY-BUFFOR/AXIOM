//! OpenPGP public keys of users, used to encrypt the key parts of archived projects.
//!
//! Registration proves that the user holds the private key: the server encrypts a random
//! verification text to the key, and the user sends back the decrypted text. A key that
//! protects archive key parts cannot be deleted.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use axiom_db::public_keys::PublicKeyRow;

use crate::audit::{self, Event, Subject};
use crate::session::PUBLIC_KEY_REGISTER_KEY;
use crate::users::User;
use crate::{ApiError, AppContext, SessionData};

const MAX_KEY_BYTES: usize = 64 * 1024;
const REGISTRATION_MINUTES: i64 = 30;

pub fn key_json(r: &PublicKeyRow) -> Value {
    json!({
        "id": r.id,
        "created": r.created,
        "updated": r.updated,
        "name": r.name,
        "enabled": r.enabled,
        "public_key": r.armored,
        "public_key_info": r.info.0,
    })
}

pub async fn list(ctx: &AppContext, owner: &User) -> Result<Vec<Value>, ApiError> {
    Ok(axiom_db::public_keys::list_for_user(&ctx.db.pool, owner.id)
        .await?
        .iter()
        .map(key_json)
        .collect())
}

pub async fn get(ctx: &AppContext, owner: &User, id: Uuid) -> Result<PublicKeyRow, ApiError> {
    axiom_db::public_keys::get(&ctx.db.pool, owner.id, id)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Registration step 1: check the key and encrypt a verification text to it.
pub fn register_begin(
    session: &mut SessionData,
    name: &str,
    armored: &str,
) -> Result<Value, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 {
        return Err(ApiError::field(
            "name",
            "Enter a name (at most 255 characters).",
        ));
    }
    if armored.len() > MAX_KEY_BYTES {
        return Err(ApiError::field("public_key", "The key is too large."));
    }
    let info = axiom_crypto::openpgp::inspect(armored)
        .map_err(|e| ApiError::field("public_key", e.to_string()))?;
    let verification = axiom_crypto::hash::random_string(40, axiom_crypto::hash::ALPHANUMERIC);
    let encrypted = axiom_crypto::openpgp::encrypt(armored, verification.as_bytes())
        .map_err(|e| ApiError::field("public_key", e.to_string()))?;
    session.set(
        PUBLIC_KEY_REGISTER_KEY,
        json!({
            "name": name,
            "public_key": armored.trim(),
            "public_key_info": info,
            "digest": axiom_crypto::hash::sha3_256_hex(verification.as_bytes()),
            "started": Utc::now().to_rfc3339(),
        }),
    );
    Ok(json!({"status": "verify-key", "verification": encrypted}))
}

/// Registration step 2: the decrypted verification text proves possession of the key.
pub async fn register_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    owner: &User,
    verification: &str,
) -> Result<Value, ApiError> {
    let pending = session.get_object(PUBLIC_KEY_REGISTER_KEY);
    let started = pending
        .get("started")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    if !started.is_some_and(|t| Utc::now() - t <= Duration::minutes(REGISTRATION_MINUTES)) {
        return Err(ApiError::bad_request("Start the key registration first."));
    }
    let digest = axiom_crypto::hash::sha3_256_hex(verification.trim().as_bytes());
    let expected = pending.get("digest").and_then(Value::as_str).unwrap_or("");
    if !axiom_crypto::hash::constant_time_eq(digest.as_bytes(), expected.as_bytes()) {
        return Err(ApiError::field(
            "verification",
            "The verification text does not match. Decrypt the message with the private key of this public key.",
        ));
    }
    let text = |k: &str| {
        pending
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let info = pending.get("public_key_info").cloned().unwrap_or(json!({}));
    let row = axiom_db::public_keys::insert(
        &ctx.db.pool,
        owner.id,
        &text("name"),
        &text("public_key"),
        &info,
    )
    .await?;
    session.remove(PUBLIC_KEY_REGISTER_KEY);
    audit::record(
        ctx,
        Event::PublicKeyAdded,
        Some(owner),
        Some(Subject::user(owner)),
        json!({"public_key": about(&row)}),
    )
    .await;
    Ok(key_json(&row))
}

/// Rename or enable/disable a key.
pub async fn update(
    ctx: &AppContext,
    owner: &User,
    id: Uuid,
    name: Option<&str>,
    enabled: Option<bool>,
) -> Result<Value, ApiError> {
    let row = get(ctx, owner, id).await?;
    let name = match name.map(str::trim) {
        Some("") => return Err(ApiError::field("name", "This field may not be blank.")),
        Some(n) => n.to_string(),
        None => row.name.clone(),
    };
    let before = json!({"name": row.name, "enabled": row.enabled});
    let row = axiom_db::public_keys::update(
        &ctx.db.pool,
        owner.id,
        id,
        &name,
        enabled.unwrap_or(row.enabled),
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    let after = json!({"name": row.name, "enabled": row.enabled});
    if let Some(mut details) = audit::changes(&before, &after, &["name", "enabled"]) {
        details["public_key"] = about(&row);
        audit::record(
            ctx,
            Event::PublicKeyUpdated,
            Some(owner),
            Some(Subject::user(owner)),
            details,
        )
        .await;
    }
    Ok(key_json(&row))
}

/// What the audit log says about a key.
fn about(row: &PublicKeyRow) -> Value {
    json!({"id": row.id, "name": row.name, "fingerprint": row.info.0["fingerprint"]})
}

pub async fn delete(ctx: &AppContext, owner: &User, id: Uuid) -> Result<(), ApiError> {
    let row = get(ctx, owner, id).await?;
    if axiom_db::public_keys::protects_archives(&ctx.db.pool, id).await? {
        return Err(ApiError::bad_request(
            "This key protects archived projects and cannot be deleted. Disable it instead.",
        ));
    }
    match axiom_db::public_keys::delete(&ctx.db.pool, owner.id, id).await {
        Ok(_) => {}
        Err(e) if e.is_foreign_key_violation() => {
            return Err(ApiError::bad_request(
                "This key protects archived projects and cannot be deleted.",
            ));
        }
        Err(e) => return Err(e.into()),
    }
    audit::record(
        ctx,
        Event::PublicKeyRemoved,
        Some(owner),
        Some(Subject::user(owner)),
        json!({"public_key": about(&row)}),
    )
    .await;
    Ok(())
}
