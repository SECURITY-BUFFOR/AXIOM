//! Server-side sessions stored in the database.
//!
//! Cookie `sessionid` carries a random key; the database stores `HMAC(SECRET_KEY, key)` as the
//! lookup column and the key and JSON payload encrypted. Sessions slide: once half of the age
//! has elapsed a request extends them. One that ended while a request was still running stays
//! ended. The cookie has no Max-Age: the browser drops it when it closes.

use std::sync::Arc;

use axiom_core::{ApiError, AppContext, SessionData};
use axiom_db::sessions::Changed;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use cookie::{Cookie, CookieBuilder, SameSite};
use tokio::sync::Mutex;

use crate::error::HttpError;

pub const SESSION_COOKIE: &str = "sessionid";

/// Shared handle to the request's session. Lock it to read or mutate.
#[derive(Clone, Default)]
pub struct Session(pub Arc<Mutex<SessionData>>);

impl Session {
    pub async fn snapshot(&self) -> SessionData {
        self.0.lock().await.clone()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Session>()
            .cloned()
            .ok_or_else(|| HttpError(axiom_core::ApiError::internal("session middleware missing")))
    }
}

pub fn cookie_value(req_headers: &http::HeaderMap, name: &str) -> Option<String> {
    for raw in req_headers.get_all(http::header::COOKIE) {
        let Ok(s) = raw.to_str() else { continue };
        for part in Cookie::split_parse(s).flatten() {
            if part.name() == name {
                return Some(part.value().to_string());
            }
        }
    }
    None
}

/// Lookup digest of a session key (see `axiom_core::session::lookup_digest`).
pub fn key_hash(ctx: &AppContext, key: &str) -> Vec<u8> {
    axiom_core::session::lookup_digest(&ctx.settings.secret_key, key)
}

/// A session as a request finds it.
#[derive(Default)]
struct Found {
    data: SessionData,
    /// Its payload in the database.
    stored: Vec<u8>,
}

/// Nothing is found when it has ended. An error means that nobody knows.
async fn load(ctx: &AppContext, key: &str) -> Result<Found, ApiError> {
    let Some(row) = axiom_db::sessions::find(&ctx.db.pool, &key_hash(ctx, key)).await? else {
        return Ok(Found::default());
    };
    let data = match ctx.cipher.dec_json(&row.payload) {
        Ok(data) => data,
        // It stays unreadable, and signing in makes a new one.
        Err(e) => {
            tracing::warn!("a session cannot be read, so somebody has to sign in again: {e}");
            return Ok(Found::default());
        }
    };
    let data = SessionData {
        key: Some(key.to_string()),
        data,
        expire_date: Some(row.expires),
        ..Default::default()
    };
    Ok(Found {
        data,
        stored: row.payload,
    })
}

/// What the session `key` of `user_id` allows now: whether its administrator mode is on, or
/// nothing when it has ended.
pub async fn still_signed_in(
    ctx: &AppContext,
    key: &str,
    user_id: uuid::Uuid,
) -> Result<Option<bool>, ApiError> {
    let session = load(ctx, key).await?.data;
    Ok((session.user_id() == Some(user_id)).then(|| session.admin_enabled()))
}

fn lifetime(ctx: &AppContext) -> Duration {
    Duration::from_std(ctx.settings.session_cookie_age).unwrap_or(Duration::hours(14))
}

pub async fn session_middleware(
    State(ctx): State<AppContext>,
    mut req: Request,
    next: Next,
) -> Response {
    // The files of the web interface are the same for everybody.
    if !req.uri().path().starts_with("/api/") {
        req.extensions_mut().insert(Session::default());
        return next.run(req).await;
    }
    let presented = cookie_value(req.headers(), SESSION_COOKIE);
    let found = match &presented {
        Some(key) => load(&ctx, key).await,
        None => Ok(Found::default()),
    };
    let Found { data, stored } = match found {
        Ok(found) => found,
        Err(e) => return HttpError(e).into_response(),
    };
    let session = Session(Arc::new(Mutex::new(data)));
    req.extensions_mut().insert(session.clone());

    let mut response = next.run(req).await;

    let mut data = session.0.lock().await;
    match keep(&ctx, &mut data, &stored).await {
        Ok(Kept::AsItWas) => {}
        Ok(Kept::New(key)) => set_cookie(&mut response, cookie(&ctx, key).build()),
        Ok(Kept::Gone) if presented.is_some() => {
            let gone = cookie(&ctx, String::new()).max_age(cookie::time::Duration::ZERO);
            set_cookie(&mut response, gone.build());
        }
        Ok(Kept::Gone) => {}
        // What the answer says did not happen.
        Err(e) => return HttpError(e).into_response(),
    }
    response
}

fn cookie(ctx: &AppContext, key: String) -> CookieBuilder<'static> {
    Cookie::build((SESSION_COOKIE, key))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(ctx.settings.secure_cookies)
}

/// What the browser has to know about its session after a request.
enum Kept {
    AsItWas,
    /// It has another key now.
    New(String),
    Gone,
}

/// Stores what a request made of the session. `before` is its payload when the request began.
async fn keep(ctx: &AppContext, data: &mut SessionData, before: &[u8]) -> Result<Kept, ApiError> {
    let pool = &ctx.db.pool;
    let lookup = data.key.as_deref().map(|key| key_hash(ctx, key));
    if data.destroyed {
        if let Some(lookup) = &lookup {
            axiom_db::sessions::remove(pool, lookup).await?;
        }
        return Ok(Kept::Gone);
    }
    let now = Utc::now();
    let expires = now + lifetime(ctx);
    if !data.modified {
        // Sliding expiry: extend once less than half of the lifetime remains.
        if let (Some(lookup), Some(until)) = (&lookup, data.expire_date)
            && until - now < lifetime(ctx) / 2
            && let Err(e) = axiom_db::sessions::extend(pool, lookup, expires).await
        {
            // The request itself is done, and the next one tries again.
            tracing::warn!("a session could not be extended: {e}");
        }
        return Ok(Kept::AsItWas);
    }
    // Empty anonymous sessions are not persisted.
    if data.data.is_empty() && lookup.is_none() {
        return Ok(Kept::AsItWas);
    }
    let payload = ctx.cipher.enc_json(&data.data)?;
    if let Some(lookup) = lookup.as_ref().filter(|_| !data.cycle) {
        let new = Changed {
            before,
            payload: &payload,
            expires,
            user_id: data.user_id(),
        };
        if axiom_db::sessions::change(pool, lookup, new).await? {
            return Ok(Kept::AsItWas);
        }
        if axiom_db::sessions::find(pool, lookup).await?.is_none() {
            // Somebody signed out here, or ended all sessions. It stays like that.
            return Ok(Kept::Gone);
        }
        return Err(ApiError::conflict(
            "Something else changed your session at the same moment. Try again.",
        ));
    }
    if let Some(old) = &lookup {
        axiom_db::sessions::remove(pool, old).await?;
    }
    let key = axiom_crypto::hash::random_hex(32);
    let hash = key_hash(ctx, &key);
    let user = data.user_id();
    axiom_db::sessions::insert(pool, &hash, &payload, expires, user).await?;
    Ok(Kept::New(key))
}

pub fn set_cookie(response: &mut Response, cookie: Cookie<'_>) {
    if let Ok(v) = http::HeaderValue::from_str(&cookie.to_string()) {
        response.headers_mut().append(http::header::SET_COOKIE, v);
    }
}
