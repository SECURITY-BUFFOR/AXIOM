//! User groups (`/api/v1/usergroups/…`).

use axiom_core::AppContext;
use axiom_core::groups::{GroupInput, GroupService};
use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{Value, json};

use super::support::{created, no_content, parse_id};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

fn input(body: Value) -> Result<GroupInput, axiom_core::ApiError> {
    serde_json::from_value(body)
        .map_err(|e| axiom_core::ApiError::validation(format!("Invalid group: {e}")))
}

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        GroupService::list(&ctx, &auth.caller(), q.get("search")).await?
    )))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    Ok(created(
        GroupService::create(&ctx, &auth.caller(), input(body)?).await?,
    ))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        GroupService::get(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

/// `PUT`/`PATCH {name?, description?, members?}`: only the given keys change.
pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        GroupService::update(&ctx, &auth.caller(), parse_id(&id)?, input(body)?).await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    GroupService::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}
