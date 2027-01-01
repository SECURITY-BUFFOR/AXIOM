//! mdexport: a project's report as Markdown.
//!
//! `GET …/projects/<id>/export` returns a ZIP archive:
//!
//! ```text
//! <project>/README.md                 overview with links to every section and finding
//! <project>/sections/01-<id>.md       one file per report section
//! <project>/findings/01-<title>.md    one file per finding, in report order
//! <project>/images/…, files/…         images and files the texts reference
//! ```
//!
//! Every document starts with YAML front matter (title, status, and for findings severity and
//! CVSS). References to `/images/name/…` and `/files/name/…` are rewritten to the copies in
//! the archive. `?format=md` returns the whole report as one Markdown document instead (links
//! unchanged). Former name: `markdownexport`.

pub mod zip;

use std::collections::{BTreeSet, HashMap};

use axiom_core::audit::{self, Event};
use axiom_core::designs::DesignService;
use axiom_core::files::{self, FileKind, Owner};
use axiom_core::projects::{Project, ProjectService};
use axiom_core::reporting::ReportingService;
use axiom_core::templates::risk_of;
use axiom_core::users::UserService;
use axiom_core::{ApiError, AppContext};
use axiom_fields::{DesignFields, Field, FieldType};
use axiom_http::error::ApiResult;
use axiom_http::extract::AuthUser;
use axiom_http::query::QueryParams;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::get;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::common;
use crate::manifest::Manifest;
use crate::registry::BuiltinPlugin;

pub const ID: &str = "0c7fd104-8f46-45ee-a72f-6e2af5db2f79";
pub const NAME: &str = "mdexport";

/// Display names of users referenced by `user` fields.
type Users = HashMap<String, String>;

/// One report document (a section or a finding) ready to render.
struct Doc<'a> {
    title: String,
    front: Vec<(&'static str, Value)>,
    fields: &'a [Field],
    data: &'a Map<String, Value>,
}

/// Rewrites references to stored files for a document `depth` folders below the export root.
fn rewrite_links(text: &str, depth: usize) -> String {
    let up = "../".repeat(depth);
    text.replace("/images/name/", &format!("{up}images/"))
        .replace("/files/name/", &format!("{up}files/"))
}

/// A YAML scalar (JSON strings are valid YAML).
fn yaml(v: &Value) -> String {
    match v {
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

fn is_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty() || a.iter().all(is_empty),
        Value::Object(m) => m.values().all(is_empty),
        _ => false,
    }
}

fn label(f: &Field) -> &str {
    if f.label.is_empty() { &f.id } else { &f.label }
}

/// A value on one line (scalars, CVSS with score, enum labels, user names).
fn inline(f: &Field, v: &Value, users: &Users) -> String {
    match (f.field_type, v) {
        (FieldType::Cvss, Value::String(s)) => match axiom_cvss::final_score_of(s) {
            Some(score) => format!(
                "{s} ({score:.1}, {})",
                axiom_cvss::Level::for_score(Some(score)).as_str()
            ),
            None => s.clone(),
        },
        (FieldType::Enum, Value::String(s)) => f
            .choices
            .as_ref()
            .and_then(|c| c.iter().find(|c| c.value == *s))
            .map(|c| {
                if c.label.is_empty() {
                    c.value.clone()
                } else {
                    c.label.clone()
                }
            })
            .unwrap_or_else(|| s.clone()),
        (FieldType::User, Value::String(id)) => {
            users.get(id).cloned().unwrap_or_else(|| id.clone())
        }
        (FieldType::Boolean, Value::Bool(b)) => if *b { "yes" } else { "no" }.into(),
        (_, Value::String(s)) => s.clone(),
        (_, Value::Null) => String::new(),
        (_, other) => other.to_string(),
    }
}

/// Whether a field is written as a block (heading + text) rather than a `Label: value` line.
fn is_block(f: &Field) -> bool {
    matches!(
        f.field_type,
        FieldType::Markdown | FieldType::List | FieldType::Object | FieldType::Json
    )
}

