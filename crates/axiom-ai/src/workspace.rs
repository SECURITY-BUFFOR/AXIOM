//! How the project looks to the model.
//!
//! Every object has a short *reference*: `project`, `section:<key>`, `finding:<id>` and
//! `note:<id>`. The model gets an outline of the project (references with titles, states and
//! the field definitions) and opens single items as readable documents (field values as YAML,
//! note text as markdown). Every read goes through the core services as the user, so the
//! model sees exactly what the user may see.
//!
//! The note titled [`INSTRUCTIONS_TITLE`] (top level) and its sub-notes are project
//! instructions for the assistant (see `briefing`); they are not part of the notes shown here.

use std::collections::HashMap;
use std::fmt::Write as _;

use axiom_core::access::Caller;
use axiom_core::designs::DesignService;
use axiom_core::notes::{self, Note, NoteService, Notebook};
use axiom_core::projects::{Project, ProjectService};
use axiom_core::reporting::ReportingService;
use axiom_core::templates::risk_of;
use axiom_core::{ApiError, AppContext};
use axiom_fields::{DesignFields, Field, FieldType};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::yaml::to_yaml;

/// Title of the top-level project note that holds instructions for the assistant.
pub const INSTRUCTIONS_TITLE: &str = "Assistant instructions";

/// Whether a top-level note with this title holds the instructions.
pub fn is_instructions_title(title: &str) -> bool {
    title.trim().eq_ignore_ascii_case(INSTRUCTIONS_TITLE)
}

/// A reference to an object of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Project,
    Section(String),
    Finding(Uuid),
    Note(Uuid),
}

impl ItemRef {
    pub fn parse(text: &str) -> Result<ItemRef, String> {
        let t = text.trim().trim_matches('`');
        if t.eq_ignore_ascii_case("project") {
            return Ok(ItemRef::Project);
        }
        let bad = || {
            format!(
                "\"{text}\" is not a reference. Use project, section:<key>, finding:<id> or note:<id> as shown in the outline."
            )
        };
        let (kind, rest) = t.split_once(':').ok_or_else(bad)?;
        let rest = rest.trim();
        match kind.trim().to_ascii_lowercase().as_str() {
            "section" if !rest.is_empty() => Ok(ItemRef::Section(rest.to_string())),
            "finding" => Uuid::parse_str(rest)
                .map(ItemRef::Finding)
                .map_err(|_| bad()),
            "note" => Uuid::parse_str(rest).map(ItemRef::Note).map_err(|_| bad()),
            _ => Err(bad()),
        }
    }
}

impl std::fmt::Display for ItemRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ItemRef::Project => f.write_str("project"),
            ItemRef::Section(k) => write!(f, "section:{k}"),
            ItemRef::Finding(id) => write!(f, "finding:{id}"),
            ItemRef::Note(id) => write!(f, "note:{id}"),
        }
    }
}

/// The instructions note and the guides below it.
#[derive(Clone, Debug)]
pub struct Instructions {
    pub root: Note,
    pub guides: Vec<Note>,
}

impl Instructions {
    /// The text of the note and the list of the guides. `None` when there is nothing in them.
    pub fn document(&self) -> Option<String> {
        let text = self.root.text.trim();
        if text.is_empty() && self.guides.is_empty() {
            return None;
        }
        let mut out = format!(
            "Project note \"{INSTRUCTIONS_TITLE}\", written by the project team:\n{}\n",
            if text.is_empty() { "(empty)" } else { text }
        );
        if !self.guides.is_empty() {
            out.push_str("\nGuides (read one by its title when it fits the task):\n");
        }
        for g in &self.guides {
            let _ = match first_line(&g.text) {
                line if line.is_empty() => writeln!(out, "* \"{}\"", g.title),
                line => writeln!(out, "* \"{}\": {line}", g.title),
            };
        }
        Some(out)
    }

    /// A guide by title (case-insensitive) or id.
    pub fn guide(&self, key: &str) -> Option<&Note> {
        let k = key.trim();
        let id = Uuid::parse_str(k.trim_start_matches("note:")).ok();
        self.guides
            .iter()
            .find(|g| Some(g.id()) == id || g.title.trim().eq_ignore_ascii_case(k))
    }
}

