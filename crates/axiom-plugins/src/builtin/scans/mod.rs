//! scanimport: scanner results as findings.
//!
//! The project page "Import scan" uploads exports of Nessus (`.nessus`), Nmap (XML), Burp
//! Suite (XML issue export) and OWASP ZAP (traditional XML or JSON report). The server reads
//! them ([`read`]), merges the results of one check into one issue with every affected host or
//! URL ([`model::group`]), looks for a finding template per issue ([`matching`]) and composes
//! the finding data ([`compose`]). The page shows that preview; the user deselects what they do
//! not want and imports the rest.
//!
//! API (below `/api/plugins/<id>/api`):
//!
//! * `GET  /formats` — readable tools and the template tags they use.
//! * `POST /projects/<project>/preview` — multipart, one or more `file` parts: per-file results,
//!   the findings that would be created (`selected` marks the default choice: everything but
//!   informational results, Nmap's service list included) and warnings about the design.
//! * `POST /projects/<project>/import` — JSON `{"findings": [{"data": {…}, "template": id?}]}`
//!   (entries of the preview, possibly edited) creates them; multipart with `file` parts reads,
//!   matches and imports the default choice in one step (`include_info=true` adds the
//!   informational ones).
//!
//! Findings are created through `ReportingService` (`finding_from_template` keeps the template
//! link), which records history, emits `finding.created` and publishes the change to live
//! editors through the project's collaboration stream.

pub mod compose;
pub mod matching;
pub mod model;
pub mod read;
pub mod text;

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use axiom_core::access::Caller;
use axiom_core::designs::DesignService;
use axiom_core::domain::normalize_line_breaks;
use axiom_core::projects::{Project, ProjectService};
use axiom_core::reporting::ReportingService;
use axiom_core::templates::{TemplateService, risk_of};
use axiom_core::{ApiError, AppContext, fielddata};
use axiom_cvss::Level;
use axiom_http::error::ApiResult;
use axiom_http::extract::AuthUser;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::common;
use crate::manifest::Manifest;
use crate::registry::BuiltinPlugin;
use compose::Fields;
use matching::{Library, MatchedBy};
use model::{Issue, Tool};

pub const ID: &str = "5ab78421-488a-421b-90d1-9d7c67eac7a6";
pub const NAME: &str = "scanimport";

/// Largest request (all files together).
const MAX_REQUEST_BYTES: usize = 200 * 1024 * 1024;
const MAX_FILES: usize = 20;
/// Most findings one import request may create.
const MAX_FINDINGS: usize = 2000;

/// An issue ready to be shown and imported.
struct Candidate {
    issue: Issue,
    template: Option<(Uuid, String, MatchedBy)>,
    data: Map<String, Value>,
    level: Level,
    selected: bool,
}

impl Candidate {
    fn json(&self) -> Value {
        let cvss = self
            .data
            .get("cvss")
            .and_then(Value::as_str)
            .filter(|v| model::valid_vector(v));
        json!({
            "key": self.issue.key,
            "tool": self.issue.tool.key(),
            "check_id": self.issue.check_ids[0],
            "scanner_title": self.issue.title,
            "title": self.data.get("title").cloned().unwrap_or(Value::Null),
            "level": self.level.as_str(),
            "scanner_level": self.issue.level.as_str(),
            "cvss": cvss,
            "affected_components": self.issue.locations,
            "selected": self.selected,
            "suggested_tag": matching::suggested_tag(&self.issue),
            "template": self.template.as_ref().map(|(id, title, by)| json!({
                "id": id,
                "title": title,
                "matched_by": match by { MatchedBy::Tag(_) => "tag", MatchedBy::Title => "title" },
                "tag": match by { MatchedBy::Tag(t) => Some(t), MatchedBy::Title => None },
            })),
            "data": self.data,
        })
    }
}

/// Result of reading the uploaded files for a project.
struct Analysis {
    files: Vec<Value>,
    candidates: Vec<Candidate>,
    warnings: Vec<String>,
    /// Files that could not be read.
    failed: usize,
}