/// Markdown for a block field below a heading of `level`.
fn block(f: &Field, v: &Value, users: &Users, out: &mut String) {
    match (f.field_type, v) {
        (FieldType::Markdown, Value::String(s)) => {
            out.push_str(s.trim_end());
            out.push_str("\n\n");
        }
        (FieldType::List, Value::Array(items)) => {
            let item = f.items.as_deref();
            for x in items.iter().filter(|x| !is_empty(x)) {
                let text = match (item, x) {
                    (Some(i), Value::Object(m)) if i.field_type == FieldType::Object => i
                        .property_list()
                        .iter()
                        .filter_map(|p| m.get(&p.id).filter(|v| !is_empty(v)).map(|v| (p, v)))
                        .map(|(p, v)| format!("**{}:** {}", label(p), inline(p, v, users)))
                        .collect::<Vec<_>>()
                        .join("; "),
                    (Some(i), x) => inline(i, x, users),
                    (None, x) => x.to_string(),
                };
                // Continuation lines of multi-line items stay inside the list item.
                out.push_str("- ");
                out.push_str(&text.trim_end().replace('\n', "\n  "));
                out.push('\n');
            }
            out.push('\n');
        }
        (FieldType::Object, Value::Object(m)) => {
            for p in f.property_list() {
                if let Some(v) = m.get(&p.id).filter(|v| !is_empty(v)) {
                    if is_block(p) {
                        out.push_str(&format!("**{}:**\n\n", label(p)));
                        block(p, v, users, out);
                    } else {
                        out.push_str(&format!("- **{}:** {}\n", label(p), inline(p, v, users)));
                    }
                }
            }
            out.push('\n');
        }
        (_, other) => {
            out.push_str("```json\n");
            out.push_str(&serde_json::to_string_pretty(other).unwrap_or_default());
            out.push_str("\n```\n\n");
        }
    }
}

/// Body of a document: `Label: value` lines first, then one heading per block field.
fn body(doc: &Doc, level: usize, users: &Users) -> String {
    let mut out = String::new();
    let shown: Vec<(&Field, &Value)> = doc
        .fields
        .iter()
        .filter(|f| f.id != "title")
        .filter_map(|f| doc.data.get(&f.id).filter(|v| !is_empty(v)).map(|v| (f, v)))
        .collect();
    let mut lines = false;
    for (f, v) in shown.iter().filter(|(f, _)| !is_block(f)) {
        out.push_str(&format!("- **{}:** {}\n", label(f), inline(f, v, users)));
        lines = true;
    }
    if lines {
        out.push('\n');
    }
    for (f, v) in shown.iter().filter(|(f, _)| is_block(f)) {
        out.push_str(&format!("{} {}\n\n", "#".repeat(level), label(f)));
        block(f, v, users, &mut out);
    }
    out
}

fn front_matter(doc: &Doc) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("title: {}\n", yaml(&json!(doc.title))));
    for (k, v) in &doc.front {
        if !v.is_null() {
            out.push_str(&format!("{k}: {}\n", yaml(v)));
        }
    }
    out.push_str("---\n\n");
    out
}

/// User ids in `user` fields (also inside lists and objects).
fn collect_users(fields: &[Field], data: &Map<String, Value>, out: &mut BTreeSet<String>) {
    fn walk(f: &Field, v: &Value, out: &mut BTreeSet<String>) {
        match (f.field_type, v) {
            (FieldType::User, Value::String(s)) => {
                out.insert(s.clone());
            }
            (FieldType::List, Value::Array(a)) => {
                if let Some(i) = f.items.as_deref() {
                    a.iter().for_each(|x| walk(i, x, out));
                }
            }
            (FieldType::Object, Value::Object(m)) => {
                for p in f.property_list() {
                    if let Some(x) = m.get(&p.id) {
                        walk(p, x, out);
                    }
                }
            }
            _ => {}
        }
    }
    for f in fields {
        if let Some(v) = data.get(&f.id) {
            walk(f, v, out);
        }
    }
}

