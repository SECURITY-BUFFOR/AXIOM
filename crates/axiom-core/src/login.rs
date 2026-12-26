//! The sign-in state machine and session-level permissions.
//!
//! ```text
//!   password ──► [second factor (TOTP | backup code | FIDO2), within MFA_LOGIN_TIMEOUT]
//!            ──► [new password, when the account must change it] ──► signed in
//! ```
//!
//! Progress is kept in the session under [`LOGIN_STATE_KEY`]; the session counts as signed in
//! only once [`AUTH_USER_KEY`] is set, so a half-finished sign-in never authenticates.
//! Signing in again with the account that is already signed in is a *re-authentication*: it
//! refreshes the time used by sensitive operations ([`require_recent_auth`]) and keeps the
//! session. Single sign-on (OIDC, remote user) skips the local second factor.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::{self, Event, Subject};
use crate::session::{ADMIN_ENABLED_KEY, AUTH_USER_KEY, AUTHENTICATION_INFO_KEY, LOGIN_STATE_KEY};
use crate::throttle;
use crate::users::{User, UserService};
use crate::{ApiError, AppContext, SessionData};

/// Where a sign-in stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// Password accepted, waiting for a second factor.
    SecondFactor,
    /// Identity confirmed, waiting for the new password the account must set.
    NewPassword,
}

/// Pending sign-in kept in the session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub user: Uuid,
    pub stage: Stage,
    pub started: DateTime<Utc>,
    /// Confirms the identity of the account already signed in to this session.
    pub reauth: bool,
    pub provider: String,
    /// FIDO2 authentication state (between begin and complete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fido2: Option<Value>,
}

/// Answer of each sign-in step.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done { first_login: Option<bool> },
    SecondFactorNeeded(Vec<Value>),
    NewPasswordNeeded,
}

impl Outcome {
    pub fn to_json(&self) -> Value {
        match self {
            Outcome::Done {
                first_login: Some(f),
            } => json!({"status": "success", "first_login": f}),
            Outcome::Done { first_login: None } => json!({"status": "success"}),
            Outcome::SecondFactorNeeded(methods) => {
                json!({"status": "mfa-required", "mfa": methods})
            }
            Outcome::NewPasswordNeeded => json!({"status": "password-change-required"}),
        }
    }
}

const BAD_CREDENTIALS: &str = "Invalid username or password";

fn invalid_credentials() -> ApiError {
    ApiError::validation(BAD_CREDENTIALS)
}

fn pending(session: &SessionData) -> Option<Pending> {
    session
        .get(LOGIN_STATE_KEY)
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
}

fn store_pending(session: &mut SessionData, p: &Pending) {
    session.set(
        LOGIN_STATE_KEY,
        serde_json::to_value(p).expect("serialisable"),
    );
}

/// The pending sign-in, if it is still within the time allowed for it.
fn active_pending(ctx: &AppContext, session: &mut SessionData) -> Result<Pending, ApiError> {
    let p = pending(session).ok_or_else(|| ApiError::bad_request("No sign-in is in progress."))?;
    let limit = Duration::from_std(ctx.settings.mfa_login_timeout).unwrap_or(Duration::minutes(5));
    if Utc::now() - p.started > limit {
        session.remove(LOGIN_STATE_KEY);
        return Err(ApiError::bad_request(
            "The sign-in took too long. Start again with your password.",
        ));
    }
    Ok(p)
}

fn throttle_subjects(username: &str, client: &str) -> (String, String) {
    let u = username.trim().to_lowercase();
    (format!("{u}\u{0}{client}"), u)
}

/// Step 1: username and password.
pub async fn with_password(
    ctx: &AppContext,
    session: &mut SessionData,
    username: &str,
    password: &str,
    client: &str,
) -> Result<Outcome, ApiError> {
    if !ctx.config.get_bool("LOCAL_USER_AUTH_ENABLED") {
        return Err(ApiError::permission_denied(
            "Signing in with a password is disabled on this instance.",
        ));
    }
    let (per_client, per_account) = throttle_subjects(username, client);
    throttle::attempt(ctx, &throttle::LOGIN, &per_client).await?;
    throttle::attempt(ctx, &throttle::LOGIN_ACCOUNT, &per_account).await?;

    let user = if username.trim().is_empty() {
        None
    } else {
        UserService::by_username(ctx, username).await?
    };
    let stored = user
        .as_ref()
        .filter(|u| u.is_active && u.can_login_local)
        .and_then(|u| u.password_hash.clone());
    let check = crate::password::verify_async(password.to_string(), stored.clone()).await?;
    let user = match user {
        Some(u) if stored.is_some() && check.valid => u,
        other => {
            audit::record(
                ctx,
                Event::SignInFailed,
                None,
                other.as_ref().map(Subject::user),
                json!({"username": username.trim(), "client": client, "step": "password"}),
            )
            .await;
            return Err(invalid_credentials());
        }
    };
    throttle::clear(ctx, &throttle::LOGIN, &per_client).await;
    if check.needs_rehash {
        let new_hash = crate::password::hash_async(password.to_string()).await?;
        axiom_db::users::replace_hash(&ctx.db.pool, user.id, &new_hash).await?;
    }
    begin_after_first_factor(ctx, session, user, "local", true).await
}

