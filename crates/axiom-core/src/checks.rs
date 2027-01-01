//! Checks before publishing a report (spec S08): required fields, invalid values, to-do
//! markers, unfinished statuses and open comments. Errors from the last render are added by
//! the rendering task through [`CheckMessage`] values passed to [`check_project`].

use std::sync::LazyLock;

use axiom_fields::{Field, FieldType, IssueKind, ValueChecker, is_empty_value};
use regex::Regex;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::designs::DesignService;
use crate::projects::{Project, ProjectService};
use crate::reporting::ReportingService;
use crate::{ApiError, AppContext};

/// One message of the check list.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckMessage {
    pub level: Level,
    pub message: String,
    pub details: Option<String>,
    pub location: Location,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Warning,
    Error,
}

/// Where a problem is.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    /// `section`, `finding`, `design` or `report`.
    pub kind: &'static str,
    pub id: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>,
}

impl CheckMessage {
    pub fn json(&self) -> Value {
        json!({
            "level": match self.level { Level::Warning => "warning", Level::Error => "error" },
            "message": self.message,
            "details": self.details,
            "location": {
                "type": self.location.kind,
                "id": self.location.id,
                "name": self.location.name,
                "path": self.location.path,
            },
        })
    }
}

pub const MSG_REQUIRED: &str = "Required field is empty";
pub const MSG_INVALID: &str = "Invalid value";
pub const MSG_TODO: &str = "To-do marker left in the text";
pub const MSG_STATUS: &str = "Not marked as finished";
pub const MSG_COMMENT: &str = "Open comment";

