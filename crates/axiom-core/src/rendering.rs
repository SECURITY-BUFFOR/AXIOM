//! Report rendering for designs and projects (spec S05) and publishing (S10): design preview,
//! project preview and PDF generation, markdown fields as HTML, render errors for the publish
//! check (S08), and markdown-only documents such as the notes PDF export.
//!
//! The render engine itself is `axiom_render`; this module loads the inputs (design, report
//! data, members, files) and the resources from storage.

use std::collections::HashMap;
use std::sync::Arc;

use axiom_config::Settings;
use axiom_fields::{DesignFields, Field, FieldType};
use axiom_render::data::{Pentester, RawFinding, ReportInput};
pub use axiom_render::markdown_export::MarkdownPart;
use axiom_render::markdown_export::markdown_job;
use axiom_render::message;
use axiom_render::{HostConfig, Job, Message, PdfOptions, PdfResult, Resources, pdf_file_name};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::checks::{CheckMessage, Level as CheckLevel, Location};
use crate::designs::{Design, DesignService};
use crate::files::{self, FileKind, Owner};
use crate::projects::{Project, ProjectService};
use crate::reporting::ReportingService;
use crate::users::User;
use crate::{ApiError, AppContext};

/// Host settings from the static settings.
pub fn host_config(settings: &Settings) -> HostConfig {
    HostConfig {
        chromium_executable: settings.chromium_executable.clone().into(),
        script_path: settings.pdf_render_script_path.clone(),
        sidecar_url: settings
            .pdf_sidecar_url
            .clone()
            .filter(|u| !u.trim().is_empty()),
        time_limit: settings.pdf_rendering_time_limit,
        concurrency: settings.pdf_render_concurrency.max(1),
    }
}

/// A generated PDF ready for download.
#[derive(Clone, Debug)]
pub struct GeneratedPdf {
    pub data: Vec<u8>,
    pub filename: String,
    /// Messages of the render (warnings; errors only for lenient renders).
    pub messages: Vec<Message>,
}

/// User object for templates (S05).
pub fn user_object(u: &User) -> Value {
    axiom_render::data::user_object(
        &u.id.to_string(),
        &u.username,
        &u.name(),
        u.title_before.as_deref(),
        u.first_name.as_deref(),
        u.middle_name.as_deref(),
        u.last_name.as_deref(),
        u.title_after.as_deref(),
        u.email.as_deref(),
        u.phone.as_deref(),
        u.mobile.as_deref(),
    )
}

/// Adds the stored files of `owner` as lazily loaded resources.
async fn add_owner_files(
    ctx: &AppContext,
    res: &mut Resources,
    owner: Owner,
    kinds: &[FileKind],
) -> Result<(), ApiError> {
    for kind in kinds {
        for file in files::list(ctx, owner, *kind).await? {
            let path = format!("{}{}", kind.resource_prefix(), file.name);
            let tag = format!("{}:{}", file.row.id, file.row.storage_key);
            let ctx2 = ctx.clone();
            let file = Arc::new(file);
            res.add_lazy(
                &path,
                &tag,
                Arc::new(move || {
                    let (ctx, file) = (ctx2.clone(), file.clone());
                    Box::pin(
                        async move { files::content(&ctx, &file).await.map_err(|e| e.message()) },
                    )
                }),
            );
        }
    }
    Ok(())
}

async fn design_resources(
    ctx: &AppContext,
    design_id: Uuid,
    project_id: Option<Uuid>,
) -> Result<Arc<Resources>, ApiError> {
    let mut res = Resources::new();
    add_owner_files(ctx, &mut res, Owner::design(design_id), &[FileKind::Asset]).await?;
    if let Some(pid) = project_id {
        add_owner_files(
            ctx,
            &mut res,
            Owner::project(pid),
            &[FileKind::Image, FileKind::File],
        )
        .await?;
    }
    Ok(Arc::new(res))
}

