//! The data object a template sees (spec S05): formatted report fields, findings in groups
//! (order and groups from S07) and the project members.

use std::collections::HashMap;

use axiom_fields::finding_order::{OrderOptions, arrange_in_groups};
use axiom_fields::{DesignFields, Field, FieldType};
use serde_json::{Map, Value, json};

/// A finding as stored: id, creation time, stored manual position and raw field values.
#[derive(Clone, Debug)]
pub struct RawFinding {
    pub id: String,
    /// RFC 3339 timestamp.
    pub created: String,
    /// Stored manual position (used when the project orders findings manually).
    pub order: i64,
    pub data: Map<String, Value>,
}

/// A project member for `pentesters`: the user object (see [`user_object`]) and role names.
#[derive(Clone, Debug)]
pub struct Pentester {
    pub user: Value,
    pub roles: Vec<String>,
}

/// Everything [`build`] needs.
pub struct ReportInput<'a> {
    pub design: &'a DesignFields,
    /// Raw values of the report fields (all sections merged).
    pub report: &'a Map<String, Value>,
    pub findings: Vec<RawFinding>,
    pub pentesters: Vec<Pentester>,
    /// User objects by user id, for `user` fields.
    pub users: &'a HashMap<String, Value>,
    /// Project id (design id for design previews).
    pub id: String,
    pub created: String,
    pub language: String,
    pub tags: Vec<String>,
    /// The project orders findings manually.
    pub manual_order: bool,
}

/// User object as templates see it.
#[allow(clippy::too_many_arguments)]
pub fn user_object(
    id: &str,
    username: &str,
    name: &str,
    title_before: Option<&str>,
    first_name: Option<&str>,
    middle_name: Option<&str>,
    last_name: Option<&str>,
    title_after: Option<&str>,
    email: Option<&str>,
    phone: Option<&str>,
    mobile: Option<&str>,
) -> Value {
    json!({
        "id": id,
        "username": username,
        "name": name,
        "title_before": title_before,
        "first_name": first_name,
        "middle_name": middle_name,
        "last_name": last_name,
        "title_after": title_after,
        "email": email,
        "phone": phone,
        "mobile": mobile,
    })
}

/// Formats one value by its field definition.
pub fn format_value(field: &Field, value: Option<&Value>, users: &HashMap<String, Value>) -> Value {
    let value = match value {
        Some(Value::Null) | None => None,
        Some(v) => Some(v),
    };
    match field.field_type {
        FieldType::Cvss => {
            let vector = value
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("n/a");
            let mut v = serde_json::to_value(axiom_cvss::assess(vector)).unwrap_or(Value::Null);
            if let Value::Object(m) = &mut v {
                m.insert("vector".into(), Value::String(vector.to_string()));
            }
            v
        }
        FieldType::Cwe => match value.and_then(Value::as_str).map(str::trim) {
            None | Some("") => Value::Null,
            Some(text) => format_cwe(text),
        },
        FieldType::Enum => {
            let raw = value.cloned().unwrap_or(Value::Null);
            let label = match &raw {
                Value::String(s) => field
                    .choices
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .find(|c| c.value == *s)
                    .map(|c| Value::String(c.label.clone()))
                    .unwrap_or_else(|| raw.clone()),
                other => other.clone(),
            };
            json!({"value": raw, "label": label})
        }
        FieldType::User => value
            .and_then(Value::as_str)
            .and_then(|id| users.get(id))
            .cloned()
            .unwrap_or(Value::Null),
        FieldType::Object => {
            let empty = Map::new();
            let obj = value.and_then(Value::as_object).unwrap_or(&empty);
            Value::Object(format_fields(field.property_list(), obj, users))
        }
        FieldType::List => {
            let items = value.and_then(Value::as_array);
            match (items, field.items.as_deref()) {
                (Some(list), Some(item)) => Value::Array(
                    list.iter()
                        .map(|v| format_value(item, Some(v), users))
                        .collect(),
                ),
                (Some(list), None) => Value::Array(list.clone()),
                (None, _) => Value::Array(Vec::new()),
            }
        }
        FieldType::String
        | FieldType::Markdown
        | FieldType::Date
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::Combobox
        | FieldType::Json => value.cloned().unwrap_or(Value::Null),
    }
}

