//! Order and grouping of findings (spec S07).
//!
//! Findings are JSON objects in one of two shapes:
//! * **raw** (as stored and sent by the API): `{id, created, order, data: {field: value}}`;
//! * **formatted** (report data for templates): the field values at the top level, with
//!   `cvss` as `{score, level, …}`, `enum` as `{value, label}` and `user` as a user object.
//!
//! The same rules are implemented for the browser in `web/app/src/util/findingOrder.ts`; both
//! run the table in `tests/finding_order_cases.json`.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use crate::design::{DesignFields, SortKey, SortOrder};
use crate::field::{Field, FieldType};

/// Pseudo field: the finding's level, usable for ordering and grouping even when the design
/// has no field of that name.
pub const SEVERITY: &str = "severity";

/// A group of findings with its label (`""` when the design does not group findings).
#[derive(Clone, Debug, PartialEq)]
pub struct FindingGroup {
    pub label: String,
    pub findings: Vec<Value>,
}

/// How to order findings.
pub struct OrderOptions<'a> {
    /// The project orders findings manually (its "override finding order" flag).
    pub manual: bool,
    /// Display name of a user id (`user` fields in raw findings).
    pub user_name: &'a dyn Fn(&str) -> Option<String>,
}

impl Default for OrderOptions<'_> {
    fn default() -> Self {
        OrderOptions {
            manual: false,
            user_name: &|_| None,
        }
    }
}

/// True when the stored order of the findings decides: the project orders manually, or the
/// design defines no ordering at all.
pub fn is_manual(design: &DesignFields, override_order: bool) -> bool {
    override_order || design.finding_ordering.is_empty()
}

/// Level names as shown in group labels, most severe first.
const LEVEL_LABELS: [(&str, &str); 5] = [
    ("critical", "Critical"),
    ("high", "High"),
    ("medium", "Medium"),
    ("low", "Low"),
    ("info", "Info"),
];

fn level_number(level: &str) -> u8 {
    axiom_cvss::Level::parse(level).map_or(1, |l| l.number())
}

fn level_label(level: &str) -> String {
    LEVEL_LABELS
        .iter()
        .find(|(id, _)| *id == level)
        .map_or_else(|| level.to_string(), |(_, l)| l.to_string())
}

/// The field values of a finding (raw: `data`, formatted: the object itself).
fn values_of(finding: &Value) -> Option<&Map<String, Value>> {
    match finding.get("data") {
        Some(Value::Object(m)) => Some(m),
        _ => finding.as_object(),
    }
}

fn cvss_score(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => axiom_cvss::final_score_of(s),
        Value::Object(m) => m.get("score").and_then(Value::as_f64),
        _ => None,
    }
}

/// The finding's level: the `severity` enum value when the design has such a field and it
/// holds a level name, otherwise the level of the `cvss` score.
pub fn finding_level(design: &DesignFields, finding: &Value) -> String {
    let vals = values_of(finding);
    let get = |k: &str| vals.and_then(|m| m.get(k));
    if design
        .finding_field(SEVERITY)
        .is_some_and(|f| f.field_type == FieldType::Enum)
    {
        let sev = match get(SEVERITY) {
            Some(Value::String(s)) => Some(s.as_str()),
            Some(Value::Object(m)) => m.get("value").and_then(Value::as_str),
            _ => None,
        };
        if let Some(s) = sev.filter(|s| axiom_cvss::Level::parse(s).is_some()) {
            return s.to_string();
        }
    }
    if let Some(Value::Object(m)) = get("cvss")
        && let Some(l) = m.get("level").and_then(Value::as_str)
        && axiom_cvss::Level::parse(l).is_some()
    {
        return l.to_string();
    }
    let score = get("cvss").and_then(cvss_score);
    axiom_cvss::Level::for_score(score).as_str().to_string()
}

/// A comparable value. `Missing` sorts after everything in ascending order.
#[derive(Clone, Debug, PartialEq)]
enum Key {
    Num(f64),
    Bool(bool),
    Text(String),
    Missing,
}