fn as_map(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// Sections and findings of a project with what is needed to render them.
struct Report {
    project: Project,
    fields: DesignFields,
    sections: Vec<(Value, Map<String, Value>)>,
    findings: Vec<(Value, Map<String, Value>)>,
    users: Users,
}

async fn load(ctx: &AppContext, auth: &AuthUser, project_id: Uuid) -> Result<Report, ApiError> {
    let project = ProjectService::get_visible(ctx, &auth.caller(), project_id).await?;
    let design = DesignService::load(ctx, project.row.design_id).await?;
    let fields = design.fields();
    let content = ReportingService::content(ctx, &project, &design).await?;
    let sections: Vec<(Value, Map<String, Value>)> = content
        .sections
        .into_iter()
        .map(|s| {
            let d = as_map(&s["data"]);
            (s, d)
        })
        .collect();
    let findings: Vec<(Value, Map<String, Value>)> = content
        .findings
        .into_iter()
        .map(|f| {
            let d = as_map(&f["data"]);
            (f, d)
        })
        .collect();
    let mut ids = BTreeSet::new();
    for (s, d) in &sections {
        if let Some(def) = fields
            .report_sections
            .iter()
            .find(|r| s["id"] == r.id.as_str())
        {
            collect_users(&def.fields, d, &mut ids);
        }
    }
    for (_, d) in &findings {
        collect_users(&fields.finding_fields, d, &mut ids);
    }
    let uuids: Vec<Uuid> = ids.iter().filter_map(|s| s.parse().ok()).collect();
    let users = UserService::get_many(ctx, &uuids)
        .await?
        .into_iter()
        .map(|u| (u.id.to_string(), u.name()))
        .collect();
    Ok(Report {
        project,
        fields,
        sections,
        findings,
        users,
    })
}

impl Report {
    fn section_doc<'a>(&'a self, s: &'a Value, data: &'a Map<String, Value>) -> Doc<'a> {
        let def = self
            .fields
            .report_sections
            .iter()
            .find(|r| s["id"] == r.id.as_str());
        Doc {
            title: s["label"].as_str().unwrap_or_default().to_string(),
            front: vec![
                ("section", s["id"].clone()),
                ("status", s["status"].clone()),
                ("assignee", s["assignee"]["username"].clone()),
            ],
            fields: def.map(|d| d.fields.as_slice()).unwrap_or(&[]),
            data,
        }
    }

    fn finding_doc<'a>(&'a self, f: &'a Value, data: &'a Map<String, Value>) -> Doc<'a> {
        let (score, level) = risk_of(data);
        Doc {
            title: data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Untitled finding")
                .to_string(),
            front: vec![
                ("status", f["status"].clone()),
                ("severity", json!(level)),
                ("cvss", data.get("cvss").cloned().unwrap_or(Value::Null)),
                ("cvss_score", score.map(|s| json!(s)).unwrap_or(Value::Null)),
                ("assignee", f["assignee"]["username"].clone()),
                ("order", f["order"].clone()),
            ],
            fields: &self.fields.finding_fields,
            data,
        }
    }

    /// The report as one document.
    fn single(&self) -> String {
        let mut out = format!("# {}\n\n", self.project.name);
        for (s, d) in &self.sections {
            let doc = self.section_doc(s, d);
            out.push_str(&format!("## {}\n\n", doc.title));
            out.push_str(&body(&doc, 3, &self.users));
        }
        if !self.findings.is_empty() {
            for (f, d) in &self.findings {
                let doc = self.finding_doc(f, d);
                out.push_str(&format!("## {}\n\n", doc.title));
                let sev = doc.front[1].1.as_str().unwrap_or("").to_string();
                out.push_str(&format!("- **Severity:** {sev}\n"));
                out.push_str(&body(&doc, 3, &self.users));
            }
        }
        out
    }

    /// File name of the n-th finding (1-based).
    fn finding_file(&self, n: usize, data: &Map<String, Value>) -> String {
        let title = data.get("title").and_then(Value::as_str).unwrap_or("");
        format!("findings/{n:02}-{}.md", common::slug(title, "finding"))
    }

    /// Markdown documents of the archive, relative to its root folder.
    fn documents(&self) -> Vec<(String, String)> {
        let mut docs = Vec::new();
        let mut readme = format!("# {}\n\n", self.project.name);
        readme.push_str(&format!("- **Language:** {}\n", self.project.row.language));
        if !self.project.row.tags.is_empty() {
            readme.push_str(&format!(
                "- **Tags:** {}\n",
                self.project.row.tags.join(", ")
            ));
        }
        readme.push_str(&format!(
            "- **Exported:** {}\n\n## Sections\n\n",
            chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
        ));
        for (i, (s, d)) in self.sections.iter().enumerate() {
            let doc = self.section_doc(s, d);
            let file = format!(
                "sections/{:02}-{}.md",
                i + 1,
                common::slug(s["id"].as_str().unwrap_or(""), "section")
            );
            readme.push_str(&format!("{}. [{}]({file})\n", i + 1, doc.title));
            let text = format!(
                "{}# {}\n\n{}",
                front_matter(&doc),
                doc.title,
                body(&doc, 2, &self.users)
            );
            docs.push((file, rewrite_links(&text, 1)));
        }
        readme.push_str("\n## Findings\n\n");
        if self.findings.is_empty() {
            readme.push_str("No findings.\n");
        } else {
            readme.push_str("| # | Finding | Severity | CVSS |\n|---|---|---|---|\n");
        }
        for (i, (f, d)) in self.findings.iter().enumerate() {
            let doc = self.finding_doc(f, d);
            let file = self.finding_file(i + 1, d);
            let score = doc.front[3]
                .1
                .as_f64()
                .map(|s| format!("{s:.1}"))
                .unwrap_or_default();
            readme.push_str(&format!(
                "| {} | [{}]({file}) | {} | {score} |\n",
                i + 1,
                doc.title.replace('|', "\\|"),
                doc.front[1].1.as_str().unwrap_or("")
            ));
            let text = format!(
                "{}# {}\n\n{}",
                front_matter(&doc),
                doc.title,
                body(&doc, 2, &self.users)
            );
            docs.push((file, rewrite_links(&text, 1)));
        }
        docs.insert(0, ("README.md".into(), rewrite_links(&readme, 0)));
        docs
    }

    /// Images and files referenced by the report texts.
    fn references(&self) -> Vec<(FileKind, String)> {
        let mut texts = Vec::new();
        for (_, d) in self.sections.iter().chain(&self.findings) {
            files::strings_of(&Value::Object(d.clone()), &mut texts);
        }
        let mut seen = BTreeSet::new();
        texts
            .iter()
            .flat_map(|t| files::referenced_names(t))
            .filter(|(k, n)| seen.insert((k.as_str(), n.clone())))
            .collect()
    }
}

