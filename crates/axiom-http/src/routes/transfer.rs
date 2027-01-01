//! Archive export and import of designs, finding templates and projects (spec S09):
//! `POST …/{id}/export/`, `POST …/export/` (`{"ids": [...]}`), `POST …/import/` (multipart
//! `file`, optional `keep_ids`; designs also `scope`). Projects take `export_all` to include
//! notes, comments, fieldwork and every file.

use axiom_core::audit::{self, Event};
use axiom_core::designs::DesignService;
use axiom_core::import_export::{self, ImportOptions};
use axiom_core::projects::ProjectService;
use axiom_core::templates::TemplateService;
use axiom_core::users::GuestRule;
use axiom_core::{ApiError, AppContext};
use axum::body::Bytes;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::support::{created, links, object, parse_id, read_upload};
use crate::error::ApiResult;
use crate::extract::AuthUser;

/// Most objects one bulk export may name.
const MAX_BULK: usize = 1000;

/// The request body as an object (an empty body is an empty object).
fn options(body: &Bytes) -> Result<Map<String, Value>, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    let v: Value = serde_json::from_slice(body)
        .map_err(|e| ApiError::bad_request(format!("JSON parse error: {e}")))?;
    object(v)
}

fn export_all(opts: &Map<String, Value>) -> Result<bool, ApiError> {
    match opts.get("export_all") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(ApiError::field("export_all", "Must be a valid boolean.")),
    }
}

/// `ids` of a bulk export: a non-empty list of ids.
fn bulk_ids(opts: &Map<String, Value>) -> Result<Vec<Uuid>, ApiError> {
    let Some(Value::Array(list)) = opts.get("ids") else {
        return Err(ApiError::field("ids", "Expected a list of ids."));
    };
    if list.is_empty() {
        return Err(ApiError::field("ids", "Select at least one item."));
    }
    if list.len() > MAX_BULK {
        return Err(ApiError::field(
            "ids",
            format!("At most {MAX_BULK} items per export."),
        ));
    }
    let mut out: Vec<Uuid> = Vec::with_capacity(list.len());
    for v in list {
        let id = v
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| ApiError::field("ids", "Not a valid id."))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// A file name for the archive (ASCII letters, digits, `-`, `_`).
fn file_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    let out: String = out.chars().take(80).collect();
    if out.is_empty() {
        "export.tar.gz".into()
    } else {
        format!("{out}.tar.gz")
    }
}

fn archive_response(data: Vec<u8>, name: &str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", file_name(name)),
            ),
        ],
        data,
    )
        .into_response()
}

/// Logs an export or import with the ids of the objects involved.
async fn log_transfer(ctx: &AppContext, auth: &AuthUser, event: Event, ids: &[Uuid], extra: Value) {
    let mut details = json!({"ids": ids, "count": ids.len()});
    if let (Value::Object(d), Value::Object(e)) = (&mut details, extra) {
        d.extend(e);
    }
    audit::record(ctx, event, Some(&auth.user), None, details).await;
}

fn import_options(fields: &std::collections::HashMap<String, String>) -> ImportOptions {
    ImportOptions {
        keep_ids: fields
            .get("keep_ids")
            .and_then(|v| axiom_config::settings::parse_bool(v))
            .unwrap_or(false),
        ..Default::default()
    }
}

// ---- designs ----

pub async fn design_export_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let caller = auth.caller();
    let d = axiom_core::designs::DesignService::get_readable(&ctx, &caller, id).await?;
    let data = import_export::designs::export(&ctx, &caller, &[id]).await?;
    log_transfer(&ctx, &auth, Event::DesignsExported, &[id], json!({})).await;
    Ok(archive_response(data, &d.row.name))
}

pub async fn design_export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    body: Bytes,
) -> ApiResult<Response> {
    let ids = bulk_ids(&options(&body)?)?;
    let data = import_export::designs::export(&ctx, &auth.caller(), &ids).await?;
    log_transfer(&ctx, &auth, Event::DesignsExported, &ids, json!({})).await;
    Ok(archive_response(data, "designs"))
}