/// Uploaded files and the other form fields.
async fn read_form(
    mut mp: Multipart,
) -> Result<(Vec<(String, Vec<u8>)>, HashMap<String, String>), ApiError> {
    let bad = |e: axum::extract::multipart::MultipartError| ApiError::bad_request(e.body_text());
    let mut files = Vec::new();
    let mut fields = HashMap::new();
    while let Some(field) = mp.next_field().await.map_err(bad)? {
        let name = field.name().unwrap_or_default().to_string();
        if name == "file" || name == "files" {
            if files.len() == MAX_FILES {
                return Err(ApiError::field(
                    "file",
                    format!("Upload at most {MAX_FILES} files at a time."),
                ));
            }
            let filename = field
                .file_name()
                .map(str::to_string)
                .unwrap_or_else(|| format!("file {}", files.len() + 1));
            let data = field.bytes().await.map_err(bad)?.to_vec();
            files.push((filename, data));
        } else {
            fields.insert(name, field.text().await.map_err(bad)?);
        }
    }
    if files.is_empty() {
        return Err(ApiError::field("file", "No file was submitted."));
    }
    Ok((files, fields))
}

async fn analyse(
    ctx: &AppContext,
    caller: &Caller,
    project: &Project,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Analysis, ApiError> {
    let design = DesignService::load(ctx, project.row.design_id).await?;
    let fields = Fields::new(&design.fields().finding_fields);
    let library = Library::load(ctx, caller).await?;
    let language = project.row.language.clone();
    // Large exports are work for the processor: keep all of it off the async workers.
    tokio::task::spawn_blocking(move || analysis(files, &fields, &library, &language))
        .await
        .map_err(ApiError::internal)
}

/// Reads the files and prepares a finding for each issue.
fn analysis(
    files: Vec<(String, Vec<u8>)>,
    fields: &Fields,
    library: &Library,
    language: &str,
) -> Analysis {
    let mut file_info = Vec::new();
    let mut observations = Vec::new();
    let mut failed = 0;
    for (name, data) in files {
        match read::read(&data) {
            Ok(f) => {
                let issues: HashSet<String> =
                    f.observations.iter().map(|o| o.group_key()).collect();
                file_info.push(json!({
                    "name": name, "tool": f.tool.key(), "tool_label": f.tool.label(),
                    "results": f.results(), "issues": issues.len(), "error": null,
                }));
                observations.extend(f.observations);
            }
            Err(e) => {
                failed += 1;
                file_info.push(json!({
                    "name": name, "tool": null, "tool_label": null, "results": 0, "issues": 0,
                    "error": e.to_string(),
                }));
            }
        }
    }

    let mut candidates: Vec<Candidate> = model::group(observations)
        .into_iter()
        .map(|issue| candidate(issue, fields, library, language))
        .collect();
    candidates.sort_by_cached_key(|c| (Reverse(c.level), c.issue.title.to_lowercase()));

    let mut warnings = Vec::new();
    let unrated = candidates
        .iter()
        .filter(|c| {
            c.issue.level > Level::Info
                && !c
                    .data
                    .get("cvss")
                    .and_then(Value::as_str)
                    .is_some_and(model::valid_vector)
        })
        .count();
    if !fields.has("severity") && unrated > 0 {
        warnings.push(format!(
            "The project's design has no severity field and {unrated} {} no CVSS vector from the scanner or template. They are rated informational until a CVSS vector is added.",
            if unrated == 1 { "finding has" } else { "findings have" }
        ));
    }
    if !candidates.is_empty() {
        warnings.extend(fields.warning());
    }
    Analysis {
        files: file_info,
        candidates,
        warnings,
        failed,
    }
}

/// The finding for an issue, from a template when one fits.
fn candidate(issue: Issue, fields: &Fields, library: &Library, language: &str) -> Candidate {
    let (data, template) = match library.find(&issue) {
        Some((t, by)) => {
            let tdata = t.data_for(Some(language));
            let title = tdata.get("title").and_then(Value::as_str);
            let title = title.unwrap_or_default().to_string();
            let data = compose::from_template(&issue, tdata, fields);
            (data, Some((t.id(), title, by)))
        }
        None => (compose::from_issue(&issue, fields), None),
    };
    let level = Level::parse(&risk_of(&data).1).unwrap_or(Level::Info);
    let selected = issue.level > Level::Info || issue.tool == Tool::Nmap;
    Candidate {
        issue,
        template,
        data,
        level,
        selected,
    }
}

fn unreadable(analysis: &Analysis) -> ApiError {
    let detail = if analysis.files.len() == 1 {
        analysis.files[0]["error"]
            .as_str()
            .unwrap_or("The file could not be read.")
            .to_string()
    } else {
        "Some files could not be read.".to_string()
    };
    ApiError::with_body(
        400,
        json!({"detail": detail, "code": "invalid", "files": analysis.files}),
    )
}

/// `POST …/projects/<id>/preview`.
async fn preview(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let caller = auth.caller();
    let project = ProjectService::get_writable(&ctx, &caller, project_id).await?;
    let (files, _) = read_form(mp).await?;
    let analysis = analyse(&ctx, &caller, &project, files).await?;
    if analysis.failed == analysis.files.len() {
        return Err(unreadable(&analysis).into());
    }
    Ok(Json(json!({
        "files": analysis.files,
        "findings": analysis.candidates.iter().map(Candidate::json).collect::<Vec<_>>(),
        "warnings": analysis.warnings,
    })))
}

/// One finding to create.
struct Planned {
    template: Option<Uuid>,
    data: Map<String, Value>,
}

fn planned_from_json(body: &Value) -> Result<Vec<Planned>, ApiError> {
    let Some(items) = body.get("findings").and_then(Value::as_array) else {
        return Err(ApiError::field("findings", "Expected a list of findings."));
    };
    if items.is_empty() {
        return Err(ApiError::field("findings", "Select at least one finding."));
    }
    if items.len() > MAX_FINDINGS {
        return Err(ApiError::field(
            "findings",
            format!("Import at most {MAX_FINDINGS} findings at a time."),
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let data = item
                .get("data")
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(|| {
                    ApiError::field(
                        "findings",
                        format!("Entry {}: data must be an object.", i + 1),
                    )
                })?;
            let template = match item.get("template") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                Some(Value::Object(o)) => o.get("id").and_then(Value::as_str),
                Some(_) => {
                    return Err(ApiError::field(
                        "findings",
                        format!("Entry {}: template must be an id.", i + 1),
                    ));
                }
            }
            .map(|s| {
                s.parse::<Uuid>().map_err(|_| {
                    ApiError::field("findings", format!("Entry {}: unknown template.", i + 1))
                })
            })
            .transpose()?;
            Ok(Planned { template, data })
        })
        .collect()
}

/// Checks all findings before the first one is created, so that a refused one leaves nothing
/// behind. Line breaks become those that the live editor counts.
async fn check(
    ctx: &AppContext,
    project: &Project,
    planned: &mut [Planned],
) -> Result<(), ApiError> {
    let design = DesignService::load(ctx, project.row.design_id).await?;
    let fields = design.fields().finding_fields;
    let mut templates: HashMap<Uuid, Map<String, Value>> = HashMap::new();
    for (i, p) in planned.iter_mut().enumerate() {
        p.data.values_mut().for_each(normalize_line_breaks);
        let mut data = Map::new();
        if let Some(id) = p.template {
            if let Entry::Vacant(e) = templates.entry(id) {
                let template = match TemplateService::load(ctx, id).await {
                    Err(e) if e.status == 404 => {
                        return Err(ApiError::field(
                            "findings",
                            "A selected template no longer exists. Analyse the files again.",
                        ));
                    }
                    other => other?,
                };
                e.insert(template.data_for(Some(&project.row.language)));
            }
            data = templates[&id].clone();
        }
        data.extend(p.data.clone());
        let data = fielddata::overlay(&fields, &Map::new(), &data);
        let data = Value::Object(fielddata::shape(&fields, &data));
        if let Some(issue) = fielddata::save_issues(&fields, &data).first() {
            let title = p.data.get("title").and_then(Value::as_str).unwrap_or("");
            return Err(ApiError::field(
                "findings",
                format!("Entry {} ({title}): {issue}", i + 1),
            ));
        }
    }
    Ok(())
}

/// Creates the findings through the reporting service; returns `{id, title}` of each. When one
/// fails although all were checked, the answer lists those that exist already.
async fn create(
    ctx: AppContext,
    caller: Caller,
    project_id: Uuid,
    planned: Vec<Planned>,
) -> Result<Vec<Value>, ApiError> {
    let count = planned.len();
    let mut created = Vec::with_capacity(count);
    for p in planned {
        let mut input = Map::new();
        input.insert("data".into(), Value::Object(p.data));
        let finding = match p.template {
            Some(t) => {
                input.insert("template".into(), json!(t));
                ReportingService::finding_from_template(&ctx, &caller, project_id, &input).await
            }
            None => ReportingService::create_finding(&ctx, &caller, project_id, &input).await,
        };
        match finding {
            Ok(finding) => created.push(json!({
                "id": finding["id"],
                "title": finding["data"]["title"],
                "template": p.template,
            })),
            Err(e) => {
                let n = created.len();
                let detail = format!("Created {n} of {count} findings, then: {}", e.message());
                return Err(ApiError::with_body(
                    e.status,
                    json!({"detail": detail, "code": "error", "created": n, "findings": created}),
                ));
            }
        }
    }
    Ok(created)
}

/// `POST …/projects/<id>/import`: JSON selection, or files imported in one step.
async fn import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
    req: Request,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let caller = auth.caller();
    let project = ProjectService::get_writable(&ctx, &caller, project_id).await?;
    let multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("multipart/form-data"));
    let (mut planned, extra) = if multipart {
        let mp = Multipart::from_request(req, &ctx)
            .await
            .map_err(|e| ApiError::bad_request(e.body_text()))?;
        let (files, fields) = read_form(mp).await?;
        let include_info = fields
            .get("include_info")
            .is_some_and(|v| matches!(v.as_str(), "true" | "1" | "on" | "yes"));
        let analysis = analyse(&ctx, &caller, &project, files).await?;
        if analysis.failed > 0 {
            return Err(unreadable(&analysis).into());
        }
        let planned: Vec<Planned> = analysis
            .candidates
            .into_iter()
            .filter(|c| include_info || c.selected)
            .map(|c| Planned {
                template: c.template.map(|(id, _, _)| id),
                data: c.data,
            })
            .collect();
        (
            planned,
            json!({"files": analysis.files, "warnings": analysis.warnings}),
        )
    } else {
        let Json(body) = Json::<Value>::from_request(req, &ctx)
            .await
            .map_err(|e| ApiError::bad_request(e.body_text()))?;
        (planned_from_json(&body)?, json!({}))
    };
    check(&ctx, &project, &mut planned).await?;
    // In a task of its own: it goes on when the browser no longer waits for the answer.
    let created = tokio::spawn(create(ctx, caller, project.id(), planned))
        .await
        .map_err(ApiError::internal)??;
    let mut out = json!({"created": created.len(), "findings": created});
    if let (Some(o), Value::Object(extra)) = (out.as_object_mut(), extra) {
        o.extend(extra);
    }
    Ok((StatusCode::CREATED, Json(out)))
}

