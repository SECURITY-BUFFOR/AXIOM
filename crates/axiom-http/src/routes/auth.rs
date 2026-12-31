//! Sign-in, sign-out, single sign-on and password reset (`/api/v1/auth/…`).

use axiom_core::{ApiError, AppContext, login, reset, sso};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use super::support::{optional_str, required_str};
use crate::error::ApiResult;
use crate::extract::{ApiJson, ClientAddr, OptionalAuthUser};
use crate::query::QueryParams;
use crate::session::Session;

pub async fn login(
    State(ctx): State<AppContext>,
    session: Session,
    ClientAddr(client): ClientAddr,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let username = required_str(&body, "username")?;
    let password = required_str(&body, "password")?;
    let mut s = session.0.lock().await;
    let outcome = login::with_password(&ctx, &mut s, &username, &password, &client).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn login_code(
    State(ctx): State<AppContext>,
    session: Session,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let id = required_str(&body, "id")?;
    let id = uuid::Uuid::parse_str(&id)
        .map_err(|_| ApiError::field("id", "Choose one of your second factors."))?;
    let code = required_str(&body, "code")?;
    let mut s = session.0.lock().await;
    let outcome = login::with_code(&ctx, &mut s, id, &code).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn login_change_password(
    State(ctx): State<AppContext>,
    session: Session,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let password = required_str(&body, "password")?;
    let mut s = session.0.lock().await;
    let outcome = login::with_new_password(&ctx, &mut s, &password).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn login_fido2_begin(
    State(ctx): State<AppContext>,
    session: Session,
) -> ApiResult<Json<Value>> {
    let mut s = session.0.lock().await;
    Ok(Json(login::fido2_begin(&ctx, &mut s).await?))
}

pub async fn login_fido2_complete(
    State(ctx): State<AppContext>,
    session: Session,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let mut s = session.0.lock().await;
    let outcome = login::fido2_complete(&ctx, &mut s, body).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn login_remoteuser(
    State(ctx): State<AppContext>,
    session: Session,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let header = sso::remote_user_header(&ctx);
    let value = headers.get(header.as_str()).and_then(|v| v.to_str().ok());
    let mut s = session.0.lock().await;
    let outcome = sso::remote_user_login(&ctx, &mut s, value).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn login_oidc_begin(
    State(ctx): State<AppContext>,
    session: Session,
    Path(provider): Path<String>,
    headers: HeaderMap,
    q: QueryParams,
) -> ApiResult<Response> {
    // From a link on another website, the browser leaves the session out. A new one would take its
    // place and sign them out. The web interface knows whether they still have to sign in.
    let from = headers.get("sec-fetch-site");
    if from.is_some_and(|from| from == "cross-site") {
        return Ok(Redirect::to("/").into_response());
    }
    let base = crate::query::base_url(&ctx, &headers);
    let reauth = q.get_bool("reauth").unwrap_or(false);
    let mut s = session.0.lock().await;
    let location = sso::oidc_begin(&ctx, &mut s, &provider, &base, reauth).await?;
    Ok(Redirect::to(&location).into_response())
}

pub async fn login_oidc_complete(
    State(ctx): State<AppContext>,
    session: Session,
    Path(provider): Path<String>,
    q: QueryParams,
) -> ApiResult<Json<Value>> {
    if let Some(err) = q.get("error") {
        let detail = q.get("error_description").unwrap_or(err);
        return Err(ApiError::auth_failed(format!(
            "The identity provider refused the sign-in: {detail}"
        ))
        .into());
    }
    let code = q
        .get("code")
        .ok_or_else(|| ApiError::field("code", "This field is required."))?
        .to_string();
    let state = q.get("state").unwrap_or("").to_string();
    let mut s = session.0.lock().await;
    let outcome = sso::oidc_complete(&ctx, &mut s, &provider, &code, &state).await?;
    Ok(Json(outcome.to_json()))
}

pub async fn logout(
    State(ctx): State<AppContext>,
    session: Session,
    OptionalAuthUser(auth): OptionalAuthUser,
) -> Response {
    let mut s = session.0.lock().await;
    login::logout(&ctx, &mut s, auth.as_ref().map(|a| &a.user)).await;
    super::support::no_content()
}

pub async fn forgot_password(
    State(ctx): State<AppContext>,
    ClientAddr(client): ClientAddr,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let email = required_str(&body, "email")?;
    reset::request(&ctx, &email, &client).await?;
    Ok(Json(json!({})))
}

pub async fn forgot_password_check(
    State(ctx): State<AppContext>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let user = optional_str(&body, "user")?.unwrap_or_default();
    let token = optional_str(&body, "token")?.unwrap_or_default();
    let account = reset::check(&ctx, &user, &token).await?;
    Ok(Json(reset::account_json(&account)))
}

pub async fn forgot_password_reset(
    State(ctx): State<AppContext>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let user = optional_str(&body, "user")?.unwrap_or_default();
    let token = optional_str(&body, "token")?.unwrap_or_default();
    let password = required_str(&body, "password")?;
    reset::reset(&ctx, &user, &token, &password).await?;
    Ok(Json(json!({})))
}
