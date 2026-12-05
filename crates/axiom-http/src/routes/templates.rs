//! Finding templates (`/api/v1/findingtemplates/…`): list, create, change, translations,
//! copy, delete, edit locks, field definition, template from a finding, images.

use axiom_core::AppContext;
use axiom_core::files::{self, FileKind, Owner};
use axiom_core::templates::TemplateService;
use axiom_db::templates::TemplateListFilter;
use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::{
    created, file_response, links, no_content, object, paginated, parse_id, read_upload,
};
use crate::error::ApiResult;
use crate::extract::{AuthUser, TextJson};
use crate::query::QueryParams;

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let filter = TemplateListFilter {
        search: q.get("search").map(str::to_string),
        language: q.all("language"),
        status: q.all("status"),
        risk_level: q.all("risk_level"),
        tags: q.all("tag"),
        ordering: q.get("ordering").map(str::to_string),
    };
    let page = TemplateService::list(&ctx, &auth.caller(), &filter, q.page()).await?;
    let l = links(&ctx, &headers);
    Ok(paginated(
        &ctx,
        &headers,
        &uri,
        page.map(|t| t.short_json(&l)),
    ))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    let t = TemplateService::create(&ctx, &auth.caller(), &object(body)?).await?;
    Ok(created(t.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn tags(State(ctx): State<AppContext>, _auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!(TemplateService::tags(&ctx).await?)))
}

pub async fn field_definition(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
) -> ApiResult<Json<Value>> {
    Ok(Json(TemplateService::field_definition_json(&ctx).await?))
}

pub async fn from_finding(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    let t = TemplateService::from_finding(&ctx, &auth.caller(), &object(body)?).await?;
    Ok(created(t.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    Ok(Json(t.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::update(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?).await?;
    Ok(Json(t.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    TemplateService::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}

pub async fn copy(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let t = TemplateService::copy(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(created(t.json(&ctx, &links(&ctx, &headers)).await?))
}

pub async fn lock(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (t, new) = TemplateService::lock(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(t.json(&ctx, &links(&ctx, &headers)).await?)).into_response())
}

pub async fn unlock(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::unlock(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(t.json(&ctx, &links(&ctx, &headers)).await?))
}

// ---- translations ----

pub async fn translation_list(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    Ok(Json(json!(
        t.translations
            .iter()
            .map(|x| t.translation_json(x))
            .collect::<Vec<_>>()
    )))
}

pub async fn translation_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    let v = TemplateService::add_translation(&ctx, &auth.caller(), parse_id(&id)?, &body).await?;
    Ok(created(v))
}

pub async fn translation_detail(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path((id, tid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        TemplateService::translation(&ctx, parse_id(&id)?, parse_id(&tid)?).await?,
    ))
}

pub async fn translation_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, tid)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        TemplateService::update_translation(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&tid)?,
            &body,
        )
        .await?,
    ))
}

pub async fn translation_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, tid)): Path<(String, String)>,
) -> ApiResult<Response> {
    TemplateService::delete_translation(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&tid)?)
        .await?;
    Ok(no_content())
}

// ---- images ----

pub async fn image_list(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    let list = files::list(&ctx, Owner::template(t.id()), FileKind::Image).await?;
    Ok(Json(json!(
        list.iter().map(|f| f.json()).collect::<Vec<_>>()
    )))
}

pub async fn image_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    let t = TemplateService::get_writable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let (upload, _) = read_upload(mp).await?;
    let f = files::upload(
        &ctx,
        Owner::template(t.id()),
        FileKind::Image,
        upload,
        Some(auth.user.id),
    )
    .await?;
    Ok(created(f.json()))
}

pub async fn image_by_name(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    let f = files::get_by_name(&ctx, Owner::template(t.id()), FileKind::Image, &name).await?;
    let data = files::content(&ctx, &f).await?;
    Ok(file_response(&f, data))
}

pub async fn image_detail(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    let f = files::get(
        &ctx,
        Owner::template(t.id()),
        FileKind::Image,
        parse_id(&fid)?,
    )
    .await?;
    let data = files::content(&ctx, &f).await?;
    Ok(file_response(&f, data))
}

pub async fn image_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let t = TemplateService::get_writable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    files::delete(
        &ctx,
        Owner::template(t.id()),
        FileKind::Image,
        parse_id(&fid)?,
    )
    .await?;
    Ok(no_content())
}
