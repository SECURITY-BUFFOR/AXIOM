//! Request extractors: authenticated user (session or bearer token) and JSON bodies with API-style errors.

use std::net::{IpAddr, SocketAddr};
use std::sync::Once;

use axiom_core::users::{User, UserService};
use axiom_core::{ApiError, AppContext};
use axiom_db::api_tokens::ApiTokenRow;
use axum::Json;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::header;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::HttpError;
use crate::session::Session;

/// The authenticated principal.
#[derive(Clone, Debug)]
pub struct AuthUser {
    pub user: User,
    /// Set when authenticated with an API token.
    pub token: Option<ApiTokenRow>,
    /// Sudo mode active (session flag or token flag), only meaningful for superusers.
    pub admin_enabled: bool,
}

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.user.is_admin(self.admin_enabled)
    }
    pub fn via_token(&self) -> bool {
        self.token.is_some()
    }
    /// Operations that must not be performed with an API token (MFA, tokens, sudo).
    pub fn forbid_token(&self) -> Result<(), ApiError> {
        if self.via_token() {
            Err(ApiError::permission_denied_code(
                "API tokens cannot be used for this action. Sign in to the web interface to do it.",
                "permission_denied_with_apitoken_auth",
            ))
        } else {
            Ok(())
        }
    }
    /// The caller for domain services.
    pub fn caller(&self) -> axiom_core::access::Caller {
        axiom_core::access::Caller::new(self.user.clone(), self.admin_enabled)
    }
    pub fn require_admin(&self) -> Result<(), ApiError> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(ApiError::permission_denied(
                "You do not have permission to perform this action.",
            ))
        }
    }
}

const MALFORMED_BEARER: &str =
    "Malformed Authorization header: expected \"Bearer\" followed by exactly one token.";

async fn authenticate(parts: &mut Parts, ctx: &AppContext) -> Result<Option<AuthUser>, ApiError> {
    if let Some(auth) = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let mut it = auth.split_whitespace();
        if it.next().is_some_and(|s| s.eq_ignore_ascii_case("bearer")) {
            let token = it
                .next()
                .ok_or_else(|| ApiError::auth_failed(MALFORMED_BEARER))?;
            if it.next().is_some() {
                return Err(ApiError::auth_failed(MALFORMED_BEARER));
            }
            let (user, row) = axiom_core::apitoken::authenticate(ctx, token).await?;
            let admin_enabled = user.is_superuser && row.admin_permissions_enabled;
            return Ok(Some(AuthUser {
                user,
                token: Some(row),
                admin_enabled,
            }));
        }
    }
    let Some(session) = parts.extensions.get::<Session>().cloned() else {
        return Ok(None);
    };
    let snapshot = session.snapshot().await;
    let Some(user_id) = snapshot.user_id() else {
        return Ok(None);
    };
    let Some(user) = UserService::get(ctx, user_id).await? else {
        // User deleted: drop the stale session.
        session.0.lock().await.destroy();
        return Ok(None);
    };
    if !user.is_active {
        session.0.lock().await.destroy();
        return Ok(None);
    }
    let admin_enabled = user.is_superuser && snapshot.admin_enabled();
    Ok(Some(AuthUser {
        user,
        token: None,
        admin_enabled,
    }))
}

impl FromRequestParts<AppContext> for AuthUser {
    type Rejection = HttpError;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &AppContext,
    ) -> Result<Self, Self::Rejection> {
        authenticate(parts, ctx)
            .await?
            .ok_or_else(|| HttpError(ApiError::not_authenticated()))
    }
}

/// Like [`AuthUser`] but anonymous requests are allowed (`None`).
pub struct OptionalAuthUser(pub Option<AuthUser>);

impl FromRequestParts<AppContext> for OptionalAuthUser {
    type Rejection = HttpError;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &AppContext,
    ) -> Result<Self, Self::Rejection> {
        Ok(OptionalAuthUser(authenticate(parts, ctx).await?))
    }
}

/// Address of the client: the TCP peer, or the last `X-Forwarded-For` entry when
/// `USE_X_FORWARDED_FOR` says a reverse proxy sets it (the last entry is the one the proxy adds;
/// earlier ones come from the client and can be forged).
pub struct ClientAddr(pub String);