/// After the first factor: start the second-factor step, the password step or finish.
async fn begin_after_first_factor(
    ctx: &AppContext,
    session: &mut SessionData,
    user: User,
    provider: &str,
    local: bool,
) -> Result<Outcome, ApiError> {
    let reauth = session.user_id() == Some(user.id);
    if !reauth {
        // Another account (or none) was signed in to this session: start over.
        session.flush();
    } else {
        session.remove(LOGIN_STATE_KEY);
    }
    if local && user.is_mfa_enabled {
        let methods = crate::mfa::methods_json(ctx, user.id).await?;
        store_pending(
            session,
            &Pending {
                user: user.id,
                stage: Stage::SecondFactor,
                started: Utc::now(),
                reauth,
                provider: provider.to_string(),
                fido2: None,
            },
        );
        return Ok(Outcome::SecondFactorNeeded(methods));
    }
    after_second_factor(ctx, session, user, provider, reauth, local).await
}

async fn after_second_factor(
    ctx: &AppContext,
    session: &mut SessionData,
    user: User,
    provider: &str,
    reauth: bool,
    local: bool,
) -> Result<Outcome, ApiError> {
    if local && !reauth && user.must_change_password {
        store_pending(
            session,
            &Pending {
                user: user.id,
                stage: Stage::NewPassword,
                started: Utc::now(),
                reauth,
                provider: provider.to_string(),
                fido2: None,
            },
        );
        return Ok(Outcome::NewPasswordNeeded);
    }
    finish(ctx, session, &user, provider, reauth).await
}

/// Mark the session as signed in (or refresh the re-authentication time).
async fn finish(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
    provider: &str,
    reauth: bool,
) -> Result<Outcome, ApiError> {
    session.remove(LOGIN_STATE_KEY);
    let now = Utc::now().to_rfc3339();
    if reauth && session.user_id() == Some(user.id) {
        let mut info = session.get_object(AUTHENTICATION_INFO_KEY);
        info.insert("reauth_time".into(), json!(now));
        info.insert("reauth_provider".into(), json!(provider));
        session.set(AUTHENTICATION_INFO_KEY, Value::Object(info));
        axiom_db::users::clear_mfa_failures(&ctx.db.pool, user.id).await?;
        return Ok(Outcome::Done { first_login: None });
    }
    session.flush();
    session.set(AUTH_USER_KEY, json!(user.id.to_string()));
    session.set(
        AUTHENTICATION_INFO_KEY,
        json!({"login_time": now, "provider": provider}),
    );
    let previous = axiom_db::users::record_login(&ctx.db.pool, user.id).await?;
    audit::record(
        ctx,
        Event::SignInSucceeded,
        Some(user),
        Some(Subject::user(user)),
        json!({"provider": provider}),
    )
    .await;
    Ok(Outcome::Done {
        first_login: Some(previous.is_none()),
    })
}

async fn pending_user(ctx: &AppContext, p: &Pending) -> Result<User, ApiError> {
    UserService::get(ctx, p.user)
        .await?
        .filter(|u| u.is_active)
        .ok_or_else(|| ApiError::bad_request("No sign-in is in progress."))
}

fn mfa_locked() -> ApiError {
    ApiError::permission_denied_code(
        "Too many wrong codes: the account is locked. Ask an administrator to unlock it.",
        "mfa-locked",
    )
}

/// Take one try before looking at the answer, so parallel requests cannot get more than the
/// allowed number. A successful sign-in gives the tries back.
async fn take_attempt(ctx: &AppContext, user: &User) -> Result<(), ApiError> {
    let max = ctx.settings.mfa_max_failed_attempts as i32;
    if axiom_db::users::take_mfa_attempt(&ctx.db.pool, user.id, max).await? {
        Ok(())
    } else {
        Err(mfa_locked())
    }
}

async fn record_failure(ctx: &AppContext, user: &User, method: &str) {
    audit::record(
        ctx,
        Event::SignInFailed,
        None,
        Some(Subject::user(user)),
        json!({"username": user.username, "step": "second_factor", "method": method}),
    )
    .await;
}

/// Step 2: a TOTP or backup code for one of the account's methods.
pub async fn with_code(
    ctx: &AppContext,
    session: &mut SessionData,
    method_id: Uuid,
    code: &str,
) -> Result<Outcome, ApiError> {
    let p = active_pending(ctx, session)?;
    if p.stage != Stage::SecondFactor {
        return Err(ApiError::bad_request("No second factor is expected now."));
    }
    let user = pending_user(ctx, &p).await?;
    take_attempt(ctx, &user).await?;
    if !crate::mfa::verify_code(ctx, user.id, method_id, code).await? {
        record_failure(ctx, &user, "code").await;
        return Err(ApiError::field("code", "The code is not valid."));
    }
    axiom_db::users::clear_mfa_failures(&ctx.db.pool, user.id).await?;
    after_second_factor(ctx, session, user, &p.provider, p.reauth, true).await
}

