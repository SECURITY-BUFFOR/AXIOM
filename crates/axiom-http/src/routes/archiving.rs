//! Archiving (`/api/v1/pentestprojects/{id}/archive[-check]/`) and archived projects
//! (`/api/v1/archivedprojects/…`): key parts and restoring.

use axiom_core::{AppContext, archiving};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use super::support::{created, paginated, parse_id, required_str};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

pub async fn check(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        archiving::check(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn archive(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    Ok(created(
        archiving::archive(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let page = archiving::list(&ctx, &auth.caller(), q.get("search"), q.page()).await?;
    Ok(paginated(&ctx, &headers, &uri, page))
}

pub async fn tags(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!(archiving::tags(&ctx, &auth.caller()).await?)))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        archiving::get(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn key_parts(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        archiving::key_parts(&ctx, &auth.caller(), parse_id(&id)?).await?
    )))
}

pub async fn key_part(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, kid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        archiving::key_part(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&kid)?).await?,
    ))
}

pub async fn encrypted_data(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, kid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        archiving::encrypted_data(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&kid)?).await?
    )))
}

/// `POST {data}`: the decrypted key part text.
pub async fn decrypt(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, kid)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let data = required_str(&body, "data")?;
    Ok(Json(
        archiving::release(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&kid)?, &data).await?,
    ))
}
