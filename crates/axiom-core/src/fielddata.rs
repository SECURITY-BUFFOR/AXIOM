//! Field data of sections, findings and templates: checks when saving, shaping to a definition
//! and moving data to another definition.

use axiom_fields::{Field, FieldType, NormalizeOptions, ValueChecker, ValueIssue, normalize};
use serde_json::{Map, Value, json};

use crate::ApiError;

/// Key of [`crate::projects::Project::extra`] with the values that [`migrate`] replaced.
pub const REPLACED: &str = "replaced_values";

/// Problems that block saving. Content rules (CVSS vectors, patterns, …) only produce warnings
/// when publishing.
pub fn save_issues(fields: &[Field], data: &Value) -> Vec<ValueIssue> {
    ValueChecker::saving().check_data(fields, data, "")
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

/// Fails with [`data_error`] when a field that was `sent` cannot be saved. A value that does not
/// fit and was there before must not stop the change of another one.
pub fn check_for_save(
    fields: &[Field],
    data: &Map<String, Value>,
    sent: &Map<String, Value>,
) -> Result<(), ApiError> {
    let sent: Vec<Field> = fields
        .iter()
        .filter(|f| sent.contains_key(&f.id))
        .cloned()
        .collect();
    let issues = save_issues(&sent, &Value::Object(data.clone()));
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

/// [`defined_only`], taken out of `data`.
pub fn take_defined(fields: &[Field], data: &mut Map<String, Value>) -> Map<String, Value> {
    fields
        .iter()
        .map(|f| (f.id.clone(), data.remove(&f.id).unwrap_or(Value::Null)))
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

/// The default value of a field.
fn default_of(field: &Field) -> Value {
    normalize(
        std::slice::from_ref(field),
        &Value::Object(Map::new()),
        NormalizeOptions::defaults(),
    )
    .remove(&field.id)
    .unwrap_or(Value::Null)
}

fn fits(field: &Field, value: &Value) -> bool {
    ValueChecker::saving()
        .check_value(field, value, &field.id)
        .is_empty()
}

/// `value` as `field` can hold it. What fits stays, also inside of lists and objects, numbers
/// and texts become each other, and everything else becomes the default.
fn fit(field: &Field, value: Value) -> Value {
    if fits(field, &value) {
        return value;
    }
    let made = match (field.field_type, value) {
        (FieldType::Object, Value::Object(mut m)) => {
            for p in field.property_list() {
                if let Some(v) = m.remove(&p.id) {
                    m.insert(p.id.clone(), fit(p, v));
                }
            }
            Value::Object(m)
        }
        (FieldType::List, Value::Array(a)) => match &field.items {
            Some(item) => a.into_iter().map(|v| fit(item, v)).collect(),
            None => Value::Null,
        },
        (FieldType::Number, Value::String(s)) => {
            let s = s.trim();
            let whole = s.parse::<i64>().map(Value::from).ok();
            whole.unwrap_or_else(|| s.parse::<f64>().map_or(Value::Null, Value::from))
        }
        (_, Value::Number(n)) => Value::String(n.to_string()),
        _ => Value::Null,
    };
    if !made.is_null() && fits(field, &made) {
        made
    } else {
        default_of(field)
    }
}

/// Moves data to another definition: shaped like [`shape`], and values that could not be saved
/// in the new fields are made to fit. `kept` remembers, for each such field, what was there
/// (`before`) and what it became (`after`), so that the original comes back when the definition
/// changes again and nobody has written something else.
pub fn migrate(
    fields: &[Field],
    data: &Map<String, Value>,
    kept: &mut Map<String, Value>,
) -> Map<String, Value> {
    let mut out = shape(fields, data);
    for f in fields {
        let now = out.get(&f.id).cloned().unwrap_or(Value::Null);
        let before = match kept.remove(&f.id) {
            Some(k) if k["after"] == now => k["before"].clone(),
            _ => now,
        };
        let after = fit(f, before.clone());
        if after != before {
            let entry = json!({"before": before, "after": after});
            kept.insert(f.id.clone(), entry);
        }
        out.insert(f.id.clone(), after);
    }
    out
}

/// What [`migrate`] kept of one object (`report` or the id of a finding), taken out of the
/// project's `replaced_values`.
pub fn take_kept(extra: &mut Map<String, Value>, object: &str) -> Map<String, Value> {
    match extra.get_mut(REPLACED).and_then(|all| all.get_mut(object)) {
        Some(Value::Object(kept)) => std::mem::take(kept),
        _ => Map::new(),
    }
}

pub fn put_kept(extra: &mut Map<String, Value>, object: &str, kept: Map<String, Value>) {
    let all = extra.entry(REPLACED).or_insert_with(|| json!({}));
    // Up to version 1.1.0 this was a list that nothing read.
    if !all.is_object() {
        *all = json!({});
    }
    if let Value::Object(all) = all {
        all.remove(object);
        if !kept.is_empty() {
            all.insert(object.to_string(), Value::Object(kept));
        }
        if all.is_empty() {
            extra.remove(REPLACED);
        }
    }
}

#[cfg(test)]
mod tests {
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

    fn moved(fields: &[Field], data: Value) -> (Map<String, Value>, Map<String, Value>) {
        let mut kept = Map::new();
        let out = migrate(fields, data.as_object().unwrap(), &mut kept);
        (out, kept)
    }

    #[test]
    fn migration_keeps_removed_and_replaces_incompatible() {
        let fields = vec![
            Field::new("title", FieldType::String, "Title"),
            Field::new("count", FieldType::Number, "Count"),
            Field::new("due", FieldType::Date, "Due"),
        ];
        let data = json!({"title": 7, "count": "seven", "due": "Q3", "gone": "kept"});
        let (out, kept) = moved(&fields, data);
        assert_eq!(out["gone"], "kept");
        assert_eq!(out["title"], "7");
        assert_eq!(out["count"], Value::Null);
        assert_eq!(out["due"], Value::Null);
        assert_eq!(kept["count"], json!({"before": "seven", "after": null}));
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn numbers_and_texts_become_each_other() {
        let number = Field::new("n", FieldType::Number, "N");
        for (text, n) in [
            ("80", json!(80)),
            (" 1.5 ", json!(1.5)),
            ("NaN", Value::Null),
            ("1e999", Value::Null),
            ("", Value::Null),
        ] {
            assert_eq!(fit(&number, json!(text)), n, "“{text}”");
        }
        let text = Field::new("t", FieldType::Markdown, "T");
        assert_eq!(fit(&text, json!(1.5)), "1.5");
        assert_eq!(fit(&text, json!([1])), default_of(&text));
    }

    #[test]
    fn what_was_replaced_is_kept_for_each_object() {
        let mut extra = Map::new();
        extra.insert(REPLACED.into(), json!([{"section": "x", "values": {}}]));
        assert!(take_kept(&mut extra, "report").is_empty(), "an old list");
        let kept = json!({"count": {"before": "seven", "after": null}});
        put_kept(&mut extra, "report", kept.as_object().unwrap().clone());
        assert_eq!(extra[REPLACED]["report"], kept);
        assert_eq!(take_kept(&mut extra, "report"), *kept.as_object().unwrap());
        put_kept(&mut extra, "report", Map::new());
        assert!(!extra.contains_key(REPLACED));
    }
}
