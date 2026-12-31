//! Password reset by email ("forgot password").
//!
//! A reset token is `<expiry>-<signature>`: the expiry as a Unix time in base 36 and a keyed
//! SHA3 HMAC (key derived from `SECRET_KEY`) over the purpose, the account id, the expiry, the
//! email address and the current password hash. Nothing is stored: a token stops working when it
//! expires or as soon as the password or the address changes, so it can be used once.

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::{self, Event, Subject};
use crate::users::{PasswordChange, User, UserService};
use crate::{ApiError, AppContext, throttle};

/// How long a reset link stays valid.
pub const VALIDITY_HOURS: i64 = 24;

fn signing_key(ctx: &AppContext) -> Vec<u8> {
    axiom_crypto::hash::hmac_sha3_256(
        ctx.settings.secret_key.as_bytes(),
        b"axiom/password-reset/v1",
    )
}

fn to_base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

fn signature(ctx: &AppContext, user: &User, expires: u64) -> String {
    let email = user.email.as_deref().unwrap_or("").to_lowercase();
    let password = user.password_hash.as_deref().unwrap_or("");
    let msg = format!("reset\0{}\0{expires}\0{email}\0{password}", user.id);
    axiom_crypto::hash::hmac_sha3_256_hex(&signing_key(ctx), msg.as_bytes())
}

/// A new reset token for `user`.
pub fn issue_token(ctx: &AppContext, user: &User) -> String {
    let expires = (Utc::now() + Duration::hours(VALIDITY_HOURS))
        .timestamp()
        .max(0) as u64;
    format!("{}-{}", to_base36(expires), signature(ctx, user, expires))
}

/// True when `token` is a valid, unexpired token for the current password of `user`.
pub fn token_valid(ctx: &AppContext, user: &User, token: &str) -> bool {
    let Some((exp, sig)) = token.trim().split_once('-') else {
        return false;
    };
    let Ok(expires) = u64::from_str_radix(exp, 36) else {
        return false;
    };
    if expires < Utc::now().timestamp().max(0) as u64 {
        return false;
    }
    let expected = signature(ctx, user, expires);
    axiom_crypto::hash::constant_time_eq(expected.as_bytes(), sig.as_bytes())
}

fn invalid_link() -> ApiError {
    ApiError::validation("This password reset link is invalid or has expired. Request a new one.")
}

/// The account a token belongs to, if the token is valid.
pub async fn check(ctx: &AppContext, user_id: &str, token: &str) -> Result<User, ApiError> {
    if !enabled(ctx) {
        return Err(invalid_link());
    }
    let id = Uuid::parse_str(user_id.trim()).map_err(|_| invalid_link())?;
    let user = UserService::get(ctx, id)
        .await?
        .filter(|u| u.is_active && u.can_login_local)
        .ok_or_else(invalid_link)?;
    if !token_valid(ctx, &user, token) {
        return Err(invalid_link());
    }
    Ok(user)
}

/// `{username, email}` shown on the "set password" page.
pub fn account_json(user: &User) -> Value {
    json!({"username": user.username, "email": user.email, "name": user.name()})
}

/// Set a new password with a reset token. Ends every session of the account.
pub async fn reset(
    ctx: &AppContext,
    user_id: &str,
    token: &str,
    password: &str,
) -> Result<(), ApiError> {
    let user = check(ctx, user_id, token).await?;
    // Whoever reads the emails of somebody gets no new tries for their second factor.
    UserService::set_password(ctx, &user, PasswordChange::to(password)).await
}

fn enabled(ctx: &AppContext) -> bool {
    ctx.config.get_bool("FORGOT_PASSWORD_ENABLED") && ctx.config.get_bool("LOCAL_USER_AUTH_ENABLED")
}

/// Whether the forgot-password flow can work: enabled, password sign-in on, a mail server with
/// a sender, and a real host name for the link.
pub fn available(ctx: &AppContext) -> bool {
    enabled(ctx)
        && ctx.settings.email.host.is_some()
        && crate::mail::sender(ctx).is_ok()
        && public_host(ctx).is_some()
}

/// Host name used in links sent by mail (the first configured, non-local `ALLOWED_HOSTS`
/// entry; wildcards cannot be used).
pub fn public_host(ctx: &AppContext) -> Option<String> {
    ctx.settings
        .allowed_hosts
        .iter()
        .map(|h| h.trim())
        .find(|h| {
            !h.is_empty()
                && !h.contains('*')
                && !h.starts_with('.')
                && !matches!(*h, "localhost" | "127.0.0.1" | "[::1]")
        })
        .map(str::to_string)
}

/// Handle a forgot-password request. Always answers the same way whether or not an account
/// exists; mails are sent in the background. `client` is the address of whoever asks.
pub async fn request(ctx: &AppContext, email: &str, client: &str) -> Result<(), ApiError> {
    if !ctx.config.get_bool("FORGOT_PASSWORD_ENABLED") {
        return Err(ApiError::permission_denied(
            "Password reset by email is disabled on this instance.",
        ));
    }
    let email = email.trim();
    if email.is_empty() || !email.contains('@') {
        return Err(ApiError::field("email", "Enter a valid email address."));
    }
    throttle::attempt(ctx, &throttle::RESET_CLIENT, &throttle::client(client)).await?;
    throttle::attempt(ctx, &throttle::RESET_EMAIL, email).await?;
    if !available(ctx) {
        tracing::warn!(
            "forgot password requested, but email, password sign-in or ALLOWED_HOSTS is not set up"
        );
        return Ok(());
    }
    let users: Vec<User> = axiom_db::users::active_by_email(&ctx.db.pool, email)
        .await?
        .into_iter()
        .map(User::from)
        .filter(|u| u.can_login_local)
        .collect();
    let ctx = ctx.clone();
    tokio::spawn(async move {
        for user in users {
            if let Err(e) = send_link(&ctx, &user).await {
                tracing::warn!(
                    "password reset mail to user {} failed: {}",
                    user.id,
                    e.message()
                );
            }
        }
    });
    Ok(())
}

/// Goes to the address of the account, never to the one that somebody typed: the database can take
/// two addresses for the same that are not.
async fn send_link(ctx: &AppContext, user: &User) -> Result<(), ApiError> {
    let to = user
        .email
        .as_deref()
        .ok_or_else(|| ApiError::internal("no email address"))?;
    let host = public_host(ctx).ok_or_else(|| ApiError::internal("no public host name"))?;
    let scheme = if ctx.settings.secure_cookies {
        "https"
    } else {
        "http"
    };
    let token = issue_token(ctx, user);
    // The token travels in the fragment so it does not end up in server logs.
    let link = format!(
        "{scheme}://{host}/login/set-password#user={}&token={}",
        user.id, token
    );
    let text = format!(
        "Hello {name},\n\nsomeone asked to reset the password of your account \"{username}\" on {host}.\n\
         To choose a new password, open this link within {VALIDITY_HOURS} hours:\n\n{link}\n\n\
         If this was not you, ignore this message; your password stays unchanged.\n",
        name = user.name(),
        username = user.username,
    );
    crate::mail::send(ctx, to, "Reset your password", &text).await?;
    audit::record(
        ctx,
        Event::PasswordResetRequested,
        None,
        Some(Subject::user(user)),
        json!({}),
    )
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::to_base36;

    #[test]
    fn base36() {
        assert_eq!(to_base36(0), "0");
        assert_eq!(to_base36(35), "z");
        assert_eq!(to_base36(36), "10");
        assert_eq!(
            u64::from_str_radix(&to_base36(1_800_000_000), 36).unwrap(),
            1_800_000_000
        );
    }
}