/// Step 2 with a security key, part 1: the challenge for the browser.
pub async fn fido2_begin(ctx: &AppContext, session: &mut SessionData) -> Result<Value, ApiError> {
    let mut p = active_pending(ctx, session)?;
    if p.stage != Stage::SecondFactor {
        return Err(ApiError::bad_request("No second factor is expected now."));
    }
    let user = pending_user(ctx, &p).await?;
    if user.mfa_failures >= ctx.settings.mfa_max_failed_attempts as i32 {
        return Err(mfa_locked());
    }
    let (challenge, state) = crate::mfa::fido2_challenge(ctx, user.id).await?;
    p.fido2 = Some(state);
    store_pending(session, &p);
    Ok(challenge)
}

/// Step 2 with a security key, part 2: the signed challenge.
pub async fn fido2_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    credential: Value,
) -> Result<Outcome, ApiError> {
    let mut p = active_pending(ctx, session)?;
    let state = p
        .fido2
        .take()
        .ok_or_else(|| ApiError::bad_request("Start the security key sign-in first."))?;
    store_pending(session, &p);
    let user = pending_user(ctx, &p).await?;
    take_attempt(ctx, &user).await?;
    if !crate::mfa::fido2_verify(ctx, user.id, state, credential).await? {
        record_failure(ctx, &user, "security_key").await;
        return Err(ApiError::validation(
            "The security key could not be verified.",
        ));
    }
    axiom_db::users::clear_mfa_failures(&ctx.db.pool, user.id).await?;
    after_second_factor(ctx, session, user, &p.provider, p.reauth, true).await
}

/// Step 3: the new password of an account that must change it.
pub async fn with_new_password(
    ctx: &AppContext,
    session: &mut SessionData,
    password: &str,
) -> Result<Outcome, ApiError> {
    let p = active_pending(ctx, session)?;
    if p.stage != Stage::NewPassword {
        return Err(ApiError::bad_request("No password change is expected now."));
    }
    let user = pending_user(ctx, &p).await?;
    let check =
        crate::password::verify_async(password.to_string(), user.password_hash.clone()).await?;
    if check.valid {
        return Err(ApiError::field(
            "password",
            "Choose a password different from the current one.",
        ));
    }
    UserService::set_password(ctx, &user, password, false, None, Some(&user)).await?;
    let user = UserService::get(ctx, user.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    finish(ctx, session, &user, &p.provider, p.reauth).await
}

/// Sign in (or re-authenticate) an account identified by single sign-on.
pub async fn with_external_identity(
    ctx: &AppContext,
    session: &mut SessionData,
    user: User,
    provider: &str,
) -> Result<Outcome, ApiError> {
    if !user.is_active {
        return Err(ApiError::auth_failed("The account is disabled."));
    }
    begin_after_first_factor(ctx, session, user, provider, false).await
}

/// End the session.
pub async fn logout(ctx: &AppContext, session: &mut SessionData, user: Option<&User>) {
    if let Some(u) = user {
        audit::record(
            ctx,
            Event::SignedOut,
            Some(u),
            Some(Subject::user(u)),
            json!({}),
        )
        .await;
    }
    session.destroy();
}

/// Sensitive operations (admin mode, own password, MFA methods, API tokens) need a
/// confirmation of the identity within `SENSITIVE_OPERATION_TIMEOUT`.
pub fn require_recent_auth(ctx: &AppContext, session: &SessionData) -> Result<(), ApiError> {
    let window = Duration::from_std(ctx.settings.sensitive_operation_timeout)
        .unwrap_or(Duration::minutes(15));
    match session.reauth_time() {
        Some(t) if Utc::now() - t <= window => Ok(()),
        _ => Err(ApiError::reauth_required()),
    }
}

/// Turn on superuser powers for this session.
pub async fn enable_admin(
    ctx: &AppContext,
    session: &mut SessionData,
    user: &User,
) -> Result<(), ApiError> {
    if !user.is_superuser {
        return Err(ApiError::denied());
    }
    require_recent_auth(ctx, session)?;
    session.set(ADMIN_ENABLED_KEY, json!(true));
    audit::record(ctx, Event::AdminModeOn, Some(user), None, json!({})).await;
    Ok(())
}

pub async fn disable_admin(ctx: &AppContext, session: &mut SessionData, user: &User) {
    if session.remove(ADMIN_ENABLED_KEY).is_some() {
        audit::record(ctx, Event::AdminModeOff, Some(user), None, json!({})).await;
    }
}
