//! Single sign-on: OpenID Connect (authorization code flow with PKCE) and sign-in from a
//! header set by an authenticating reverse proxy ("remote user").
//!
//! OIDC providers come from `OIDC_AUTHLIB_OAUTH_CLIENTS` (an object keyed by provider id, see
//! <https://axiom.securitybuffor.com/docs/setup/configuration/>). The ID token is taken directly
//! from the provider's token endpoint over the server's own HTTPS connection, which OpenID Connect
//! Core (section 3.1.3.7) accepts in place of a signature check; issuer, audience, expiry and nonce
//! are checked.
//! Accounts are found through identities that an administrator linked beforehand.

use axiom_db::users::SignInWays;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};

use crate::audit::{self, Event};
use crate::login::{Outcome, Proof};
use crate::session::OIDC_LOGIN_KEY;
use crate::{ApiError, AppContext, SessionData};

/// Provider id of the reverse-proxy sign-in.
pub const REMOTE_USER: &str = "remoteuser";
/// Time allowed between starting an OIDC sign-in and the provider's answer.
const OIDC_PENDING_MINUTES: i64 = 15;
const CLOCKS_DIFFER_SECONDS: i64 = 30;

/// One configured OIDC provider.
#[derive(Clone, Debug)]
pub struct OidcProvider {
    pub id: String,
    pub label: String,
    pub client_id: String,
    pub client_secret: String,
    pub metadata_url: String,
    pub scope: String,
    pub identifier_claim: String,
    pub require_email_verified: bool,
}

/// The settings that decide how people can sign in.
pub const SIGN_IN_SETTINGS: [&str; 3] = [
    "LOCAL_USER_AUTH_ENABLED",
    "OIDC_AUTHLIB_OAUTH_CLIENTS",
    "REMOTE_USER_AUTH_ENABLED",
];

/// The ways to sign in with these values of [`SIGN_IN_SETTINGS`].
pub fn ways_with(value: impl Fn(&str) -> Value) -> SignInWays {
    let [passwords, clients, remote] = SIGN_IN_SETTINGS.map(value);
    let clients = match clients {
        Value::String(s) => serde_json::from_str(&s).ok(),
        other => Some(other),
    };
    let mut providers: Vec<String> = parse_providers(clients).into_iter().map(|p| p.id).collect();
    if remote == Value::Bool(true) {
        providers.push(REMOTE_USER.into());
    }
    SignInWays {
        passwords: passwords == Value::Bool(true),
        providers,
    }
}

/// The ways to sign in now.
pub fn ways(ctx: &AppContext) -> SignInWays {
    ways_with(|id| ctx.config.get(id))
}

/// Configured OIDC providers (invalid entries are skipped with a warning).
pub fn oidc_providers(ctx: &AppContext) -> Vec<OidcProvider> {
    parse_providers(ctx.config.get_json("OIDC_AUTHLIB_OAUTH_CLIENTS"))
}

fn parse_providers(clients: Option<Value>) -> Vec<OidcProvider> {
    let Some(Value::Object(all)) = clients else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (id, cfg) in all {
        let s = |k: &str| cfg.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(client_id), Some(metadata_url)) = (s("client_id"), s("server_metadata_url"))
        else {
            tracing::warn!("OIDC provider {id}: client_id and server_metadata_url are required");
            continue;
        };
        let scope = cfg
            .pointer("/client_kwargs/scope")
            .and_then(Value::as_str)
            .unwrap_or("openid email profile")
            .to_string();
        out.push(OidcProvider {
            label: s("label").unwrap_or_else(|| id.clone()),
            client_secret: s("client_secret").unwrap_or_default(),
            identifier_claim: s("user_identifier_claim").unwrap_or_else(|| "email".into()),
            require_email_verified: cfg
                .get("require_email_verified")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            id,
            client_id,
            metadata_url,
            scope,
        });
    }
    out
}

pub fn oidc_provider(ctx: &AppContext, id: &str) -> Option<OidcProvider> {
    oidc_providers(ctx).into_iter().find(|p| p.id == id)
}

