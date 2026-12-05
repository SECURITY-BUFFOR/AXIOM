//! Projects (`/api/v1/pentestprojects/…`): list, create, settings, copy, delete, finishing,
//! design customisation, sections, findings, images and files, publish checks.

use axiom_core::checks;
use axiom_core::files::{self, FileKind, Owner};
use axiom_core::projects::{ProjectListQuery, ProjectService};
use axiom_core::reporting::ReportingService;
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use super::support::{
    created, file_response, links, no_content, object, paginated, parse_id, read_upload,
};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser, TextJson};
use crate::query::QueryParams;

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let query = ProjectListQuery {
        search: q.get("search").map(str::to_string),
        tags: q.all("tag"),
        readonly: q.get_bool("readonly"),
        ordering: q.get("ordering").map(str::to_string),
    };
    let page = ProjectService::list(
        &ctx,
        &auth.caller(),
        &query,
        q.page(),
        &links(&ctx, &headers),
    )
    .await?;
    Ok(paginated(&ctx, &headers, &uri, page))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let p = ProjectService::create(&ctx, &auth.caller(), &object(body)?).await?;
    Ok(created(
        ProjectService::json(&ctx, &p, &links(&ctx, &headers)).await?,
    ))
}

pub async fn tags(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        ProjectService::tags(&ctx, &auth.caller()).await?
    )))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = ProjectService::get_visible(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(
        ProjectService::json(&ctx, &p, &links(&ctx, &headers)).await?,
    ))
}

pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let p = ProjectService::update(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?).await?;
    Ok(Json(
        ProjectService::json(&ctx, &p, &links(&ctx, &headers)).await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    ProjectService::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}

pub async fn copy(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let p = ProjectService::copy(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?).await?;
    Ok(created(
        ProjectService::json(&ctx, &p, &links(&ctx, &headers)).await?,
    ))
}

pub async fn check(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        checks::check(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn readonly(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = ProjectService::get_visible(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(json!({"readonly": p.row.readonly})))
}

pub async fn set_readonly(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let readonly = match body.get("readonly") {
        Some(Value::Bool(b)) => *b,
        _ => return Err(ApiError::field("readonly", "Must be a valid boolean.").into()),
    };
    let p = ProjectService::set_readonly(&ctx, &auth.caller(), parse_id(&id)?, readonly).await?;
    Ok(Json(json!({"readonly": p.row.readonly})))
}

pub async fn customize_design(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = ProjectService::customize_design(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(Json(
        ProjectService::json(&ctx, &p, &links(&ctx, &headers)).await?,
    ))
}

// ---- sections ----

pub async fn section_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        ReportingService::sections(&ctx, &auth.caller(), parse_id(&id)?).await?
    )))
}

pub async fn section_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        ReportingService::section(&ctx, &auth.caller(), parse_id(&id)?, &key).await?,
    ))
}

pub async fn section_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, key)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        ReportingService::update_section(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            &key,
            &object(body)?,
        )
        .await?,
    ))
}

// ---- findings ----

pub async fn finding_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        ReportingService::findings(&ctx, &auth.caller(), parse_id(&id)?).await?
    )))
}

pub async fn finding_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    Ok(created(
        ReportingService::create_finding(&ctx, &auth.caller(), parse_id(&id)?, &object(body)?)
            .await?,
    ))
}

pub async fn finding_sort(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        ReportingService::order_findings(&ctx, &auth.caller(), parse_id(&id)?, &body).await?
    )))
}

pub async fn finding_from_template(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    Ok(created(
        ReportingService::finding_from_template(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn finding_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        ReportingService::finding(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&fid)?).await?,
    ))
}

pub async fn finding_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        ReportingService::update_finding(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&fid)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn finding_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    ReportingService::delete_finding(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&fid)?).await?;
    Ok(no_content())
}

// ---- images and files ----

async fn list_files(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    kind: FileKind,
) -> ApiResult<Json<Value>> {
    let p = ProjectService::get_visible(ctx, &auth.caller(), parse_id(id)?).await?;
    let list = files::list(ctx, Owner::project(p.id()), kind).await?;
    Ok(Json(json!(
        list.iter().map(|f| f.json()).collect::<Vec<_>>()
    )))
}

async fn upload_file(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    kind: Option<FileKind>,
    mp: Multipart,
) -> ApiResult<Response> {
    let caller = auth.caller();
    let p = ProjectService::get_writable(ctx, &caller, parse_id(id)?).await?;
    let (upload, _) = read_upload(mp).await?;
    let owner = Owner::project(p.id());
    let f = match kind {
        Some(k) => files::upload(ctx, owner, k, upload, Some(auth.user.id)).await?,
        None => files::upload_auto(ctx, owner, upload, Some(auth.user.id)).await?,
    };
    axiom_db::projects::touch(&ctx.db.pool, p.id()).await?;
    Ok(created(f.json()))
}

async fn file_by_name(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    kind: FileKind,
    name: &str,
) -> ApiResult<Response> {
    let p = ProjectService::get_visible(ctx, &auth.caller(), parse_id(id)?).await?;
    let f = files::get_by_name(ctx, Owner::project(p.id()), kind, name).await?;
    let data = files::content(ctx, &f).await?;
    Ok(file_response(&f, data))
}

async fn file_by_id(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    kind: FileKind,
    fid: &str,
) -> ApiResult<Response> {
    let p = ProjectService::get_visible(ctx, &auth.caller(), parse_id(id)?).await?;
    let f = files::get(ctx, Owner::project(p.id()), kind, parse_id(fid)?).await?;
    let data = files::content(ctx, &f).await?;
    Ok(file_response(&f, data))
}

async fn delete_file(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    kind: FileKind,
    fid: &str,
) -> ApiResult<Response> {
    let p = ProjectService::get_writable(ctx, &auth.caller(), parse_id(id)?).await?;
    files::delete(ctx, Owner::project(p.id()), kind, parse_id(fid)?).await?;
    Ok(no_content())
}

pub async fn image_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    list_files(&ctx, &auth, &id, FileKind::Image).await
}

pub async fn image_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    upload_file(&ctx, &auth, &id, Some(FileKind::Image), mp).await
}

pub async fn image_by_name(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    file_by_name(&ctx, &auth, &id, FileKind::Image, &name).await
}

pub async fn image_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    file_by_id(&ctx, &auth, &id, FileKind::Image, &fid).await
}

pub async fn image_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    delete_file(&ctx, &auth, &id, FileKind::Image, &fid).await
}

pub async fn file_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    list_files(&ctx, &auth, &id, FileKind::File).await
}

pub async fn file_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    upload_file(&ctx, &auth, &id, Some(FileKind::File), mp).await
}

pub async fn file_get_by_name(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    file_by_name(&ctx, &auth, &id, FileKind::File, &name).await
}

pub async fn file_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    file_by_id(&ctx, &auth, &id, FileKind::File, &fid).await
}

pub async fn file_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Response> {
    delete_file(&ctx, &auth, &id, FileKind::File, &fid).await
}

/// `…/upload/`: an image when the content is one, otherwise a file.
pub async fn upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    upload_file(&ctx, &auth, &id, None, mp).await
}