pub async fn design_import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    mp: Multipart,
) -> ApiResult<Response> {
    let caller = auth.caller();
    DesignService::check_scope(&ctx, &caller, "private")?;
    let (upload, fields) = read_upload(mp).await?;
    let designs = import_export::designs::import(
        &ctx,
        &caller,
        upload.data,
        fields.get("scope").map(String::as_str),
        &import_options(&fields),
    )
    .await?;
    let ids: Vec<Uuid> = designs.iter().map(|d| d.id()).collect();
    log_transfer(&ctx, &auth, Event::DesignsImported, &ids, json!({})).await;
    let l = links(&ctx, &headers);
    let mut out = Vec::with_capacity(designs.len());
    for d in &designs {
        out.push(d.json(&ctx, &l).await?);
    }
    Ok(created(json!(out)))
}

// ---- templates ----

pub async fn template_export_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let t = axiom_core::templates::TemplateService::load(&ctx, id).await?;
    let title = t
        .main()
        .and_then(|m| m.data.get("title").and_then(Value::as_str))
        .unwrap_or("template")
        .to_string();
    let data = import_export::templates::export(&ctx, &[id]).await?;
    log_transfer(&ctx, &auth, Event::TemplatesExported, &[id], json!({})).await;
    Ok(archive_response(data, &title))
}

pub async fn template_export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    body: Bytes,
) -> ApiResult<Response> {
    let ids = bulk_ids(&options(&body)?)?;
    let data = import_export::templates::export(&ctx, &ids).await?;
    log_transfer(&ctx, &auth, Event::TemplatesExported, &ids, json!({})).await;
    Ok(archive_response(data, "templates"))
}

pub async fn template_import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    mp: Multipart,
) -> ApiResult<Response> {
    TemplateService::require_editor(&auth.caller())?;
    let (upload, fields) = read_upload(mp).await?;
    let templates = import_export::templates::import(
        &ctx,
        &auth.caller(),
        upload.data,
        &import_options(&fields),
    )
    .await?;
    let ids: Vec<Uuid> = templates.iter().map(|t| t.id()).collect();
    log_transfer(&ctx, &auth, Event::TemplatesImported, &ids, json!({})).await;
    let l = links(&ctx, &headers);
    let mut out = Vec::with_capacity(templates.len());
    for t in &templates {
        out.push(t.json(&ctx, &l).await?);
    }
    Ok(created(json!(out)))
}

// ---- projects ----

pub async fn project_export_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let all = export_all(&options(&body)?)?;
    let caller = auth.caller();
    let p = ProjectService::get_visible(&ctx, &caller, id).await?;
    let data = import_export::projects::export(&ctx, &caller, &[id], all).await?;
    let extra = json!({"export_all": all});
    log_transfer(&ctx, &auth, Event::ProjectsExported, &[id], extra).await;
    Ok(archive_response(data, &p.name))
}

pub async fn project_export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    body: Bytes,
) -> ApiResult<Response> {
    let opts = options(&body)?;
    let ids = bulk_ids(&opts)?;
    let all = export_all(&opts)?;
    let data = import_export::projects::export(&ctx, &auth.caller(), &ids, all).await?;
    let extra = json!({"export_all": all});
    log_transfer(&ctx, &auth, Event::ProjectsExported, &ids, extra).await;
    Ok(archive_response(data, "projects"))
}

pub async fn project_import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    headers: HeaderMap,
    mp: Multipart,
) -> ApiResult<Response> {
    auth.caller()
        .require_guest_rule(&ctx, GuestRule::ImportProjects)?;
    let (upload, fields) = read_upload(mp).await?;
    let projects = import_export::projects::import(
        &ctx,
        &auth.caller(),
        upload.data,
        &import_options(&fields),
    )
    .await?;
    let ids: Vec<Uuid> = projects.iter().map(|p| p.id()).collect();
    log_transfer(&ctx, &auth, Event::ProjectsImported, &ids, json!({})).await;
    let l = links(&ctx, &headers);
    let mut out = Vec::with_capacity(projects.len());
    for p in &projects {
        out.push(ProjectService::json(&ctx, p, &l).await?);
    }
    Ok(created(json!(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names_are_plain() {
        assert_eq!(file_name("ACME Web Test 2025"), "ACME-Web-Test-2025.tar.gz");
        assert_eq!(file_name("\"; rm -rf /"), "rm-rf.tar.gz");
        assert_eq!(file_name("Ü"), "export.tar.gz");
    }
}
