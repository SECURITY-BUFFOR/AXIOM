//! Exclusive edit locks on designs and templates. A lock expires when its holder has not
//! renewed it for [`LOCK_EXPIRY_SECS`] (the editors renew every 30 seconds).

use chrono::Duration;
use serde_json::{Value, json};
use uuid::Uuid;

use axiom_db::locks::{Acquired, LockRow};

use crate::users::UserService;
use crate::{ApiError, AppContext};

pub const LOCK_EXPIRY_SECS: i64 = 90;

/// Objects that can be locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockTarget {
    Design,
    Template,
}

impl LockTarget {
    fn as_str(self) -> &'static str {
        match self {
            LockTarget::Design => "design",
            LockTarget::Template => "template",
        }
    }
}

/// Result of taking a lock.
pub enum LockOutcome {
    Created,
    Refreshed,
}

async fn info_json(ctx: &AppContext, row: &LockRow) -> Result<Value, ApiError> {
    let user = UserService::get(ctx, row.user_id).await?;
    Ok(json!({
        "created": row.created,
        "updated": row.last_ping,
        "last_ping": row.last_ping,
        "expires": row.last_ping + Duration::seconds(LOCK_EXPIRY_SECS),
        "user": user.map(|u| u.short_json()),
    }))
}

/// The active lock as `lock_info` (`null` when unlocked).
pub async fn lock_info(ctx: &AppContext, target: LockTarget, id: Uuid) -> Result<Value, ApiError> {
    match axiom_db::locks::get(
        &ctx.db.pool,
        target.as_str(),
        &id.to_string(),
        LOCK_EXPIRY_SECS,
    )
    .await?
    {
        Some(row) => info_json(ctx, &row).await,
        None => Ok(Value::Null),
    }
}

/// Takes or renews the lock; refused while someone else holds it.
pub async fn lock(
    ctx: &AppContext,
    target: LockTarget,
    id: Uuid,
    user_id: Uuid,
) -> Result<LockOutcome, ApiError> {
    match axiom_db::locks::acquire(
        &ctx.db.pool,
        target.as_str(),
        &id.to_string(),
        user_id,
        LOCK_EXPIRY_SECS,
    )
    .await?
    {
        Acquired::Created(_) => Ok(LockOutcome::Created),
        Acquired::Refreshed(_) => Ok(LockOutcome::Refreshed),
        Acquired::HeldBy(row) => Err(locked_error(ctx, &row).await),
    }
}

/// Releases the caller's lock (no error when there was none).
pub async fn unlock(
    ctx: &AppContext,
    target: LockTarget,
    id: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    axiom_db::locks::release(&ctx.db.pool, target.as_str(), &id.to_string(), user_id).await?;
    Ok(())
}

/// Refuses a change while another user holds the lock.
pub async fn ensure_not_locked_by_other(
    ctx: &AppContext,
    target: LockTarget,
    id: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    if let Some(row) = axiom_db::locks::get(
        &ctx.db.pool,
        target.as_str(),
        &id.to_string(),
        LOCK_EXPIRY_SECS,
    )
    .await?
        && row.user_id != user_id
    {
        return Err(locked_error(ctx, &row).await);
    }
    Ok(())
}

/// Removes any lock of a deleted object.
pub async fn clear(ctx: &AppContext, target: LockTarget, id: Uuid) -> Result<(), ApiError> {
    axiom_db::locks::clear(&ctx.db.pool, target.as_str(), &id.to_string()).await?;
    Ok(())
}

async fn locked_error(ctx: &AppContext, row: &LockRow) -> ApiError {
    let who = UserService::get(ctx, row.user_id)
        .await
        .ok()
        .flatten()
        .map(|u| u.name())
        .unwrap_or_else(|| "another user".into());
    ApiError::permission_denied_code(format!("{who} is editing this right now."), "locked")
}

/// Periodic cleanup of expired locks.
pub async fn cleanup(ctx: &AppContext) -> Result<u64, ApiError> {
    Ok(axiom_db::locks::delete_expired(&ctx.db.pool, LOCK_EXPIRY_SECS).await?)
}
