//! History: timelines (`…/history-timeline/`) and point-in-time views (`…/history/{date}/…`)
//! of projects, sections, findings, project notes, designs and templates.

use axiom_core::designs::DesignService;
use axiom_core::files::{self, FileKind, Owner};
use axiom_core::history::{self, HistoryObject};
use axiom_core::projects::{Project, ProjectService};
use axiom_core::reporting::ReportingService;
use axiom_core::templates::TemplateService;
use axiom_core::{ApiError, AppContext};
use axiom_db::history::{ObjectKey, Timeline};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::support::{file_response, paginated, parse_id};
use crate::error::ApiResult;
use crate::extract::AuthUser;
use crate::query::QueryParams;

async fn project(ctx: &AppContext, auth: &AuthUser, id: &str) -> Result<Project, ApiError> {
    ProjectService::get_visible(ctx, &auth.caller(), parse_id(id)?).await
}

async fn timeline_response(
    ctx: &AppContext,
    headers: &HeaderMap,
    uri: &Uri,
    q: &QueryParams,
    which: Timeline<'_>,
) -> ApiResult<Json<Value>> {
    let page = history::timeline(ctx, which, q.page()).await?;
    Ok(paginated(ctx, headers, uri, page))
}

fn key<'a>(model: HistoryObject, object_id: &'a str, project_id: Option<Uuid>) -> ObjectKey<'a> {
    ObjectKey {
        model: model.as_str(),
        object_id,
        project_id,
    }
}

// ---- timelines ----

pub async fn project_timeline(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Project(p.id())).await
}

pub async fn finding_timeline(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path((id, fid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let fid = parse_id(&fid)?.to_string();
    let k = key(HistoryObject::Finding, &fid, Some(p.id()));
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

pub async fn section_timeline(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path((id, sid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let k = key(HistoryObject::Section, &sid, Some(p.id()));
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

pub async fn note_timeline(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let nid = parse_id(&nid)?.to_string();
    let k = key(HistoryObject::ProjectNote, &nid, Some(p.id()));
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

pub async fn design_timeline(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let did = d.id().to_string();
    let k = key(HistoryObject::Design, &did, d.row.project_id);
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

pub async fn template_timeline(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    let tid = t.id().to_string();
    let k = key(HistoryObject::Template, &tid, None);
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

pub async fn translation_timeline(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    headers: HeaderMap,
    uri: Uri,
    q: QueryParams,
    Path((id, tid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    let tid = parse_id(&tid)?;
    let of = axiom_db::templates::of_translation(&ctx.db.pool, tid)
        .await
        .map_err(ApiError::from)?;
    let tid = tid.to_string();
    let k = key(HistoryObject::TemplateTranslation, &tid, None);
    // Nobody knows the template of a deleted translation, but it keeps its history.
    let known = match of {
        Some(template) => template == t.id(),
        None => axiom_db::history::latest(&ctx.db.pool, k)
            .await
            .map_err(ApiError::from)?
            .is_some(),
    };
    if !known {
        return Err(ApiError::not_found().into());
    }
    timeline_response(&ctx, &headers, &uri, &q, Timeline::Object(k)).await
}

// ---- point-in-time views ----

fn date(s: &str) -> Result<DateTime<Utc>, ApiError> {
    history::parse_date(s)
}

pub async fn project_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let at = date(&at)?;
    let current = ReportingService::sections(&ctx, &auth.caller(), p.id()).await?;
    Ok(Json(
        history::project_as_of(&ctx, p.id(), at, current).await?,
    ))
}

pub async fn finding_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, fid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let fid = parse_id(&fid)?.to_string();
    let k = key(HistoryObject::Finding, &fid, Some(p.id()));
    Ok(Json(history::snapshot_as_of(&ctx, k, date(&at)?).await?))
}

pub async fn section_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, sid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let p = project(&ctx, &auth, &id).await?;
    let at = date(&at)?;
    // The project must have existed then; a section never changed since is shown as it is.
    let pid = p.id().to_string();
    history::snapshot_as_of(&ctx, key(HistoryObject::Project, &pid, Some(p.id())), at).await?;
    let current = ReportingService::section(&ctx, &auth.caller(), p.id(), &sid)
        .await
        .ok();
    let k = key(HistoryObject::Section, &sid, Some(p.id()));
    history::snapshot_or_current(&ctx, k, at, || current)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found().into())
}

async fn note_snapshot(
    ctx: &AppContext,
    auth: &AuthUser,
    id: &str,
    at: &str,
    nid: &str,
) -> Result<Value, ApiError> {
    let p = project(ctx, auth, id).await?;
    let nid = parse_id(nid)?.to_string();
    let k = key(HistoryObject::ProjectNote, &nid, Some(p.id()));
    history::snapshot_as_of(ctx, k, date(at)?).await
}

pub async fn note_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, nid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let mut v = note_snapshot(&ctx, &auth, &id, &at, &nid).await?;
    if let Some(m) = v.as_object_mut() {
        m.remove("excalidraw_data");
    }
    Ok(Json(v))
}

pub async fn note_drawing_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, nid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let v = note_snapshot(&ctx, &auth, &id, &at, &nid).await?;
    match v.get("excalidraw_data") {
        Some(d) if d.is_object() => Ok(Json(d.clone())),
        _ => Err(ApiError::not_found().into()),
    }
}

/// A stored file by name that existed at `at`.
async fn file_as_of(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    name: &str,
    at: &str,
) -> ApiResult<Response> {
    let at = date(at)?;
    let f = files::get_by_name(ctx, owner, kind, name).await?;
    if f.row.created > at {
        return Err(ApiError::not_found().into());
    }
    let data = files::content(ctx, &f).await?;
    Ok(file_response(&f, data))
}

pub async fn project_image_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, name)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let p = project(&ctx, &auth, &id).await?;
    file_as_of(&ctx, Owner::project(p.id()), FileKind::Image, &name, &at).await
}

pub async fn project_file_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, name)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let p = project(&ctx, &auth, &id).await?;
    file_as_of(&ctx, Owner::project(p.id()), FileKind::File, &name, &at).await
}

pub async fn design_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    let did = d.id().to_string();
    let k = key(HistoryObject::Design, &did, d.row.project_id);
    Ok(Json(history::snapshot_as_of(&ctx, k, date(&at)?).await?))
}

pub async fn design_asset_as_of(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, at, name)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let d = DesignService::get_readable(&ctx, &auth.caller(), parse_id(&id)?).await?;
    file_as_of(&ctx, Owner::design(d.id()), FileKind::Asset, &name, &at).await
}

pub async fn template_as_of(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path((id, at)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let id = parse_id(&id)?;
    let tid = id.to_string();
    let k = key(HistoryObject::Template, &tid, None);
    Ok(Json(history::snapshot_as_of(&ctx, k, date(&at)?).await?))
}

pub async fn template_image_as_of(
    State(ctx): State<AppContext>,
    _auth: AuthUser,
    Path((id, at, name)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let t = TemplateService::load(&ctx, parse_id(&id)?).await?;
    file_as_of(&ctx, Owner::template(t.id()), FileKind::Image, &name, &at).await
}