/// First non-empty line of a text (for lists), shortened.
pub fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    shorten(line.trim_start_matches('#').trim(), 160)
}

pub fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// The project's notes in tree order, without the instructions subtree (returned separately).
pub fn split_notes(all: Vec<Note>) -> (Vec<Note>, Option<Instructions>) {
    let ordered = notes::tree_order(all);
    let Some(root) = ordered
        .iter()
        .find(|n| n.row.parent_id.is_none() && is_instructions_title(&n.title))
        .cloned()
    else {
        return (ordered, None);
    };
    let rows: Vec<(Uuid, Option<Uuid>)> =
        ordered.iter().map(|n| (n.id(), n.row.parent_id)).collect();
    let hidden = notes::subtree_ids(&rows, root.id());
    let (inside, visible): (Vec<Note>, Vec<Note>) =
        ordered.into_iter().partition(|n| hidden.contains(&n.id()));
    let guides = inside
        .into_iter()
        .filter(|n| n.id() != root.id() && !n.is_drawing())
        .collect();
    (visible, Some(Instructions { root, guides }))
}

/// What the tools work on: the project as the user sees it.
pub struct ProjectView<'a> {
    pub ctx: &'a AppContext,
    pub caller: &'a Caller,
    pub project_id: Uuid,
}

impl<'a> ProjectView<'a> {
    pub fn new(ctx: &'a AppContext, caller: &'a Caller, project_id: Uuid) -> Self {
        Self {
            ctx,
            caller,
            project_id,
        }
    }

    pub async fn project(&self) -> Result<Project, ApiError> {
        ProjectService::get_visible(self.ctx, self.caller, self.project_id).await
    }

    pub async fn fields(&self, p: &Project) -> Result<DesignFields, ApiError> {
        Ok(DesignService::load(self.ctx, p.row.design_id)
            .await?
            .fields())
    }

    /// Sections in design order, as the API shows them.
    pub async fn sections(&self) -> Result<Vec<Value>, ApiError> {
        ReportingService::sections(self.ctx, self.caller, self.project_id).await
    }

    /// Findings in report order, as the API shows them.
    pub async fn findings(&self) -> Result<Vec<Value>, ApiError> {
        ReportingService::findings(self.ctx, self.caller, self.project_id).await
    }

    pub async fn notebook(&self, write: bool) -> Result<Notebook, ApiError> {
        NoteService::project_notebook(self.ctx, self.caller, self.project_id, write).await
    }

    /// Visible notes and the instructions.
    pub async fn notes(&self) -> Result<(Vec<Note>, Option<Instructions>), ApiError> {
        let nb = self.notebook(false).await?;
        Ok(split_notes(NoteService::load_all(self.ctx, &nb).await?))
    }

    pub async fn instructions(&self) -> Result<Option<Instructions>, ApiError> {
        Ok(self.notes().await?.1)
    }

    /// One visible note (instruction notes are not found).
    pub async fn note(&self, id: Uuid) -> Result<(Note, Vec<Note>), ApiError> {
        let (all, _) = self.notes().await?;
        let note = all
            .iter()
            .find(|n| n.id() == id)
            .cloned()
            .ok_or_else(ApiError::not_found)?;
        Ok((note, all))
    }

    pub async fn finding(&self, id: Uuid) -> Result<Value, ApiError> {
        self.findings()
            .await?
            .into_iter()
            .find(|f| f["id"] == json!(id))
            .ok_or_else(ApiError::not_found)
    }

    pub async fn section(&self, key: &str) -> Result<Value, ApiError> {
        self.sections()
            .await?
            .into_iter()
            .find(|s| s["id"] == json!(key))
            .ok_or_else(ApiError::not_found)
    }
}

/// Which parts the outline shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlinePart {
    All,
    Sections,
    Findings,
    Notes,
    Fields,
}

