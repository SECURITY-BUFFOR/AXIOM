//! Designs (`/api/v1/projecttypes/…`): list, create, change, copy, delete, edit locks,
//! predefined fields and assets.

use axiom_core::AppContext;
use axiom_core::designs::{DesignListQuery, DesignService};
use axiom_core::files::{self, FileKind, Owner};
use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::{
    created, file_response, links, no_content, object, paginated, parse_id, read_upload,
};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let query = DesignListQuery {
        scopes: q.all("scope"),
        search: q.get("search").map(str::to_string),
        status: q.all("status"),
        language: q.all("language"),
        tags: q.all("tag"),
        ordering: q.get("ordering").map(str::to_string),
    };
    let page = DesignService::list(&ctx, &auth.caller(), &query, q.page()).await?;
    let l = links(&ctx, &headers);
    Ok(paginated(
        &ctx,
        &headers,
        &uri,
        page.map(|d| d.short_json(&l)),
    ))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let d = DesignService::create(&ctx, &auth.caller(), &object(body)?).await?;
    Ok(created(d.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn tags(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        DesignService::tags(&ctx, &auth.caller()).await?
    )))
}

pub async fn predefined_finding_fields(_auth: AuthUser) -> Json<Value> {
    Json(DesignService::predefined_finding_fields())
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(d.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::update(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?).await?;
    Ok(Json(d.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    DesignService::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}

pub async fn copy(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let input = object(body)?;
    let d = DesignService::copy(&ctx, &auth.caller(), parse_id(&id)?, &input).await?;
    Ok(created(d.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn lock(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (d, new) = DesignService::lock(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(d.json(&ctx, &links(&ctx, &headers)).await?)).into_response())
}

pub async fn unlock(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::unlock(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(d.json(&ctx, &links(&ctx, &headers)).await?))
}

// ---- assets ----

pub async fn asset_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let list = files::list(&ctx, Owner::design(d.id()), FileKind::Asset).await?;
    Ok(Json(json!(
        list.iter().map(|f| f.json()).collect::<Vec<_>>()
    )))
}

pub async fn asset_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    let d = DesignService::get_writable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let (upload, _) = read_upload(mp).await?;
    let f = files::upload(
        &ctx,
        Owner::design(d.id()),
        FileKind::Asset,
        upload,
        Some(auth.user.id),
    )
    .await?;
    Ok(created(f.json()))
}

pub async fn asset_by_name(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let f = files::get_by_name(&ctx, Owner::design(d.id()), FileKind::Asset, &name).await?;
    let data = files::content(&ctx, &f).await?;
    Ok(file_response(&f, data))
}

pub async fn asset_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let f = files::get(
        &ctx,
        Owner::design(d.id()),
        FileKind::Asset,
        parse_id(&fid)?,
    )
    .await?;
    let data = files::content(&ctx, &f).await?;
    Ok(file_response(&f, data))
}

pub async fn asset_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let d = DesignService::get_writable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    files::delete(
        &ctx,
        Owner::design(d.id()),
        FileKind::Asset,
        parse_id(&fid)?,
    )
    .await?;
    Ok(no_content())
}