fn cmp_asc(a: &Key, b: &Key) -> Ordering {
    match (a, b) {
        (Key::Missing, Key::Missing) => Ordering::Equal,
        (Key::Missing, _) => Ordering::Greater,
        (_, Key::Missing) => Ordering::Less,
        (Key::Num(x), Key::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Key::Bool(x), Key::Bool(y)) => x.cmp(y),
        // As browsers do: characters beyond U+FFFF come before some of those below.
        (Key::Text(x), Key::Text(y)) => x.encode_utf16().cmp(y.encode_utf16()),
        // Mixed kinds only occur with malformed data: numbers, then booleans, then text.
        (Key::Num(_), _) => Ordering::Less,
        (_, Key::Num(_)) => Ordering::Greater,
        (Key::Bool(_), _) => Ordering::Less,
        (_, Key::Bool(_)) => Ordering::Greater,
    }
}

fn cmp_dir(a: &Key, b: &Key, order: SortOrder) -> Ordering {
    match order {
        SortOrder::Asc => cmp_asc(a, b),
        SortOrder::Desc => cmp_asc(a, b).reverse(),
    }
}

fn text_key(s: &str) -> Key {
    if s.is_empty() {
        Key::Missing
    } else {
        Key::Text(s.to_lowercase())
    }
}

fn user_display(v: &Value, opts: &OrderOptions) -> Option<String> {
    match v {
        Value::String(id) if !id.is_empty() => {
            Some((opts.user_name)(id).unwrap_or_else(|| id.clone()))
        }
        Value::Object(m) => m
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| m.get("username").and_then(Value::as_str))
            .map(str::to_string),
        _ => None,
    }
}

fn enum_value(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s),
        Value::Object(m) => m
            .get("value")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// The sort key of one finding for one field.
fn key_of(design: &DesignFields, field_id: &str, finding: &Value, opts: &OrderOptions) -> Key {
    let field = design.finding_field(field_id);
    if field.is_none() && field_id == SEVERITY {
        return Key::Num(level_number(&finding_level(design, finding)) as f64);
    }
    let Some(field) = field else {
        return Key::Missing;
    };
    let v = values_of(finding)
        .and_then(|m| m.get(field_id))
        .unwrap_or(&Value::Null);
    value_key(field, v, opts)
}

fn value_key(field: &Field, v: &Value, opts: &OrderOptions) -> Key {
    match field.field_type {
        // No score is the lowest score.
        FieldType::Cvss => Key::Num(cvss_score(v).unwrap_or(-1.0)),
        FieldType::Number => v.as_f64().map_or(Key::Missing, Key::Num),
        FieldType::Boolean => v.as_bool().map_or(Key::Missing, Key::Bool),
        FieldType::Date => match v.as_str() {
            Some(s) if !s.is_empty() => Key::Text(s.to_string()),
            _ => Key::Missing,
        },
        FieldType::Enum => match enum_value(v) {
            Some(val) => {
                let pos = field
                    .choice_values()
                    .position(|c| c == val)
                    .unwrap_or_else(|| field.choice_values().count());
                Key::Num(pos as f64)
            }
            None => Key::Missing,
        },
        FieldType::User => user_display(v, opts).map_or(Key::Missing, |n| text_key(&n)),
        FieldType::Object | FieldType::List => Key::Missing,
        _ => match v {
            Value::String(s) => text_key(s),
            Value::Object(m) => m
                .get("value")
                .and_then(Value::as_str)
                .map_or(Key::Missing, text_key),
            Value::Null => Key::Missing,
            other => text_key(&plain_text(other)),
        },
    }
}

fn named(label: &str) -> bool {
    !label.is_empty()
}

/// A value that is no text, as browsers write it: 5.0 is 5.
fn plain_text(v: &Value) -> String {
    match v.as_f64() {
        Some(n) => n.to_string(),
        None => v.to_string(),
    }
}