impl FromRequestParts<AppContext> for ClientAddr {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &AppContext,
    ) -> Result<Self, Self::Rejection> {
        let forwarded = ctx
            .settings
            .use_x_forwarded_for
            .then(|| {
                parts
                    .headers
                    .get_all("x-forwarded-for")
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .flat_map(|v| v.split(','))
                    .map(str::trim)
                    .rfind(|v| !v.is_empty())
                    .and_then(forwarded_for)
            })
            .flatten();
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        Ok(ClientAddr(
            forwarded
                .or(peer)
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| "unknown".into()),
        ))
    }
}

/// The address in an entry of `X-Forwarded-For`. Some proxies add the port, or brackets.
fn forwarded_for(entry: &str) -> Option<IpAddr> {
    static UNKNOWN: Once = Once::new();
    let bare = entry.trim_start_matches('[').trim_end_matches(']');
    let address = bare.parse().ok();
    let address = address.or_else(|| Some(entry.parse::<SocketAddr>().ok()?.ip()));
    if address.is_none() {
        // The proxy would say the same in every request.
        UNKNOWN.call_once(|| {
            tracing::warn!(
                "X-Forwarded-For has “{entry}”, which is no address: everybody behind the proxy \
                 counts as one"
            );
        });
    }
    address
}

/// JSON body extractor that reports malformed input with the API error envelope.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = HttpError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(rej) => Err(HttpError(ApiError::bad_request(rej.body_text()))),
        }
    }
}

/// JSON body extractor for content that is also edited live (section and finding fields,
/// notes, finding templates): line breaks are stored as `\n` only. The browser editor counts a
/// `\r\n` pair as one character while the server counts two, so text saved with `\r\n` through
/// the REST API would make live edits of the same field fall out of step.
pub struct TextJson(pub Value);

impl<S> FromRequest<S> for TextJson
where
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let ApiJson(mut v) = ApiJson::<Value>::from_request(req, state).await?;
        normalize_line_breaks(&mut v);
        Ok(TextJson(v))
    }
}

/// Replace every `\r\n` in the strings of `v` (recursively) with `\n`.
pub fn normalize_line_breaks(v: &mut Value) {
    match v {
        Value::String(s) if s.contains("\r\n") => *s = s.replace("\r\n", "\n"),
        Value::Array(items) => items.iter_mut().for_each(normalize_line_breaks),
        Value::Object(map) => map.values_mut().for_each(normalize_line_breaks),
        _ => {}
    }
}

#[cfg(test)]
mod line_break_tests {
    use super::normalize_line_breaks;
    use serde_json::json;

    #[test]
    fn nested_strings_are_normalised() {
        let mut v = json!({
            "title": "a\r\nb",
            "data": {"list": ["x\r\ny\r\n", {"md": "\r\n\r\n"}], "n": 1, "lone": "a\rb"},
        });
        normalize_line_breaks(&mut v);
        assert_eq!(
            v,
            json!({
                "title": "a\nb",
                "data": {"list": ["x\ny\n", {"md": "\n\n"}], "n": 1, "lone": "a\rb"},
            })
        );
    }
}

#[cfg(test)]
mod hostile_json_tests {
    use super::{ApiJson, FromRequest, Request};
    use serde_json::Value;

    /// JSON whose strings hold more JSON, each marked as `serde_json`'s private raw value. The
    /// recursion limit started over in every layer (RUSTSEC-2026-0650), so a small body
    /// overflowed the stack and ended the whole process.
    fn nested_raw_values(layers: usize) -> String {
        let mut body = "1".to_string();
        for _ in 0..layers {
            let inner = format!("{}{body}{}", "[".repeat(120), "]".repeat(120))
                .replace('\\', "\\u005c")
                .replace('"', "\\u0022");
            body = format!("{{\"$serde_json::private::RawValue\":\"{inner}\"}}");
        }
        body
    }

    #[tokio::test]
    async fn nested_raw_values_do_not_overflow_the_stack() {
        for layers in 1..=8 {
            let req = Request::builder()
                .method("POST")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(nested_raw_values(layers)))
                .unwrap();
            // Accepted or refused: either is fine, as long as the process survives.
            let _ = ApiJson::<Value>::from_request(req, &()).await;
        }
    }
}
