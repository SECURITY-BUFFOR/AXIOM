//! Server-side sessions stored in the database.
//!
//! Cookie `sessionid` carries a random key; the database stores `HMAC(SECRET_KEY, key)` as the
//! lookup column and the key and JSON payload encrypted. Sessions slide: once half of the age
//! has elapsed a request extends them. `SESSION_EXPIRE_AT_BROWSER_CLOSE` semantics: no Max-Age.

use std::sync::Arc;

use axiom_core::{AppContext, SessionData};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;
use chrono::{Duration, Utc};
use cookie::{Cookie, SameSite};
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

async fn load(ctx: &AppContext, key: &str) -> Option<SessionData> {
    let row = axiom_db::sessions::find(&ctx.db.pool, &key_hash(ctx, key))
        .await
        .ok()
        .flatten()?;
    let data: serde_json::Map<String, serde_json::Value> =
        ctx.cipher.dec_json(&row.payload).ok()?;
    Some(SessionData {
        key: Some(key.to_string()),
        data,
        expire_date: Some(row.expires),
        ..Default::default()
    })
}

/// True while the session `key` still exists, has not expired and belongs to `user_id`.
pub async fn session_still_valid(ctx: &AppContext, key: &str, user_id: uuid::Uuid) -> bool {
    match load(ctx, key).await {
        Some(s) => s.user_id() == Some(user_id) && s.expire_date.is_some_and(|e| e > Utc::now()),
        None => false,
    }
}

pub async fn session_middleware(
    State(ctx): State<AppContext>,
    mut req: Request,
    next: Next,
) -> Response {
    let presented = cookie_value(req.headers(), SESSION_COOKIE);
    let mut data = match &presented {
        Some(key) => load(&ctx, key).await.unwrap_or_default(),
        None => SessionData::default(),
    };
    // Sliding expiry: extend once less than half of the lifetime remains.
    if let (Some(_), Some(exp)) = (&data.key, data.expire_date) {
        let age =
            Duration::from_std(ctx.settings.session_cookie_age).unwrap_or(Duration::hours(14));
        if exp - Utc::now() < age / 2 {
            data.modified = true;
        }
    }
    let session = Session(Arc::new(Mutex::new(data)));
    req.extensions_mut().insert(session.clone());

    let mut response = next.run(req).await;

    let mut data = session.0.lock().await;
    let secure = ctx.settings.secure_cookies;
    if data.destroyed {
        if let Some(key) = &data.key {
            let _ = axiom_db::sessions::remove(&ctx.db.pool, &key_hash(&ctx, key)).await;
        }
        if presented.is_some() {
            let c = Cookie::build((SESSION_COOKIE, ""))
                .path("/")
                .http_only(true)
                .same_site(SameSite::Strict)
                .secure(secure)
                .max_age(cookie::time::Duration::ZERO);
            set_cookie(&mut response, c.build());
        }
        return response;
    }
    if !data.modified {
        return response;
    }
    // Empty anonymous sessions are not persisted.
    if data.data.is_empty() && data.key.is_none() {
        return response;
    }
    let old_key = data.key.clone();
    if data.cycle || data.key.is_none() {
        data.key = Some(axiom_crypto::hash::random_hex(32));
        if let Some(old) = &old_key {
            let _ = axiom_db::sessions::remove(&ctx.db.pool, &key_hash(&ctx, old)).await;
        }
    }
    let key = data.key.clone().expect("set above");
    let expire = Utc::now()
        + Duration::from_std(ctx.settings.session_cookie_age).unwrap_or(Duration::hours(14));
    data.expire_date = Some(expire);
    let (Ok(key_enc), Ok(data_enc)) = (ctx.cipher.enc_str(&key), ctx.cipher.enc_json(&data.data))
    else {
        tracing::error!("session: encryption failed");
        return response;
    };
    if let Err(e) = axiom_db::sessions::store(
        &ctx.db.pool,
        &key_hash(&ctx, &key),
        &key_enc,
        &data_enc,
        expire,
        data.user_id(),
    )
    .await
    {
        tracing::error!("session: cannot persist: {e}");
        return response;
    }
    if Some(&key) != presented.as_ref() || data.cycle {
        let c = Cookie::build((SESSION_COOKIE, key.clone()))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Strict)
            .secure(secure);
        set_cookie(&mut response, c.build());
    }
    data.modified = false;
    data.cycle = false;
    response
}

pub fn set_cookie(response: &mut Response, cookie: Cookie<'_>) {
    if let Ok(v) = http::HeaderValue::from_str(&cookie.to_string()) {
        response.headers_mut().append(http::header::SET_COOKIE, v);
    }
}
