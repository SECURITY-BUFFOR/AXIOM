//! Field data of sections, findings and templates: checks when saving, shaping to a definition
//! and moving data to another definition.

use axiom_fields::{Field, IssueKind, NormalizeOptions, ValueChecker, ValueIssue, normalize};
use serde_json::{Map, Value, json};

use crate::ApiError;

/// Problems that block saving: the JSON shape of every value (lenient check) and malformed
/// dates. Content rules (CVSS vectors, patterns, …) only produce warnings when publishing.
pub fn save_issues(fields: &[Field], data: &Value) -> Vec<ValueIssue> {
    let mut issues = ValueChecker::lenient().check_data(fields, data, "");
    issues.extend(
        ValueChecker::strict()
            .check_data(fields, data, "")
            .into_iter()
            .filter(|i| i.kind == IssueKind::InvalidDate),
    );
    issues
}

/// `{"data": {"<path>": ["<message>"]}}`.
pub fn data_error(issues: &[ValueIssue]) -> ApiError {
    let mut m = Map::new();
    for i in issues {
        let entry = m
            .entry(i.path.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(a) = entry {
            a.push(json!(i.message));
        }
    }
    ApiError::with_body(400, json!({"data": m}))
}

/// Fails with [`data_error`] when the data cannot be saved.
pub fn check_for_save(fields: &[Field], data: &Value) -> Result<(), ApiError> {
    let issues = save_issues(fields, data);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(data_error(&issues))
    }
}

/// Only the defined keys of `data` (missing ones as `null`), in definition order.
pub fn defined_only(fields: &[Field], data: &Map<String, Value>) -> Map<String, Value> {
    fields
        .iter()
        .map(|f| {
            (
                f.id.clone(),
                data.get(&f.id).cloned().unwrap_or(Value::Null),
            )
        })
        .collect()
}

/// `base` with the defined keys of `input` written over it (other input keys are ignored).
pub fn overlay(
    fields: &[Field],
    base: &Map<String, Value>,
    input: &Map<String, Value>,
) -> Map<String, Value> {
    let mut out = base.clone();
    for f in fields {
        if let Some(v) = input.get(&f.id) {
            out.insert(f.id.clone(), v.clone());
        }
    }
    out
}

/// Shapes stored data to `fields`, filling missing values with defaults and keeping keys of
/// fields that are not defined (any more), so data of removed fields is not lost.
pub fn shape(fields: &[Field], data: &Map<String, Value>) -> Map<String, Value> {
    normalize(
        fields,
        &Value::Object(data.clone()),
        NormalizeOptions::defaults().keep_unknown(),
    )
}

/// Moves data to another definition: shaped like [`shape`], and values whose JSON shape does
/// not fit the new field type are replaced by the field's default. The replaced values are
/// returned (`field id → old value`) so the caller can keep them.
pub fn migrate(
    fields: &[Field],
    data: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut out = shape(fields, data);
    let mut replaced = Map::new();
    for f in fields {
        let value = out.get(&f.id).cloned().unwrap_or(Value::Null);
        if !ValueChecker::lenient()
            .check_value(f, &value, &f.id)
            .is_empty()
        {
            replaced.insert(f.id.clone(), value);
            let fresh = normalize(
                std::slice::from_ref(f),
                &Value::Object(Map::new()),
                NormalizeOptions::defaults(),
            );
            out.insert(
                f.id.clone(),
                fresh.get(&f.id).cloned().unwrap_or(Value::Null),
            );
        }
    }
    (out, replaced)
}

#[cfg(test)]
mod tests {
    use axiom_fields::FieldType;

    use super::*;

    #[test]
    fn saving_checks_shape_and_dates_only() {
        let fields = vec![
            Field::new("title", FieldType::String, "Title"),
            Field::new("cvss", FieldType::Cvss, "CVSS"),
            Field::new("start", FieldType::Date, "Start"),
        ];
        assert!(save_issues(&fields, &json!({"title": "x", "cvss": "garbage"})).is_empty());
        assert_eq!(save_issues(&fields, &json!({"title": 5})).len(), 1);
        let issues = save_issues(&fields, &json!({"start": "not-a-date"}));
        assert_eq!(issues[0].path, "start");
    }

    #[test]
    fn migration_keeps_removed_and_replaces_incompatible() {
        let fields = vec![
            Field::new("title", FieldType::String, "Title"),
            Field::new("count", FieldType::Number, "Count"),
        ];
        let data = json!({"title": "t", "count": "seven", "gone": "kept"});
        let (out, replaced) = migrate(&fields, data.as_object().unwrap());
        assert_eq!(out["gone"], "kept");
        assert_eq!(out["count"], Value::Null);
        assert_eq!(replaced["count"], "seven");
    }
}
