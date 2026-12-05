//! Admin notices (`/api/v1/utils/notifications/custom/…`), superusers in admin mode only.

use axiom_core::{AppContext, notices};
use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{Value, json};

use super::support::{created, no_content, object, parse_id};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};

pub async fn list(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!(notices::list(&ctx, &auth.caller()).await?)))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    Ok(created(
        notices::create(&ctx, &auth.caller(), &object(body)?).await?,
    ))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        notices::get(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        notices::update(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?).await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    notices::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}