/// How many to-do markers of one field are shown.
const MAX_TODOS: usize = 20;
static TODO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bT[Oo]-?D[Oo]\b").expect("to-do pattern"));
static FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s{0,3}(`{3,}|~{3,})").expect("fence"));

/// Markdown with code blocks and code spans blanked out (same length, so offsets match).
pub fn without_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let trimmed_fence = FENCE.captures(line).map(|c| c[1].to_string());
        match (&fence, trimmed_fence) {
            (None, Some(f)) => {
                fence = Some(f);
                out.push_str(&blank(line));
            }
            (Some(open), Some(f)) if f.starts_with(&open[..1]) && f.len() >= open.len() => {
                fence = None;
                out.push_str(&blank(line));
            }
            (Some(_), _) => out.push_str(&blank(line)),
            (None, None) => {
                if line.starts_with("    ") || line.starts_with('\t') {
                    out.push_str(&blank(line));
                } else {
                    out.push_str(line);
                }
            }
        }
    }
    // Code spans: pairs of equal backtick runs on the remaining text.
    let mut result = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '`' {
            let start = i;
            while i < bytes.len() && bytes[i] == '`' {
                i += 1;
            }
            let run = i - start;
            // Find the closing run of the same length.
            let mut j = i;
            let mut close = None;
            while j < bytes.len() {
                if bytes[j] == '`' {
                    let s = j;
                    while j < bytes.len() && bytes[j] == '`' {
                        j += 1;
                    }
                    if j - s == run {
                        close = Some(j);
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            match close {
                Some(end) => {
                    for c in &bytes[start..end] {
                        result.push(if *c == '\n' { '\n' } else { ' ' });
                    }
                    i = end;
                }
                None => {
                    for c in &bytes[start..i] {
                        result.push(*c);
                    }
                }
            }
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }
    result
}

fn blank(line: &str) -> String {
    line.chars()
        .map(|c| if c == '\n' { '\n' } else { ' ' })
        .collect()
}

/// Text around the first to-do markers outside code.
pub fn todo_snippets(text: &str, markdown: bool) -> Vec<String> {
    let scan = if markdown {
        without_code(text)
    } else {
        text.to_string()
    };
    let chars: Vec<char> = text.chars().collect();
    TODO.find_iter(&scan)
        .take(MAX_TODOS)
        .map(|m| {
            let start = scan[..m.start()].chars().count();
            let end = start + m.as_str().chars().count();
            let from = start.saturating_sub(40);
            let to = (end + 60).min(chars.len());
            let mut s: String = chars[from..to].iter().collect();
            s = s.trim().to_string();
            if from > 0 {
                s = format!("…{s}");
            }
            if to < chars.len() {
                s.push('…');
            }
            s
        })
        .collect()
}

fn join(base: &str, id: &str) -> String {
    if base.is_empty() {
        id.to_string()
    } else {
        format!("{base}.{id}")
    }
}

/// Required-and-empty and to-do checks of one value, recursively.
fn walk(
    field: &Field,
    value: &Value,
    path: &str,
    out: &mut Vec<(String, &'static str, Option<String>)>,
) {
    if field.is_required() && is_empty_value(field, value) {
        out.push((path.to_string(), MSG_REQUIRED, None));
    }
    match field.field_type {
        FieldType::String | FieldType::Markdown => {
            if let Some(text) = value.as_str() {
                for s in todo_snippets(text, field.field_type == FieldType::Markdown) {
                    out.push((path.to_string(), MSG_TODO, Some(s)));
                }
            }
        }
        FieldType::Object => {
            if let Some(m) = value.as_object() {
                for p in field.property_list() {
                    walk(
                        p,
                        m.get(&p.id).unwrap_or(&Value::Null),
                        &join(path, &p.id),
                        out,
                    );
                }
            }
        }
        FieldType::List => {
            if let (Some(items), Some(item)) = (value.as_array(), &field.items) {
                for (i, v) in items.iter().enumerate() {
                    walk(item, v, &format!("{path}[{i}]"), out);
                }
            }
        }
        _ => {}
    }
}

/// Field checks (1–3) of a data object.
pub fn check_data(
    fields: &[Field],
    data: &Map<String, Value>,
    members: &[Uuid],
    location: &Location,
) -> Vec<CheckMessage> {
    let mut found = Vec::new();
    for f in fields {
        walk(
            f,
            data.get(&f.id).unwrap_or(&Value::Null),
            &f.id,
            &mut found,
        );
    }
    let mut out: Vec<CheckMessage> = found
        .into_iter()
        .map(|(path, message, details)| CheckMessage {
            level: Level::Warning,
            message: message.to_string(),
            details,
            location: Location {
                path: Some(path),
                ..location.clone()
            },
        })
        .collect();
    let is_member = |id: &str| Uuid::parse_str(id).is_ok_and(|u| members.contains(&u));
    let checker = ValueChecker::strict().with_users(&is_member);
    for issue in checker.check_data(fields, &Value::Object(data.clone()), "") {
        out.push(CheckMessage {
            level: if issue.kind == IssueKind::WrongType {
                Level::Error
            } else {
                Level::Warning
            },
            message: MSG_INVALID.to_string(),
            details: Some(issue.message.clone()),
            location: Location {
                path: Some(issue.path.clone()),
                ..location.clone()
            },
        });
    }
    out
}

fn status_message(status: &str, location: &Location) -> Option<CheckMessage> {
    (status != "finished").then(|| CheckMessage {
        level: Level::Warning,
        message: MSG_STATUS.to_string(),
        details: Some(format!("Current status: {status}")),
        location: location.clone(),
    })
}

/// Open comments of a project: `(field path, text)`.
async fn open_comments(
    ctx: &AppContext,
    project_id: Uuid,
) -> Result<Vec<(String, String)>, ApiError> {
    crate::comments::open_comments(ctx, project_id).await
}

/// Every check of a project, plus `extra` messages (render errors).
pub async fn check_project(
    ctx: &AppContext,
    p: &Project,
    extra: Vec<CheckMessage>,
) -> Result<Vec<CheckMessage>, ApiError> {
    let design = DesignService::load(ctx, p.row.design_id).await?;
    let fields = design.fields();
    let members = ProjectService::member_ids(ctx, p.id()).await?;
    let sections = ReportingService::load_sections(ctx, p.id()).await?;
    let comments = open_comments(ctx, p.id()).await?;
    let mut out = Vec::new();
    let comment_messages = |prefix: &str, location: &Location| -> Vec<CheckMessage> {
        comments
            .iter()
            .filter_map(|(path, text)| {
                let rest = path.strip_prefix(prefix)?;
                let field_path = rest.strip_prefix("data.").unwrap_or(rest);
                Some(CheckMessage {
                    level: Level::Warning,
                    message: MSG_COMMENT.to_string(),
                    details: Some(text.clone()),
                    location: Location {
                        path: (!field_path.is_empty()).then(|| field_path.to_string()),
                        ..location.clone()
                    },
                })
            })
            .collect()
    };
    for def in &fields.report_sections {
        let Some(s) = sections.iter().find(|s| s.row.section_key == def.id) else {
            continue;
        };
        let loc = Location {
            kind: "section",
            id: Some(def.id.clone()),
            name: Some(def.label.clone()),
            path: None,
        };
        out.extend(check_data(&def.fields, &s.data, &members, &loc));
        out.extend(status_message(&s.row.status, &loc));
        out.extend(comment_messages(&format!("sections.{}.", def.id), &loc));
    }
    let content = ReportingService::content(ctx, p, &design).await?;
    for f in &content.findings {
        let id = f["id"].as_str().unwrap_or_default().to_string();
        let data = f["data"].as_object().cloned().unwrap_or_default();
        let loc = Location {
            kind: "finding",
            id: Some(id.clone()),
            name: data
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            path: None,
        };
        out.extend(check_data(&fields.finding_fields, &data, &members, &loc));
        out.extend(status_message(
            f["status"].as_str().unwrap_or_default(),
            &loc,
        ));
        out.extend(comment_messages(&format!("findings.{id}."), &loc));
    }
    out.extend(extra);
    Ok(out)
}

/// `GET …/check/`: `{messages: [...]}`.
pub async fn check(ctx: &AppContext, caller: &Caller, project_id: Uuid) -> Result<Value, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let render_errors = crate::rendering::check_messages(ctx, &p).await;
    let messages = check_project(ctx, &p, render_errors).await?;
    Ok(json!({"messages": messages.iter().map(CheckMessage::json).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use axiom_fields::Field;

    use super::*;

    fn loc() -> Location {
        Location {
            kind: "finding",
            id: Some("f".into()),
            name: Some("F".into()),
            path: None,
        }
    }

    fn messages(fields: &[Field], data: Value) -> Vec<(String, String)> {
        check_data(fields, data.as_object().unwrap(), &[], &loc())
            .into_iter()
            .map(|m| (m.message, m.location.path.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn todo_markers_outside_code_only() {
        assert_eq!(todo_snippets("Fix this TODO now", true).len(), 1);
        assert_eq!(todo_snippets("To-Do and ToDo", true).len(), 2);
        assert!(todo_snippets("a `TODO` in code", true).is_empty());
        assert!(todo_snippets("```\nTODO\n```\ndone", true).is_empty());
        assert!(todo_snippets("    TODO indented code", true).is_empty());
        assert!(todo_snippets("TODOS and mastodon", true).is_empty());
        assert_eq!(todo_snippets("a `TODO` in code", false).len(), 1);
        // A pasted list of them does not fill the page.
        assert_eq!(todo_snippets(&"TODO ".repeat(1000), true).len(), 20);
    }

    #[test]
    fn required_empty_nested() {
        let contact = Field::object(
            "contact",
            "Contact",
            vec![Field::new("name", FieldType::String, "Name").with_required(true)],
        );
        let fields = vec![
            Field::new("title", FieldType::String, "Title").with_required(true),
            Field::list("contacts", "Contacts", contact),
        ];
        let got = messages(
            &fields,
            json!({"title": "", "contacts": [{"name": "x"}, {"name": ""}]}),
        );
        assert!(got.contains(&(MSG_REQUIRED.into(), "title".into())));
        assert!(got.contains(&(MSG_REQUIRED.into(), "contacts[1].name".into())));
        assert!(!got.contains(&(MSG_REQUIRED.into(), "contacts[0].name".into())));
    }

    #[test]
    fn invalid_values_and_wrong_types() {
        let fields = vec![
            Field::new("cvss", FieldType::Cvss, "CVSS"),
            Field::new("owner", FieldType::User, "Owner"),
            Field::new("title", FieldType::String, "Title"),
        ];
        let msgs = check_data(
            &fields,
            json!({"cvss": "garbage", "owner": "00000000-0000-0000-0000-000000000001", "title": 5})
                .as_object()
                .unwrap(),
            &[],
            &loc(),
        );
        let invalid: Vec<&CheckMessage> =
            msgs.iter().filter(|m| m.message == MSG_INVALID).collect();
        assert_eq!(invalid.len(), 3, "{msgs:?}");
        assert!(
            invalid
                .iter()
                .any(|m| m.level == Level::Error && m.location.path.as_deref() == Some("title"))
        );
        let nested_todo = messages(
            &[Field::list(
                "refs",
                "Refs",
                Field::new("", FieldType::String, ""),
            )],
            json!({"refs": ["ok", "TODO link"]}),
        );
        assert_eq!(
            nested_todo,
            vec![(MSG_TODO.to_string(), "refs[1]".to_string())]
        );
    }

    #[test]
    fn clean_data_has_no_messages() {
        let fields = vec![
            Field::new("title", FieldType::String, "Title").with_required(true),
            Field::new("cvss", FieldType::Cvss, "CVSS"),
        ];
        assert!(messages(&fields, json!({"title": "Done", "cvss": "n/a"})).is_empty());
        assert!(status_message("finished", &loc()).is_none());
        assert!(status_message("in-progress", &loc()).is_some());
    }
}