/// Completes the places the render runtime gives: the design gets its id and name, a field of the
/// report its section. Findings are complete already.
fn locate_messages(messages: &mut [Message], design: &Design) {
    let sections = design.fields().report_sections;
    for m in messages {
        let Some(Value::Object(loc)) = &mut m.location else {
            continue;
        };
        match loc.get("type").and_then(Value::as_str) {
            Some("design") => {
                loc.insert("id".into(), json!(design.id()));
                loc.insert("name".into(), json!(design.row.name));
            }
            Some("report") => {
                let path = loc.get("path").and_then(Value::as_str).unwrap_or_default();
                let field = path.split(['.', '[']).next().unwrap_or_default();
                let section = sections
                    .iter()
                    .find(|s| s.fields.iter().any(|f| f.id == field));
                if let Some(s) = section {
                    loc.insert("type".into(), json!("section"));
                    loc.insert("id".into(), json!(s.id));
                    loc.insert("name".into(), json!(s.label));
                }
            }
            _ => {}
        }
    }
}

fn template_of(design: &Design, overrides: &Map<String, Value>, key: &str) -> String {
    match overrides.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => design.body_str(key),
    }
}

fn accessible(ctx: &AppContext) -> bool {
    ctx.config.get_bool("GENERATE_ACCESSIBLE_PDFS")
}

/// User ids anywhere in the data (candidates for `user` fields).
fn uuid_strings(values: &[&Map<String, Value>]) -> Vec<Uuid> {
    let mut strings = Vec::new();
    for m in values {
        for v in m.values() {
            files::strings_of(v, &mut strings);
        }
    }
    strings
        .iter()
        .filter(|s| s.len() == 36)
        .filter_map(|s| Uuid::parse_str(s).ok())
        .collect()
}

/// The render job of a project and its resources.
pub async fn project_job(
    ctx: &AppContext,
    p: &Project,
) -> Result<(Job, Arc<Resources>, Design), ApiError> {
    let design = DesignService::load(ctx, p.row.design_id).await?;
    let fields = design.fields();
    let data = project_data(ctx, p, &fields).await?;
    let job = Job {
        template: design.body_str("report_template"),
        styles: Some(design.body_str("report_styles")),
        data,
        language: Some(p.row.language.clone()),
    };
    let res = design_resources(ctx, design.id(), Some(p.id())).await?;
    Ok((job, res, design))
}

/// The data object of a project (S05).
pub async fn project_data(
    ctx: &AppContext,
    p: &Project,
    fields: &DesignFields,
) -> Result<Value, ApiError> {
    let sections = ReportingService::load_sections(ctx, p.id()).await?;
    let report = ReportingService::report_data(p, &sections);
    let findings = ReportingService::load_findings(ctx, p.id()).await?;
    let members = ProjectService::members(ctx, &[p.id()])
        .await?
        .remove(&p.id())
        .unwrap_or_default();
    let mut ids: Vec<Uuid> = uuid_strings(
        &std::iter::once(&report)
            .chain(findings.iter().map(|f| &f.data))
            .collect::<Vec<_>>(),
    );
    ids.retain(|id| !members.iter().any(|m| m.user.id == *id));
    let mut users: HashMap<String, Value> = ProjectService::load_users(ctx, &ids)
        .await?
        .values()
        .map(|u| (u.id.to_string(), user_object(u)))
        .collect();
    for m in &members {
        users.insert(m.user.id.to_string(), user_object(&m.user));
    }
    let input = ReportInput {
        design: fields,
        report: &report,
        findings: findings
            .into_iter()
            .map(|f| RawFinding {
                id: f.row.id.to_string(),
                created: f.row.created.to_rfc3339(),
                order: i64::from(f.row.position),
                data: f.data,
            })
            .collect(),
        pentesters: members
            .iter()
            .map(|m| Pentester {
                user: user_object(&m.user),
                roles: m.roles.clone(),
            })
            .collect(),
        users: &users,
        id: p.id().to_string(),
        created: p.row.created.to_rfc3339(),
        language: p.row.language.clone(),
        tags: p.row.tags.clone(),
        manual_order: p.row.override_finding_order,
    };
    Ok(axiom_render::data::build(input))
}