fn http() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(ApiError::internal)
}

fn provider_error(what: &str, detail: impl std::fmt::Display) -> ApiError {
    tracing::warn!("OIDC {what}: {detail}");
    ApiError::auth_failed(format!(
        "Sign-in with the identity provider failed ({what})."
    ))
}

async fn metadata(p: &OidcProvider) -> Result<Value, ApiError> {
    let res = http()?
        .get(&p.metadata_url)
        .send()
        .await
        .map_err(|e| provider_error("metadata", e))?;
    if !res.status().is_success() {
        return Err(provider_error("metadata", res.status()));
    }
    res.json().await.map_err(|e| provider_error("metadata", e))
}

fn query_string(pairs: &[(&str, &str)]) -> String {
    let mut s = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

/// Start an OIDC sign-in: remembers state, nonce and PKCE verifier in the session and returns
/// the provider URL to redirect the browser to. `base_url` is `scheme://host` of this
/// instance; the provider sends the browser back to `<base_url>/login/oidc/<id>/callback`.
pub async fn oidc_begin(
    ctx: &AppContext,
    session: &mut SessionData,
    provider_id: &str,
    base_url: &str,
    reauth: bool,
) -> Result<String, ApiError> {
    let p = oidc_provider(ctx, provider_id)
        .ok_or_else(|| ApiError::bad_request("Unknown sign-in provider."))?;
    let meta = metadata(&p).await?;
    let authorize = meta["authorization_endpoint"]
        .as_str()
        .ok_or_else(|| provider_error("metadata", "no authorization_endpoint"))?;
    let state = axiom_crypto::hash::random_hex(24);
    let nonce = axiom_crypto::hash::random_hex(24);
    let verifier = URL_SAFE_NO_PAD.encode(axiom_crypto::hash::random_bytes(48));
    let challenge =
        URL_SAFE_NO_PAD.encode(<sha2::Sha256 as sha2::Digest>::digest(verifier.as_bytes()));
    let redirect_uri = format!(
        "{}/login/oidc/{}/callback",
        base_url.trim_end_matches('/'),
        urlencoding::encode(&p.id)
    );
    let mut params = vec![
        ("response_type", "code"),
        ("client_id", p.client_id.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("scope", p.scope.as_str()),
        ("state", state.as_str()),
        ("nonce", nonce.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ];
    let reauth = reauth && session.user_id().is_some();
    if reauth {
        params.push(("prompt", "login"));
        params.push(("max_age", "0"));
    }
    session.set(
        OIDC_LOGIN_KEY,
        json!({
            "provider": p.id,
            "state": state,
            "nonce": nonce,
            "verifier": verifier,
            "redirect_uri": redirect_uri,
            "reauth": reauth,
            "started": Utc::now().to_rfc3339(),
        }),
    );
    let sep = if authorize.contains('?') { '&' } else { '?' };
    Ok(format!("{authorize}{sep}{}", query_string(&params)))
}

/// Claims of a JWT, without checking its signature (see the module documentation).
fn jwt_claims(token: &str) -> Option<Map<String, Value>> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('=').as_bytes())
        .ok()?;
    match serde_json::from_slice(&bytes).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn check_id_token(
    claims: &Map<String, Value>,
    issuer: Option<&str>,
    client_id: &str,
    nonce: &str,
) -> Result<(), &'static str> {
    if let Some(iss) = issuer
        && claims.get("iss").and_then(Value::as_str) != Some(iss)
    {
        return Err("issuer");
    }
    let aud_ok = match claims.get("aud") {
        Some(Value::String(a)) => a == client_id,
        Some(Value::Array(a)) => a.iter().any(|x| x.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err("audience");
    }
    let exp = claims.get("exp").and_then(Value::as_i64).unwrap_or(0);
    if exp < Utc::now().timestamp() - 60 {
        return Err("expired");
    }
    let got = claims.get("nonce").and_then(Value::as_str).unwrap_or("");
    if !axiom_crypto::hash::constant_time_eq(got.as_bytes(), nonce.as_bytes()) {
        return Err("nonce");
    }
    Ok(())
}

/// What the provider says about when somebody signed in there. It was asked at `started` to let
/// them do it again, but the browser carried that question and could leave it out.
fn proof(claims: &Map<String, Value>, started: DateTime<Utc>) -> Result<Proof, ApiError> {
    let Some(at) = claims.get("auth_time").and_then(Value::as_f64) else {
        return Ok(Proof::Unknown);
    };
    // The clocks can differ a little.
    if at as i64 >= started.timestamp() - CLOCKS_DIFFER_SECONDS {
        return Ok(Proof::Now);
    }
    Err(ApiError::permission_denied(
        "The identity provider did not ask you to sign in again, so nobody knows whether it is \
         really you now. Try again.",
    ))
}

/// Finish an OIDC sign-in with the `code` and `state` the provider sent back.
pub async fn oidc_complete(
    ctx: &AppContext,
    session: &mut SessionData,
    provider_id: &str,
    code: &str,
    state: &str,
) -> Result<Outcome, ApiError> {
    let pending = session.get_object(OIDC_LOGIN_KEY);
    let field = |k: &str| {
        pending
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    if pending.is_empty() || field("provider") != provider_id {
        return Err(ApiError::bad_request(
            "No sign-in with this provider is in progress.",
        ));
    }
    let started = DateTime::parse_from_rfc3339(&field("started"))
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_default();
    if Utc::now() - started > Duration::minutes(OIDC_PENDING_MINUTES) {
        session.remove(OIDC_LOGIN_KEY);
        return Err(ApiError::bad_request(
            "The sign-in took too long. Start again.",
        ));
    }
    if !axiom_crypto::hash::constant_time_eq(field("state").as_bytes(), state.as_bytes()) {
        return Err(ApiError::auth_failed(
            "The sign-in answer does not match this session.",
        ));
    }
    let reauth = pending.get("reauth").and_then(Value::as_bool) == Some(true);
    let p = oidc_provider(ctx, provider_id)
        .ok_or_else(|| ApiError::bad_request("Unknown sign-in provider."))?;
    let meta = metadata(&p).await?;
    let token_url = meta["token_endpoint"]
        .as_str()
        .ok_or_else(|| provider_error("metadata", "no token_endpoint"))?;
    let form = [
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", field("redirect_uri")),
        ("code_verifier", field("verifier")),
    ];
    // client_secret_basic (RFC 6749, 2.3.1): both parts form-encoded before joining.
    let res = http()?
        .post(token_url)
        .basic_auth(
            urlencoding::encode(&p.client_id),
            Some(urlencoding::encode(&p.client_secret)),
        )
        .form(&form)
        .send()
        .await
        .map_err(|e| provider_error("token", e))?;
    if !res.status().is_success() {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        return Err(provider_error("token", format!("{status} {body}")));
    }
    let tokens: Value = res.json().await.map_err(|e| provider_error("token", e))?;
    let id_token = tokens["id_token"]
        .as_str()
        .ok_or_else(|| provider_error("token", "no id_token"))?;
    let mut claims = jwt_claims(id_token).ok_or_else(|| provider_error("token", "id_token"))?;
    check_id_token(
        &claims,
        meta["issuer"].as_str(),
        &p.client_id,
        &field("nonce"),
    )
    .map_err(|what| provider_error("id_token", what))?;
    let proof = if reauth {
        proof(&claims, started)?
    } else {
        Proof::NotAsked
    };
    // Claims missing from the ID token may come from the userinfo endpoint.
    if let (Some(url), Some(access)) = (
        meta["userinfo_endpoint"].as_str(),
        tokens["access_token"].as_str(),
    ) {
        match http()?.get(url).bearer_auth(access).send().await {
            Ok(r) if r.status().is_success() => {
                if let Ok(Value::Object(info)) = r.json::<Value>().await {
                    for (k, v) in info {
                        claims.entry(k).or_insert(v);
                    }
                }
            }
            Ok(r) => tracing::info!("OIDC userinfo answered {}", r.status()),
            Err(e) => tracing::info!("OIDC userinfo failed: {e}"),
        }
    }
    session.remove(OIDC_LOGIN_KEY);
    let identifier = claims
        .get(&p.identifier_claim)
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ApiError::auth_failed(format!(
                "The identity provider did not send the claim {}.",
                p.identifier_claim
            ))
        })?;
    let verified = is_verified(&claims).unwrap_or(!p.require_email_verified);
    if p.identifier_claim == "email" && !verified {
        record_refusal(ctx, &p.id, &identifier, "not_verified").await;
        return Err(ApiError::auth_failed(
            "The identity provider has not verified this email address.",
        ));
    }
    let Some(user) = crate::identities::find_user(ctx, &p.id, &identifier).await? else {
        record_refusal(ctx, &p.id, &identifier, "not_linked").await;
        return Err(ApiError::auth_failed(
            "No account is linked to this identity. Ask an administrator.",
        ));
    };
    if reauth && session.user_id().is_some_and(|id| id != user.id) {
        return Err(ApiError::auth_failed(
            "Confirm your identity with the account you are signed in with.",
        ));
    }
    crate::login::with_external_identity(ctx, session, user, &p.id, proof).await
}

/// Somebody signed in at the provider, but AXIOM does not let them in.
async fn record_refusal(ctx: &AppContext, provider: &str, identity: &str, reason: &str) {
    let identity: String = identity.chars().take(200).collect();
    audit::record(
        ctx,
        Event::SignInFailed,
        None,
        None,
        json!({"provider": provider, "identity": identity, "reason": reason}),
    )
    .await;
}

/// Whether the email address was verified. Some providers say it as a text, and `None` is for those
/// that do not say it.
fn is_verified(claims: &Map<String, Value>) -> Option<bool> {
    match claims.get("email_verified")? {
        Value::Null => None,
        Value::String(says) => Some(says.eq_ignore_ascii_case("true")),
        says => Some(*says == Value::Bool(true)),
    }
}

/// Sign in from the reverse proxy's header (`REMOTE_USER_AUTH_HEADER`).
pub async fn remote_user_login(
    ctx: &AppContext,
    session: &mut SessionData,
    header_value: Option<&str>,
) -> Result<Outcome, ApiError> {
    if !ctx.config.get_bool("REMOTE_USER_AUTH_ENABLED") {
        return Err(ApiError::permission_denied(
            "Sign-in through the reverse proxy is disabled.",
        ));
    }
    let name = header_value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ApiError::auth_failed("The reverse proxy did not identify a user."))?;
    let Some(user) = crate::identities::find_user(ctx, REMOTE_USER, name).await? else {
        record_refusal(ctx, REMOTE_USER, name, "not_linked").await;
        return Err(ApiError::auth_failed(
            "No account is linked to this identity.",
        ));
    };
    // The proxy says the same in every request, whoever sits there.
    let proof = Proof::Unknown;
    crate::login::with_external_identity(ctx, session, user, REMOTE_USER, proof).await
}

/// Name of the request header for the remote-user sign-in.
pub fn remote_user_header(ctx: &AppContext) -> String {
    ctx.config
        .get_str("REMOTE_USER_AUTH_HEADER")
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "Remote-User".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_token_checks() {
        let claims = json!({"iss": "https://idp", "aud": ["x", "client"], "exp": Utc::now().timestamp() + 60, "nonce": "n1"});
        let Value::Object(c) = claims else { panic!() };
        assert!(check_id_token(&c, Some("https://idp"), "client", "n1").is_ok());
        assert_eq!(
            check_id_token(&c, Some("https://other"), "client", "n1"),
            Err("issuer")
        );
        assert_eq!(check_id_token(&c, None, "nobody", "n1"), Err("audience"));
        assert_eq!(check_id_token(&c, None, "client", "n2"), Err("nonce"));
    }

    #[test]
    fn reads_jwt_payload() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"sub":"u-1"}"#);
        let claims = jwt_claims(&format!("e30.{payload}.sig")).unwrap();
        assert_eq!(claims["sub"], "u-1");
        assert!(jwt_claims("nodots").is_none());
    }
}