fn format_cwe(text: &str) -> Value {
    let id = axiom_fields::cwe::parse_reference(text);
    let entry = id.and_then(axiom_fields::cwe::lookup);
    match entry {
        Some(e) => {
            let parents: Vec<String> = axiom_fields::cwe::ancestors(e.id)
                .into_iter()
                .map(|p| p.reference())
                .collect();
            json!({
                "value": e.reference(),
                "id": e.id,
                "name": e.name,
                "description": e.description,
                "parent": e.parent.map(|p| format!("CWE-{p}")),
                "parents": parents,
            })
        }
        None => json!({
            "value": text,
            "id": id,
            "name": null,
            "description": null,
            "parent": null,
            "parents": [],
        }),
    }
}

/// Formats every defined field of `values` (missing values use the field default).
pub fn format_fields(
    fields: &[Field],
    values: &Map<String, Value>,
    users: &HashMap<String, Value>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for f in fields {
        let v = values.get(&f.id).or(f.default.as_ref());
        out.insert(f.id.clone(), format_value(f, v, users));
    }
    out
}

/// Role rank for `pentesters`: lead first, then pentester, then the rest.
fn role_rank(roles: &[String]) -> u8 {
    if roles.iter().any(|r| r == "lead") {
        0
    } else if roles.iter().any(|r| r == "pentester") {
        1
    } else {
        2
    }
}