fn preview_json(result: &PdfResult, fallback_name: &str) -> Value {
    let mut v = result.preview_json();
    v["filename"] = json!(pdf_file_name(result.filename.as_deref(), fallback_name));
    v
}

/// `POST /projecttypes/{id}/preview/`: renders the design with its preview data. The body
/// may carry unsaved `report_template`, `report_styles`, `report_preview_data` and field
/// definitions, which replace the stored ones for this render.
pub async fn design_preview(
    ctx: &AppContext,
    caller: &Caller,
    design_id: Uuid,
    overrides: &Map<String, Value>,
) -> Result<Value, ApiError> {
    let design = DesignService::get_readable(ctx, caller, design_id).await?;
    let mut body = design.body.clone();
    for key in [
        "report_sections",
        "report_fields",
        "finding_fields",
        "finding_field_order",
        "finding_ordering",
        "finding_grouping",
    ] {
        if let Some(v) = overrides.get(key) {
            body.insert(key.into(), v.clone());
        }
    }
    let fields =
        DesignFields::from_design_json(&Value::Object(body)).unwrap_or_else(|_| design.fields());
    let preview = match overrides.get("report_preview_data") {
        Some(Value::Object(m)) => m.clone(),
        _ => design
            .body
            .get("report_preview_data")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    };
    let report = preview
        .get("report")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let findings = preview
        .get("findings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // Preview users: `pentesters` of the preview data (user objects, optional `roles`).
    let preview_people: Vec<Value> = preview
        .get("pentesters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let users: HashMap<String, Value> = preview_people
        .iter()
        .filter_map(|u| Some((u.get("id")?.as_str()?.to_string(), u.clone())))
        .collect();
    let pentesters = preview_people
        .iter()
        .map(|u| Pentester {
            roles: u
                .get("roles")
                .and_then(Value::as_array)
                .map(|r| {
                    r.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            user: {
                let mut u = u.clone();
                if let Value::Object(m) = &mut u {
                    m.remove("roles");
                }
                u
            },
        })
        .collect();
    let tags = report
        .get("tags")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let data = axiom_render::data::build(ReportInput {
        design: &fields,
        report: &report,
        findings: axiom_render::data::preview_findings(&findings),
        pentesters,
        users: &users,
        id: design.id().to_string(),
        created: design.row.created.to_rfc3339(),
        language: design.row.language.clone(),
        tags,
        manual_order: false,
    });
    let job = Job {
        template: template_of(&design, overrides, "report_template"),
        styles: Some(template_of(&design, overrides, "report_styles")),
        data,
        language: Some(design.row.language.clone()),
    };
    let res = design_resources(ctx, design.id(), None).await?;
    let mut result = ctx
        .render
        .render_pdf(
            &job,
            res,
            &PdfOptions {
                password: None,
                accessible: accessible(ctx),
            },
        )
        .await;
    locate_messages(&mut result.messages, &design);
    Ok(preview_json(&result, &design.row.name))
}

async fn render_project(
    ctx: &AppContext,
    p: &Project,
    password: Option<String>,
) -> Result<PdfResult, ApiError> {
    let (job, res, design) = project_job(ctx, p).await?;
    let mut result = ctx
        .render
        .render_pdf(
            &job,
            res,
            &PdfOptions {
                password,
                accessible: accessible(ctx),
            },
        )
        .await;
    locate_messages(&mut result.messages, &design);
    Ok(result)
}

/// `POST /pentestprojects/{id}/preview/`: `{pdf, messages, timings, filename}`.
pub async fn project_preview(
    ctx: &AppContext,
    caller: &Caller,
    project_id: Uuid,
) -> Result<Value, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let result = render_project(ctx, &p, None).await?;
    Ok(preview_json(&result, &p.name))
}

/// `POST /pentestprojects/{id}/generate/`: the final PDF (optionally encrypted with
/// `password`). Any error message fails it (400 with the messages); finishing the project
/// is a separate step (`PUT …/readonly/`).
pub async fn project_generate(
    ctx: &AppContext,
    caller: &Caller,
    project_id: Uuid,
    password: Option<String>,
) -> Result<GeneratedPdf, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let password = password.filter(|s| !s.is_empty());
    let result = render_project(ctx, &p, password).await?;
    match result.pdf {
        Some(data) if !result.has_errors() => Ok(GeneratedPdf {
            data,
            filename: pdf_file_name(result.filename.as_deref(), &p.name),
            messages: result.messages,
        }),
        _ => Err(render_failed(&result.messages)),
    }
}

fn render_failed(messages: &[Message]) -> ApiError {
    let first = messages
        .iter()
        .find(|m| m.is_error())
        .map(|m| match &m.details {
            Some(d) => format!("{}: {}", m.message, d.lines().next().unwrap_or_default()),
            None => m.message.clone(),
        })
        .unwrap_or_else(|| "no PDF was produced".to_string());
    let (status, code) = match message::is_busy(messages) {
        true => (503, "busy"),
        false => (400, "render_failed"),
    };
    ApiError::with_body(
        status,
        json!({
            "detail": format!("The PDF could not be generated ({first})."),
            "code": code,
            "messages": messages,
        }),
    )
}

/// Applies `f` to every markdown value under `field`.
fn visit_markdown(field: &Field, value: &mut Value, f: &mut dyn FnMut(&mut Value)) {
    match field.field_type {
        FieldType::Markdown => {
            if value.is_string() {
                f(value);
            }
        }
        FieldType::Object => {
            if let Value::Object(m) = value {
                for p in field.property_list() {
                    if let Some(v) = m.get_mut(&p.id) {
                        visit_markdown(p, v, f);
                    }
                }
            }
        }
        FieldType::List => {
            if let (Value::Array(items), Some(item)) = (value, field.items.as_deref()) {
                for v in items {
                    visit_markdown(item, v, f);
                }
            }
        }
        _ => {}
    }
}

fn visit_data(fields: &[Field], data: &mut Value, f: &mut dyn FnMut(&mut Value)) {
    if let Value::Object(m) = data {
        for field in fields {
            if let Some(v) = m.get_mut(&field.id) {
                visit_markdown(field, v, f);
            }
        }
    }
}

const MD2HTML_TEMPLATE: &str = r#"<div v-for="(text, index) in data.md2html" :key="index" :data-md2html="index"><markdown :text="text" /></div>"#;
const MD2HTML_EXTRACT: &str =
    "Array.from(document.querySelectorAll('body > [data-md2html]'), e => e.innerHTML)";

/// `POST /pentestprojects/{id}/md2html/`: sections and findings as the API shows them, with
/// every markdown field rendered to HTML (as in the report: `{{ … }}` sees the report data,
/// code stays literal), plus the render messages.
pub async fn project_md2html(
    ctx: &AppContext,
    caller: &Caller,
    project_id: Uuid,
) -> Result<Value, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let (mut job, res, design) = project_job(ctx, &p).await?;
    let fields = design.fields();
    let content = ReportingService::content(ctx, &p, &design).await?;
    let mut sections = content.sections;
    let mut findings = content.findings;
    let section_fields = |key: &str| -> Vec<Field> {
        fields
            .report_sections
            .iter()
            .find(|s| s.id == key)
            .map(|s| s.fields.clone())
            .unwrap_or_default()
    };
    let mut texts: Vec<String> = Vec::new();
    {
        let mut collect = |v: &mut Value| texts.push(v.as_str().unwrap_or_default().to_string());
        for s in &mut sections {
            let defs = section_fields(s["id"].as_str().unwrap_or_default());
            visit_data(&defs, &mut s["data"], &mut collect);
        }
        for f in &mut findings {
            visit_data(&fields.finding_fields, &mut f["data"], &mut collect);
        }
    }
    job.template = MD2HTML_TEMPLATE.to_string();
    job.data["md2html"] = json!(texts);
    let result = ctx.render.render_extract(&job, res, MD2HTML_EXTRACT).await;
    let html: Vec<String> = result
        .extracted
        .as_ref()
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    if html.len() == texts.len() {
        let mut next = html.into_iter();
        let mut replace = |v: &mut Value| {
            if let Some(h) = next.next() {
                *v = Value::String(h);
            }
        };
        for s in &mut sections {
            let defs = section_fields(s["id"].as_str().unwrap_or_default());
            visit_data(&defs, &mut s["data"], &mut replace);
        }
        for f in &mut findings {
            visit_data(&fields.finding_fields, &mut f["data"], &mut replace);
        }
    } else if !message::has_errors(&result.messages) {
        return Err(ApiError::internal("markdown rendering returned no result"));
    } else {
        return Err(render_failed(&result.messages));
    }
    let mut messages = result.messages;
    locate_messages(&mut messages, &design);
    Ok(json!({"sections": sections, "findings": findings, "messages": messages}))
}

/// Error-level messages of rendering the project (HTML stage, cached briefly and shared with
/// previews), for the publish check. Nothing when this server cannot render at all.
pub async fn check_messages(ctx: &AppContext, p: &Project) -> Vec<CheckMessage> {
    if let Some(reason) = ctx.render.unavailable_reason() {
        tracing::debug!("publish check without rendering: {reason}");
        return Vec::new();
    }
    let (job, res, design) = match project_job(ctx, p).await {
        Ok(j) => j,
        Err(e) => {
            tracing::warn!("publish check: render inputs: {}", e.message());
            return Vec::new();
        }
    };
    let result = ctx.render.render_html(&job, res).await;
    let mut messages: Vec<Message> = result
        .messages
        .iter()
        .filter(|m| m.is_error())
        .cloned()
        .collect();
    locate_messages(&mut messages, &design);
    messages
        .into_iter()
        .map(|m| {
            let loc = m.location.clone().unwrap_or(Value::Null);
            let text = |k: &str| {
                loc.get(k).and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                })
            };
            let kind = match loc.get("type").and_then(Value::as_str) {
                Some("section") => "section",
                Some("finding") => "finding",
                Some("design") => "design",
                // For example a render that took too long.
                _ => "report",
            };
            let mut path = text("path");
            if let (Some(p), Some(line)) = (&path, loc.get("line").and_then(Value::as_u64)) {
                let col = loc.get("column").and_then(Value::as_u64).unwrap_or(1);
                path = Some(format!("{p}:{line}:{col}"));
            }
            CheckMessage {
                level: CheckLevel::Error,
                message: m.message,
                details: m.details,
                location: Location {
                    kind,
                    id: text("id"),
                    name: text("name").or_else(|| Some(p.name.clone())),
                    path,
                },
            }
        })
        .collect()
}