/// A file name safe inside the archive (no folders).
fn safe_name(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    if n.is_empty() || n == "." || n == ".." {
        "file".into()
    } else {
        n
    }
}

async fn archive(ctx: &AppContext, report: &Report) -> Result<Vec<u8>, ApiError> {
    let root = common::slug(&report.project.name, "project");
    let mut zip = zip::ZipWriter::new(chrono::Utc::now());
    for (path, text) in report.documents() {
        zip = pack(zip, format!("{root}/{path}"), text.into_bytes()).await?;
    }
    let owner = Owner::project(report.project.id());
    let mut missing = Vec::new();
    for (kind, name) in report.references() {
        let folder = if kind == FileKind::Image {
            "images"
        } else {
            "files"
        };
        let path = format!("{folder}/{}", safe_name(&name));
        // The link to a file that no longer exists stays, and a list names it.
        match content(ctx, owner, kind, &name).await {
            Ok(data) => zip = pack(zip, format!("{root}/{path}"), data).await?,
            Err(e) => {
                tracing::warn!(plugin = NAME, "{path} is left out: {}", e.message());
                missing.push(path);
            }
        }
    }
    if !missing.is_empty() {
        let text = format!(
            "These files are named in the report, but AXIOM could not read them:\n\n{}\n",
            missing.join("\n")
        );
        let path = format!("{root}/missing-files.txt");
        zip = pack(zip, path, text.into_bytes()).await?;
    }
    zip.finish().map_err(ApiError::internal)
}

async fn content(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    name: &str,
) -> Result<Vec<u8>, ApiError> {
    let file = files::get_by_name(ctx, owner, kind, name).await?;
    files::content(ctx, &file).await
}