/// Label of the group a finding belongs to (first grouping spec).
fn group_label(
    design: &DesignFields,
    field_id: &str,
    finding: &Value,
    opts: &OrderOptions,
) -> String {
    let field = design.finding_field(field_id);
    if field.is_none() && field_id == SEVERITY {
        return level_label(&finding_level(design, finding));
    }
    let Some(field) = field else {
        return String::new();
    };
    let v = values_of(finding)
        .and_then(|m| m.get(field_id))
        .unwrap_or(&Value::Null);
    match field.field_type {
        FieldType::Enum => match v {
            Value::Object(m) if m.get("label").and_then(Value::as_str).is_some_and(named) => {
                m["label"].as_str().unwrap_or_default().to_string()
            }
            // A choice without a label has its value as the name.
            _ => enum_value(v)
                .map(|val| {
                    field
                        .choices
                        .iter()
                        .flatten()
                        .find(|c| c.value == val && named(&c.label))
                        .map_or_else(|| val.to_string(), |c| c.label.clone())
                })
                .unwrap_or_default(),
        },
        FieldType::Cvss => {
            let level = match v {
                Value::Object(m) => m.get("level").and_then(Value::as_str).map(str::to_string),
                _ => None,
            }
            .unwrap_or_else(|| {
                axiom_cvss::Level::for_score(cvss_score(v))
                    .as_str()
                    .to_string()
            });
            level_label(&level)
        }
        FieldType::User => user_display(v, opts).unwrap_or_default(),
        _ => match v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            Value::Object(m) => m
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            other => plain_text(other),
        },
    }
}

/// Key used to order the groups: cvss groups by level, everything else like the field.
fn group_key(design: &DesignFields, field_id: &str, finding: &Value, opts: &OrderOptions) -> Key {
    if design
        .finding_field(field_id)
        .is_some_and(|f| f.field_type == FieldType::Cvss)
    {
        let label = group_label(design, field_id, finding, opts);
        let level = LEVEL_LABELS
            .iter()
            .find(|(_, l)| *l == label)
            .map_or("info", |(id, _)| id);
        return Key::Num(level_number(level) as f64);
    }
    key_of(design, field_id, finding, opts)
}

fn stored_order(finding: &Value) -> Key {
    finding
        .get("order")
        .and_then(Value::as_f64)
        .map_or(Key::Missing, Key::Num)
}

fn created_of(finding: &Value) -> Key {
    finding
        .get("created")
        .and_then(Value::as_str)
        .map_or(Key::Missing, |s| Key::Text(s.to_string()))
}

/// Compare two findings by the stored order (manual mode), the ordering specs and creation.
fn compare(
    design: &DesignFields,
    specs: &[SortKey],
    manual: bool,
    a: &Value,
    b: &Value,
    opts: &OrderOptions,
) -> Ordering {
    if manual {
        let o = cmp_asc(&stored_order(a), &stored_order(b));
        if o != Ordering::Equal {
            return o;
        }
    }
    for s in specs {
        let o = cmp_dir(
            &key_of(design, &s.field, a, opts),
            &key_of(design, &s.field, b, opts),
            s.order,
        );
        if o != Ordering::Equal {
            return o;
        }
    }
    cmp_asc(&created_of(a), &created_of(b))
}

/// Groups and orders findings; every finding gets `order` = its 1-based position across the
/// whole output (written at the top level of the finding object).
pub fn arrange_in_groups(
    design: &DesignFields,
    findings: Vec<Value>,
    opts: &OrderOptions,
) -> Vec<FindingGroup> {
    let manual = is_manual(design, opts.manual);
    let mut sorted = findings;
    // Stable sort: equal findings keep their input order.
    sorted.sort_by(|a, b| compare(design, &design.finding_ordering, manual, a, b, opts));

    let grouping = design
        .finding_grouping
        .as_ref()
        .and_then(|g| g.first())
        .cloned();
    let mut groups: Vec<(Key, FindingGroup)> = Vec::new();
    match &grouping {
        None => groups.push((
            Key::Missing,
            FindingGroup {
                label: String::new(),
                findings: sorted,
            },
        )),
        Some(g) => {
            for f in sorted {
                let label = group_label(design, &g.field, &f, opts);
                match groups.iter_mut().find(|(_, grp)| grp.label == label) {
                    Some((_, grp)) => grp.findings.push(f),
                    None => {
                        let key = group_key(design, &g.field, &f, opts);
                        groups.push((
                            key,
                            FindingGroup {
                                label,
                                findings: vec![f],
                            },
                        ));
                    }
                }
            }
            groups.sort_by(|(a, _), (b, _)| cmp_dir(a, b, g.order));
        }
    }
    let mut position = 0u64;
    let mut out: Vec<FindingGroup> = groups.into_iter().map(|(_, g)| g).collect();
    for g in &mut out {
        for f in &mut g.findings {
            position += 1;
            if let Value::Object(m) = f {
                m.insert("order".into(), Value::from(position));
            }
        }
    }
    out
}