/// A markdown-only document (notes PDF export): `parts` rendered with a fixed minimal
/// template; images and files of `owner` (a project or a personal notebook) are available.
/// The download name is `filename` + `.pdf`. Fails (400 with the messages) only when no PDF
/// could be produced; other messages are returned with the PDF.
pub async fn markdown_pdf(
    ctx: &AppContext,
    owner: Owner,
    title: &str,
    filename: &str,
    parts: &[MarkdownPart],
    language: Option<&str>,
) -> Result<GeneratedPdf, ApiError> {
    let mut res = Resources::new();
    add_owner_files(ctx, &mut res, owner, &[FileKind::Image, FileKind::File]).await?;
    let job = markdown_job(title, filename, parts, language);
    let result = ctx
        .render
        .render_pdf(
            &job,
            Arc::new(res),
            &PdfOptions {
                password: None,
                accessible: accessible(ctx),
            },
        )
        .await;
    match result.pdf {
        Some(data) => Ok(GeneratedPdf {
            data,
            filename: pdf_file_name(result.filename.as_deref(), filename),
            messages: result.messages,
        }),
        None => Err(render_failed(&result.messages)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_server_is_no_fault_of_the_report() {
        let broken = Message::error("Template error", "x is undefined".to_string());
        assert_eq!(render_failed(&[broken]).status, 400);
        assert_eq!(render_failed(&[message::busy()]).status, 503);
    }
}