impl OutlinePart {
    pub fn parse(s: Option<&str>) -> Result<OutlinePart, String> {
        match s.map(str::trim).unwrap_or("all") {
            "" | "all" => Ok(OutlinePart::All),
            "sections" => Ok(OutlinePart::Sections),
            "findings" => Ok(OutlinePart::Findings),
            "notes" => Ok(OutlinePart::Notes),
            "fields" => Ok(OutlinePart::Fields),
            other => Err(format!(
                "Unknown part \"{other}\": use all, sections, findings, notes or fields."
            )),
        }
    }

    fn has(self, p: OutlinePart) -> bool {
        self == OutlinePart::All || self == p
    }
}

fn title_of(data: &Value) -> String {
    data["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("(untitled)")
        .to_string()
}

fn person(v: &Value) -> Option<String> {
    v.get("name")
        .and_then(Value::as_str)
        .or_else(|| v.get("username").and_then(Value::as_str))
        .map(str::to_string)
}

/// Severity summary of finding data (`high (CVSS 7.5)`).
pub fn severity(data: &Value) -> String {
    let m = data.as_object().cloned().unwrap_or_default();
    match risk_of(&m) {
        (Some(score), level) => format!("{level} (CVSS {score:.1})"),
        (None, level) => level,
    }
}

/// The outline: project facts, sections, findings, notes and field definitions.
pub async fn outline(
    view: &ProjectView<'_>,
    part: OutlinePart,
) -> Result<(String, Value), ApiError> {
    let p = view.project().await?;
    let fields = view.fields(&p).await?;
    let mut out = String::new();
    let mut counts = Map::new();
    let _ = writeln!(
        out,
        "PROJECT \"{}\" [project]\n  language: {} · tags: {} · {}",
        p.name,
        p.row.language,
        if p.row.tags.is_empty() {
            "none".to_string()
        } else {
            p.row.tags.join(", ")
        },
        if p.row.readonly {
            "finished (read-only)"
        } else {
            "in progress (editable)"
        }
    );
    if part.has(OutlinePart::Sections) {
        let sections = view.sections().await?;
        counts.insert("sections".into(), json!(sections.len()));
        let _ = writeln!(out, "\nREPORT SECTIONS ({})", sections.len());
        for s in &sections {
            let ids: Vec<&str> = s["fields"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  section:{} \"{}\" · status {}{} · fields: {}",
                s["id"].as_str().unwrap_or(""),
                s["label"].as_str().unwrap_or(""),
                s["status"].as_str().unwrap_or(""),
                person(&s["assignee"])
                    .map(|n| format!(" · assigned to {n}"))
                    .unwrap_or_default(),
                if ids.is_empty() {
                    "none".to_string()
                } else {
                    ids.join(", ")
                }
            );
        }
    }
    if part.has(OutlinePart::Findings) {
        let findings = view.findings().await?;
        counts.insert("findings".into(), json!(findings.len()));
        let _ = writeln!(out, "\nFINDINGS ({}, in report order)", findings.len());
        if findings.is_empty() {
            let _ = writeln!(out, "  (none yet)");
        }
        for (i, f) in findings.iter().enumerate() {
            let _ = writeln!(
                out,
                "  {}. finding:{} \"{}\" · {} · status {}{}",
                i + 1,
                f["id"].as_str().unwrap_or(""),
                title_of(&f["data"]),
                severity(&f["data"]),
                f["status"].as_str().unwrap_or(""),
                person(&f["assignee"])
                    .map(|n| format!(" · assigned to {n}"))
                    .unwrap_or_default(),
            );
        }
    }
    if part.has(OutlinePart::Notes) {
        let (notes, _) = view.notes().await?;
        counts.insert("notes".into(), json!(notes.len()));
        let _ = writeln!(out, "\nNOTES ({})", notes.len());
        if notes.is_empty() {
            let _ = writeln!(out, "  (none)");
        }
        let depth = note_depths(&notes);
        for n in &notes {
            let d = depth.get(&n.id()).copied().unwrap_or(0);
            let _ = writeln!(
                out,
                "{}note:{} \"{}\"{}",
                "  ".repeat(d + 1),
                n.id(),
                n.title,
                if n.is_drawing() { " (drawing)" } else { "" }
            );
        }
    }
    if part.has(OutlinePart::Fields) {
        let _ = writeln!(out, "\nSECTION FIELDS");
        for s in &fields.report_sections {
            let _ = writeln!(out, "  section:{} \"{}\":", s.id, s.label);
            describe_fields(&mut out, &s.fields, 2);
        }
        let _ = writeln!(out, "\nFINDING FIELDS (every finding has these)");
        describe_fields(&mut out, &fields.finding_fields, 1);
    }
    Ok((out, Value::Object(counts)))
}

fn note_depths(notes: &[Note]) -> HashMap<Uuid, usize> {
    let parents: HashMap<Uuid, Option<Uuid>> =
        notes.iter().map(|n| (n.id(), n.row.parent_id)).collect();
    notes
        .iter()
        .map(|n| {
            let mut d = 0;
            let mut cur = n.row.parent_id;
            while let Some(p) = cur.filter(|p| parents.contains_key(p)) {
                d += 1;
                cur = parents[&p];
                if d > 64 {
                    break;
                }
            }
            (n.id(), d)
        })
        .collect()
}

/// One line per field (nested fields indented): `id: type "Label" (required) choices …`.
pub fn describe_fields(out: &mut String, fields: &[Field], depth: usize) {
    for f in fields {
        let mut line = format!(
            "{}- {}: {} \"{}\"",
            "  ".repeat(depth),
            f.id,
            f.field_type.as_str(),
            f.label
        );
        if f.required == Some(true) {
            line.push_str(" (required)");
        }
        if let Some(choices) = &f.choices {
            let values: Vec<&str> = choices.iter().map(|c| c.value.as_str()).collect();
            let _ = write!(line, " values: {}", values.join(" | "));
        }
        if let Some(v) = &f.cvss_version {
            let _ = write!(line, " (CVSS {v})");
        }
        if let Some(s) = f.suggestions.as_ref().filter(|s| !s.is_empty()) {
            let _ = write!(line, " suggestions: {}", s.join(" | "));
        }
        let _ = writeln!(out, "{line}");
        match f.field_type {
            FieldType::Object => {
                describe_fields(out, f.properties.as_deref().unwrap_or(&[]), depth + 1)
            }
            FieldType::List => {
                if let Some(item) = &f.items {
                    let _ = writeln!(out, "{}  each item:", "  ".repeat(depth));
                    describe_fields(out, std::slice::from_ref(item.as_ref()), depth + 2);
                }
            }
            _ => {}
        }
    }
}

fn keep_fields(data: &Value, only: &[String]) -> Value {
    match (data, only.is_empty()) {
        (Value::Object(m), false) => Value::Object(
            m.iter()
                .filter(|(k, _)| only.iter().any(|o| o == *k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        _ => data.clone(),
    }
}

/// One item as a document: a header and its values. `only`: field ids to include.
pub async fn open_item(
    view: &ProjectView<'_>,
    item: &ItemRef,
    only: &[String],
) -> Result<(String, Value), ApiError> {
    let mut out = String::new();
    match item {
        ItemRef::Project => {
            let p = view.project().await?;
            let members = ProjectService::members(view.ctx, &[p.id()]).await?;
            let members: Vec<Value> = members
                .get(&p.id())
                .map(|ms| {
                    ms.iter()
                        .map(|m| {
                            json!({"name": m.user.name(), "username": m.user.username,
                                   "user_id": m.user.id.to_string(), "roles": m.roles})
                        })
                        .collect()
                })
                .unwrap_or_default();
            let doc = json!({
                "name": p.name,
                "language": p.row.language,
                "tags": p.row.tags,
                "finished": p.row.readonly,
                "created": p.row.created.to_rfc3339(),
                "members": members,
            });
            let _ = writeln!(out, "[project]\n");
            out.push_str(&to_yaml(&doc));
            Ok((
                out,
                json!({"type": "project", "id": p.id(), "title": p.name}),
            ))
        }
        ItemRef::Section(key) => {
            let s = view.section(key).await?;
            let _ = writeln!(
                out,
                "[section:{key}] \"{}\" · status {}{}\n",
                s["label"].as_str().unwrap_or(""),
                s["status"].as_str().unwrap_or(""),
                person(&s["assignee"])
                    .map(|n| format!(" · assigned to {n}"))
                    .unwrap_or_default()
            );
            out.push_str(&to_yaml(&keep_fields(&s["data"], only)));
            Ok((
                out,
                json!({"type": "section", "id": key, "title": s["label"]}),
            ))
        }
        ItemRef::Finding(id) => {
            let f = view.finding(*id).await?;
            let title = title_of(&f["data"]);
            let _ = writeln!(
                out,
                "[finding:{id}] \"{title}\" · {} · status {}{}{}\n",
                severity(&f["data"]),
                f["status"].as_str().unwrap_or(""),
                person(&f["assignee"])
                    .map(|n| format!(" · assigned to {n}"))
                    .unwrap_or_default(),
                f["template"]
                    .as_str()
                    .map(|t| format!(" · from template {t}"))
                    .unwrap_or_default()
            );
            out.push_str(&to_yaml(&keep_fields(&f["data"], only)));
            Ok((out, json!({"type": "finding", "id": id, "title": title})))
        }
        ItemRef::Note(id) => {
            let (n, all) = view.note(*id).await?;
            let children: Vec<String> = all
                .iter()
                .filter(|c| c.row.parent_id == Some(n.id()))
                .map(|c| format!("note:{} \"{}\"", c.id(), c.title))
                .collect();
            let _ = writeln!(out, "[note:{id}] \"{}\"", n.title);
            if let Some(p) = n.row.parent_id {
                let _ = writeln!(out, "parent: note:{p}");
            }
            if let Some(c) = n.row.checked {
                let _ = writeln!(out, "checked: {c}");
            }
            if !children.is_empty() {
                let _ = writeln!(out, "sub-notes: {}", children.join(", "));
            }
            if n.is_drawing() {
                let _ = writeln!(
                    out,
                    "\n(This note is a drawing; its content cannot be read.)"
                );
            } else if n.text.trim().is_empty() {
                let _ = writeln!(out, "\n(empty)");
            } else {
                let _ = writeln!(out, "text (markdown):\n{}", n.text);
            }
            Ok((out, json!({"type": "note", "id": id, "title": n.title})))
        }
    }
}

/// Every string inside `v` with its field path (`a.b[2].c`).
pub fn strings_with_paths<'v>(v: &'v Value, path: String, out: &mut Vec<(String, &'v str)>) {
    match v {
        Value::String(s) => out.push((path, s.as_str())),
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                strings_with_paths(x, format!("{path}[{i}]"), out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                strings_with_paths(x, p, out);
            }
        }
        _ => {}
    }
}

/// A text matcher: plain (case-insensitive) or a regular expression.
pub enum Matcher {
    Plain(String),
    Pattern(regex::Regex),
}

impl Matcher {
    pub fn new(query: &str, pattern: bool) -> Result<Matcher, String> {
        if query.trim().is_empty() {
            return Err("The search text is empty.".into());
        }
        if pattern {
            regex::RegexBuilder::new(query)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build()
                .map(Matcher::Pattern)
                .map_err(|e| format!("Invalid regular expression: {e}"))
        } else {
            Ok(Matcher::Plain(query.to_lowercase()))
        }
    }

    /// Byte range of the first match.
    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        match self {
            Matcher::Pattern(r) => r.find(text).map(|m| (m.start(), m.end())),
            Matcher::Plain(q) => {
                // Lower-casing can change byte lengths: search char-aligned.
                let lower = text.to_lowercase();
                if lower.len() == text.len() {
                    lower.find(q.as_str()).map(|i| (i, i + q.len()))
                } else {
                    text.char_indices().find_map(|(i, _)| {
                        text[i..]
                            .to_lowercase()
                            .starts_with(q.as_str())
                            .then(|| (i, (i + q.len()).min(text.len())))
                    })
                }
            }
        }
    }
}

/// A snippet around a match, on one line.
pub fn snippet(text: &str, (start, end): (usize, usize)) -> String {
    let floor = |mut i: usize| {
        while i > 0 && !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let a = floor(start.saturating_sub(70));
    let b = floor((end + 70).min(text.len()));
    let b = if b < end { floor(end) } else { b };
    let mut s = String::new();
    if a > 0 {
        s.push('…');
    }
    s.push_str(&text[a..b]);
    if b < text.len() {
        s.push('…');
    }
    s.replace(['\n', '\r'], " ")
}

pub const MAX_SEARCH_HITS: usize = 40;

/// Searches sections, findings and notes (`scope`: `all`, `sections`, `findings`, `notes`).
pub async fn search(
    view: &ProjectView<'_>,
    m: &Matcher,
    scope: &str,
) -> Result<(String, usize), ApiError> {
    let mut hits: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut add = |line: String| {
        total += 1;
        if hits.len() < MAX_SEARCH_HITS {
            hits.push(line);
        }
    };
    let all = scope == "all";
    if all || scope == "sections" {
        for s in view.sections().await? {
            let mut strings = Vec::new();
            strings_with_paths(&s["data"], String::new(), &mut strings);
            for (path, text) in strings {
                if let Some(r) = m.find(text) {
                    add(format!(
                        "section:{} {path}: {}",
                        s["id"].as_str().unwrap_or(""),
                        snippet(text, r)
                    ));
                }
            }
        }
    }
    if all || scope == "findings" {
        for f in view.findings().await? {
            let mut strings = Vec::new();
            strings_with_paths(&f["data"], String::new(), &mut strings);
            for (path, text) in strings {
                if let Some(r) = m.find(text) {
                    add(format!(
                        "finding:{} (\"{}\") {path}: {}",
                        f["id"].as_str().unwrap_or(""),
                        title_of(&f["data"]),
                        snippet(text, r)
                    ));
                }
            }
        }
    }
    if all || scope == "notes" {
        let (notes, _) = view.notes().await?;
        for n in notes {
            for (path, text) in [("title", n.title.as_str()), ("text", n.text.as_str())] {
                if let Some(r) = m.find(text) {
                    add(format!(
                        "note:{} (\"{}\") {path}: {}",
                        n.id(),
                        n.title,
                        snippet(text, r)
                    ));
                }
            }
        }
    }
    let mut out = if total == 0 {
        "No matches.".to_string()
    } else {
        format!("{total} match(es):\n{}", hits.join("\n"))
    };
    if total > hits.len() {
        let _ = write!(
            out,
            "\n… {} more not shown; search more precisely.",
            total - hits.len()
        );
    }
    Ok((out, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_round_trip() {
        let id = Uuid::new_v4();
        for r in [
            ItemRef::Project,
            ItemRef::Section("scope".into()),
            ItemRef::Finding(id),
            ItemRef::Note(id),
        ] {
            assert_eq!(ItemRef::parse(&r.to_string()).unwrap(), r);
        }
        assert_eq!(
            ItemRef::parse(&format!(" `Finding:{id}` ")).unwrap(),
            ItemRef::Finding(id)
        );
        assert!(ItemRef::parse("finding:nope").is_err());
        assert!(ItemRef::parse("/project/x").is_err());
    }

    #[test]
    fn matcher_and_snippets() {
        let m = Matcher::new("tls", false).unwrap();
        let text = "The server supports outdated TLS versions.";
        let r = m.find(text).unwrap();
        assert_eq!(&text[r.0..r.1], "TLS");
        assert_eq!(snippet(text, r), text);
        let m = Matcher::new("ver+", true).unwrap();
        assert!(m.find("server").is_some());
        assert!(Matcher::new("(", true).is_err());
        // Case folding that changes byte lengths.
        let m = Matcher::new("straße", false).unwrap();
        assert!(m.find("İ Straße").is_some());
        let doc = json!({"a": ["x", {"b": "y"}], "c": 1});
        let mut v = Vec::new();
        strings_with_paths(&doc, String::new(), &mut v);
        assert_eq!(v, [("a[0]".to_string(), "x"), ("a[1].b".to_string(), "y")]);
    }
}