/// `GET …/formats`.
async fn formats(_auth: AuthUser) -> Json<Value> {
    Json(json!(
        Tool::ALL
            .iter()
            .map(|t| json!({
                "id": t.key(),
                "name": t.label(),
                "input": t.inputs(),
                "tag": format!("{}:{}:<{}>", matching::TAG_PREFIX, t.key(), t.check_id_hint()),
            }))
            .collect::<Vec<_>>()
    ))
}

pub struct ScanImport;

impl BuiltinPlugin for ScanImport {
    fn manifest(&self) -> Manifest {
        common::manifest(
            ID,
            NAME,
            "Imports Nessus, Nmap, Burp Suite and OWASP ZAP results as findings, using matching finding templates",
            Vec::new(),
            &[],
            true,
        )
    }

    fn router(&self) -> Router<AppContext> {
        Router::new()
            .route("/formats", get(formats))
            .route("/projects/{project_id}/preview", post(preview))
            .route("/projects/{project_id}/import", post(import))
            .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
    }

    fn static_files(&self) -> &'static [(&'static str, &'static [u8])] {
        &[
            ("plugin.js", include_bytes!("static/plugin.js")),
            ("index.html", include_bytes!("static/index.html")),
            ("index.js", include_bytes!("static/index.js")),
        ]
    }
}