/// The findings in output order (groups flattened), each with its new `order`.
pub fn order_findings(
    design: &DesignFields,
    findings: Vec<Value>,
    opts: &OrderOptions,
) -> Vec<Value> {
    arrange_in_groups(design, findings, opts)
        .into_iter()
        .flat_map(|g| g.findings)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        design: Value,
        #[serde(default)]
        manual: bool,
        #[serde(default)]
        users: HashMap<String, String>,
        findings: Vec<Value>,
        /// `[[label, [ids…]], …]`
        expect: Vec<(String, Vec<String>)>,
    }

    fn design_of(v: &Value) -> DesignFields {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/finding_order_cases.json")).unwrap();
        let mut obj = json!({
            "report_sections": [{"id": "other", "label": "Other", "fields": [{"id": "title", "type": "string", "label": "Title"}]}],
            "finding_fields": cases["finding_fields"].clone(),
            "finding_ordering": [],
            "finding_grouping": null,
        });
        for (k, val) in v.as_object().unwrap() {
            obj[k] = val.clone();
        }
        DesignFields::from_design_json(&obj).expect("case design")
    }

    #[test]
    fn shared_cases() {
        let all: Value =
            serde_json::from_str(include_str!("../tests/finding_order_cases.json")).unwrap();
        let cases: Vec<Case> = serde_json::from_value(all["cases"].clone()).unwrap();
        assert!(cases.len() >= 15);
        for c in cases {
            let design = design_of(&c.design);
            let users = c.users.clone();
            let lookup = move |id: &str| users.get(id).cloned();
            let opts = OrderOptions {
                manual: c.manual,
                user_name: &lookup,
            };
            let groups = arrange_in_groups(&design, c.findings.clone(), &opts);
            let got: Vec<(String, Vec<String>)> = groups
                .iter()
                .map(|g| {
                    (
                        g.label.clone(),
                        g.findings
                            .iter()
                            .map(|f| f["id"].as_str().unwrap().to_string())
                            .collect(),
                    )
                })
                .collect();
            assert_eq!(got, c.expect, "case {}", c.name);
            let orders: Vec<u64> = groups
                .iter()
                .flat_map(|g| g.findings.iter().map(|f| f["order"].as_u64().unwrap()))
                .collect();
            assert_eq!(
                orders,
                (1..=orders.len() as u64).collect::<Vec<_>>(),
                "{}",
                c.name
            );
        }
    }

    #[test]
    fn formatted_findings_use_their_scores_and_labels() {
        let design = design_of(&json!({
            "finding_fields": [
                {"id": "title", "type": "string", "label": "Title"},
                {"id": "cvss", "type": "cvss", "label": "CVSS"},
                {"id": "kind", "type": "enum", "label": "Kind", "choices": [{"value": "web", "label": "Web"}, {"value": "net", "label": "Network"}]}
            ],
            "finding_ordering": [{"field": "cvss", "order": "desc"}],
            "finding_grouping": [{"field": "kind", "order": "asc"}],
        }));
        let findings = vec![
            json!({"id": "a", "title": "A", "cvss": {"score": 5.0, "level": "medium"}, "kind": {"value": "net", "label": "Network"}}),
            json!({"id": "b", "title": "B", "cvss": {"score": 9.0, "level": "critical"}, "kind": {"value": "web", "label": "Web"}}),
            json!({"id": "c", "title": "C", "cvss": {"score": 7.0, "level": "high"}, "kind": {"value": "net", "label": "Network"}}),
        ];
        let groups = arrange_in_groups(&design, findings, &OrderOptions::default());
        assert_eq!(groups[0].label, "Web");
        assert_eq!(groups[1].label, "Network");
        assert_eq!(groups[1].findings[0]["id"], "c");
        assert_eq!(groups[1].findings[1]["order"], 3);
    }
}