/// Adds a file to the archive. Compressing takes a while for large ones: not on the async workers.
async fn pack(
    mut zip: zip::ZipWriter,
    path: String,
    data: Vec<u8>,
) -> Result<zip::ZipWriter, ApiError> {
    let packed = tokio::task::spawn_blocking(move || {
        let compressed = [&b"\x89PNG"[..], b"\xff\xd8\xff", b"PK\x03\x04"];
        let method = match compressed.iter().any(|start| data.starts_with(start)) {
            true => zip::Method::Stored,
            false => zip::Method::Deflated,
        };
        zip.add(&path, &data, method).map(|()| zip)
    });
    let packed = packed.await.map_err(ApiError::internal)?;
    packed.map_err(ApiError::internal)
}

fn attachment(filename: &str, content_type: &str, data: Vec<u8>) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(data))
        .expect("static headers")
}

/// `GET …/projects/<id>/export` (ZIP) or `?format=md` (one document).
async fn export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
    q: QueryParams,
) -> ApiResult<Response> {
    let report = load(&ctx, &auth, project_id).await?;
    let slug = common::slug(&report.project.name, "project");
    let (response, format) = match q.get("format") {
        Some("md" | "markdown") => {
            let text = report.single().into_bytes();
            let ty = "text/markdown; charset=utf-8";
            (attachment(&format!("{slug}.md"), ty, text), "md")
        }
        None | Some("zip") => {
            let data = archive(&ctx, &report).await?;
            let name = format!("{slug}-markdown.zip");
            (attachment(&name, "application/zip", data), "zip")
        }
        Some(_) => return Err(ApiError::field("format", "Use zip or md.").into()),
    };
    let details = json!({"ids": [project_id], "count": 1, "format": format});
    audit::record(
        &ctx,
        Event::ProjectsExported,
        Some(&auth.user),
        None,
        details,
    )
    .await;
    Ok(response)
}

pub struct MarkdownExport;

impl BuiltinPlugin for MarkdownExport {
    fn manifest(&self) -> Manifest {
        common::manifest(
            ID,
            NAME,
            "Download a project's report as Markdown files (ZIP) with images",
            Vec::new(),
            &[],
            true,
        )
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["markdownexport"]
    }

    fn router(&self) -> Router<AppContext> {
        Router::new().route("/projects/{project_id}/export", get(export))
    }

    fn static_files(&self) -> &'static [(&'static str, &'static [u8])] {
        &[
            ("plugin.js", include_bytes!("static/plugin.js")),
            ("index.html", include_bytes!("static/index.html")),
            ("index.js", include_bytes!("static/index.js")),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_values() {
        assert_eq!(
            rewrite_links("![x](/images/name/a.png) [f](/files/name/b.txt)", 1),
            "![x](../images/a.png) [f](../files/b.txt)"
        );
        assert_eq!(yaml(&json!("a \"b\"\nc")), "\"a \\\"b\\\"\\nc\"");
        let cvss = Field::new("cvss", FieldType::Cvss, "CVSS");
        let s = inline(
            &cvss,
            &json!("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"),
            &Users::new(),
        );
        assert!(s.ends_with("(9.8, critical)"), "{s}");
        assert_eq!(safe_name("../x/y"), ".._x_y");
    }

    #[test]
    fn renders_a_finding_body() {
        let fields = vec![
            Field::new("title", FieldType::String, "Title"),
            Field::new("description", FieldType::Markdown, "Description"),
            Field::list(
                "affected_components",
                "Affected components",
                Field::new("", FieldType::String, ""),
            ),
            Field::choice("retest", "Retest", &[("open", "Open"), ("done", "Fixed")]),
        ];
        let data = as_map(
            &json!({"title": "T", "description": "Text\n", "affected_components": ["a", "b\nc"], "retest": "done"}),
        );
        let doc = Doc {
            title: "T".into(),
            front: vec![("status", json!("finished"))],
            fields: &fields,
            data: &data,
        };
        let out = body(&doc, 2, &Users::new());
        assert_eq!(
            out,
            "- **Retest:** Fixed\n\n## Description\n\nText\n\n## Affected components\n\n- a\n- b\n  c\n\n"
        );
        assert_eq!(
            front_matter(&doc),
            "---\ntitle: \"T\"\nstatus: \"finished\"\n---\n\n"
        );
    }
}