/// `pentesters`: user objects plus `roles`, lead first, then pentester, then the rest, each
/// part by name.
pub fn pentesters(members: Vec<Pentester>) -> Vec<Value> {
    let mut members = members;
    let name = |p: &Pentester| {
        p.user
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase()
    };
    members.sort_by(|a, b| {
        role_rank(&a.roles)
            .cmp(&role_rank(&b.roles))
            .then_with(|| name(a).cmp(&name(b)))
    });
    members
        .into_iter()
        .map(|p| {
            let mut u = match p.user {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            u.insert("roles".into(), json!(p.roles));
            Value::Object(u)
        })
        .collect()
}

/// Builds the data object `{report, finding_groups, pentesters}`.
pub fn build(input: ReportInput<'_>) -> Value {
    let design = input.design;
    let users = input.users;
    let mut report = format_fields(&design.report_field_list(), input.report, users);
    report.insert("id".into(), Value::String(input.id));
    report.insert("created".into(), Value::String(input.created));
    report.insert("language".into(), Value::String(input.language));
    report.insert("tags".into(), json!(input.tags));

    let findings: Vec<Value> = input
        .findings
        .into_iter()
        .map(|f| {
            let mut m = format_fields(&design.finding_fields, &f.data, users);
            m.insert("id".into(), Value::String(f.id));
            m.insert("created".into(), Value::String(f.created));
            m.insert("order".into(), Value::from(f.order));
            Value::Object(m)
        })
        .collect();
    let user_name = |id: &str| {
        users
            .get(id)
            .and_then(|u| u.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let groups = arrange_in_groups(
        design,
        findings,
        &OrderOptions {
            manual: input.manual_order,
            user_name: &user_name,
        },
    );
    json!({
        "report": report,
        "finding_groups": groups
            .into_iter()
            .map(|g| json!({"label": g.label, "findings": g.findings}))
            .collect::<Vec<_>>(),
        "pentesters": pentesters(input.pentesters),
    })
}

/// Raw findings from design preview data: flat field objects (or `{id, data}` objects).
/// Findings without an id get a stable generated one.
pub fn preview_findings(list: &[Value]) -> Vec<RawFinding> {
    list.iter()
        .enumerate()
        .map(|(i, f)| {
            let obj = f.as_object().cloned().unwrap_or_default();
            let data = match obj.get("data") {
                Some(Value::Object(d)) => d.clone(),
                _ => obj.clone(),
            };
            RawFinding {
                id: obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| uuid::Uuid::from_u128(i as u128 + 1).to_string()),
                created: obj
                    .get("created")
                    .and_then(Value::as_str)
                    .unwrap_or("2000-01-01T00:00:00Z")
                    .to_string(),
                order: obj
                    .get("order")
                    .and_then(Value::as_i64)
                    .unwrap_or(i as i64 + 1),
                data,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design() -> DesignFields {
        DesignFields::from_design_json(&json!({
            "report_sections": [
                {"id": "main", "label": "Main", "fields": [
                    {"id": "title", "type": "string", "label": "Title", "default": "Report"},
                    {"id": "owner", "type": "user", "label": "Owner"},
                    {"id": "weak", "type": "cwe", "label": "CWE"},
                    {"id": "window", "type": "object", "label": "Window", "properties": [
                        {"id": "start", "type": "date", "label": "Start"}
                    ]},
                    {"id": "hosts", "type": "list", "label": "Hosts", "items": {"id": "", "type": "string", "label": "Host"}}
                ]}
            ],
            "finding_fields": [
                {"id": "title", "type": "string", "label": "Title"},
                {"id": "cvss", "type": "cvss", "label": "CVSS"},
                {"id": "severity", "type": "enum", "label": "Severity", "choices": [
                    {"value": "high", "label": "High"}, {"value": "low", "label": "Low"}
                ]}
            ],
            "finding_ordering": [{"field": "cvss", "order": "desc"}],
            "finding_grouping": null
        }))
        .unwrap()
    }

    #[test]
    fn formats_values_by_type() {
        let d = design();
        let users = HashMap::from([("u1".to_string(), json!({"id": "u1", "name": "Ann Smith"}))]);
        let data = build(ReportInput {
            design: &d,
            report: json!({"owner": "u1", "weak": "CWE-79", "hosts": ["a", "b"]})
                .as_object()
                .unwrap(),
            findings: preview_findings(&[
                json!({"title": "Low one", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:L/I:N/A:N", "severity": "nope"}),
                json!({"title": "High one", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", "severity": "high"}),
                json!({"title": "No vector"}),
            ]),
            pentesters: vec![],
            users: &users,
            id: "r1".into(),
            created: "2025-01-01T00:00:00Z".into(),
            language: "en-US".into(),
            tags: vec!["x".into()],
            manual_order: false,
        });
        let r = &data["report"];
        assert_eq!(r["title"], "Report");
        assert_eq!(r["owner"]["name"], "Ann Smith");
        assert_eq!(r["weak"]["id"], 79);
        assert_eq!(r["weak"]["value"], "CWE-79");
        assert!(
            r["weak"]["name"]
                .as_str()
                .unwrap()
                .contains("Web Page Generation")
        );
        assert_eq!(r["window"], json!({"start": null}));
        assert_eq!(r["hosts"], json!(["a", "b"]));
        assert_eq!(r["language"], "en-US");
        assert_eq!(r["tags"], json!(["x"]));
        let groups = data["finding_groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["label"], "");
        let f = groups[0]["findings"].as_array().unwrap();
        assert_eq!(f[0]["title"], "High one");
        assert_eq!(f[0]["order"], 1);
        assert_eq!(f[0]["cvss"]["level"], "critical");
        assert_eq!(f[0]["cvss"]["level_number"], 5);
        assert_eq!(f[0]["cvss"]["version"], "CVSS:3.1");
        assert_eq!(f[0]["severity"], json!({"value": "high", "label": "High"}));
        assert_eq!(f[1]["severity"], json!({"value": "nope", "label": "nope"}));
        assert_eq!(f[2]["title"], "No vector");
        assert_eq!(f[2]["cvss"]["score"], Value::Null);
        assert_eq!(f[2]["cvss"]["level"], "info");
        assert_eq!(f[2]["cvss"]["vector"], "n/a");
        assert_eq!(f[2]["order"], 3);
    }

    #[test]
    fn pentesters_lead_first_then_by_name() {
        let p = |name: &str, roles: &[&str]| Pentester {
            user: json!({"name": name}),
            roles: roles.iter().map(|s| s.to_string()).collect(),
        };
        let out = pentesters(vec![
            p("zed", &["reviewer"]),
            p("Bob", &["pentester"]),
            p("amy", &["pentester"]),
            p("Lea", &["pentester", "lead"]),
        ]);
        let names: Vec<&str> = out.iter().map(|u| u["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Lea", "amy", "Bob", "zed"]);
        assert_eq!(out[0]["roles"], json!(["pentester", "lead"]));
    }
}
