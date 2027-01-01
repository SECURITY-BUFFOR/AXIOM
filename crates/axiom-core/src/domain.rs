//! Small input helpers shared by the design, template and project services.

use serde_json::{Map, Value};

use crate::{ApiError, AppContext};

/// Ids of the review states (`in-progress`, configured ones, `finished`) plus `deprecated`.
pub fn status_ids(ctx: &AppContext) -> Vec<String> {
    let mut ids: Vec<String> = crate::public_settings::statuses(ctx)
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    if !ids.iter().any(|s| s == "deprecated") {
        ids.push("deprecated".into());
    }
    ids
}

/// A status from the request (`key`), checked against [`status_ids`].
pub fn status_field(
    ctx: &AppContext,
    body: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if status_ids(ctx).contains(s) => Ok(Some(s.clone())),
        Some(_) => Err(ApiError::field(key, "Unknown status.")),
    }
}

/// A report language code from the request.
pub fn language_field(body: &Map<String, Value>, key: &str) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s))
            if crate::languages::LANGUAGES
                .iter()
                .any(|(code, _, _)| code == s) =>
        {
            Ok(Some(s.clone()))
        }
        Some(_) => Err(ApiError::field(key, "Unknown language.")),
    }
}

/// A list of tags: trimmed, non-empty, unique, in input order.
pub fn tags_field(body: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => {
            let mut out: Vec<String> = Vec::new();
            for v in a {
                let Value::String(s) = v else {
                    return Err(ApiError::field(key, "Tags must be text."));
                };
                let s = s.trim();
                if s.chars().count() > 255 {
                    return Err(ApiError::field(key, "A tag is too long."));
                }
                if !s.is_empty() && !out.iter().any(|t| t == s) {
                    out.push(s.to_string());
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(ApiError::field(key, "Expected a list of tags.")),
    }
}

/// An optional text field.
pub fn str_field(body: &Map<String, Value>, key: &str) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ApiError::field(key, "Not a valid string.")),
    }
}

/// An optional boolean field.
pub fn bool_field(body: &Map<String, Value>, key: &str) -> Result<Option<bool>, ApiError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ApiError::field(key, "Must be a valid boolean.")),
    }
}

/// A required, non-empty name (trimmed, at most 255 characters).
pub fn name_field(
    body: &Map<String, Value>,
    key: &str,
    required: bool,
) -> Result<Option<String>, ApiError> {
    match str_field(body, key)? {
        Some(s) if !s.trim().is_empty() => {
            if s.chars().count() > 255 {
                return Err(ApiError::field(key, "At most 255 characters."));
            }
            Ok(Some(s.trim().to_string()))
        }
        Some(_) => Err(ApiError::field(key, "This field may not be blank.")),
        None if required => Err(ApiError::field(key, "This field is required.")),
        None => Ok(None),
    }
}

/// An optional id field (`null` clears it: `Some(None)`).
pub fn id_field(
    body: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<uuid::Uuid>>, ApiError> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => uuid::Uuid::parse_str(s)
            .map(|u| Some(Some(u)))
            .map_err(|_| ApiError::field(key, "Not a valid id.")),
        // A nested object with an id (e.g. an assignee as returned by the API).
        Some(Value::Object(m)) => match m.get("id").and_then(Value::as_str) {
            Some(s) => uuid::Uuid::parse_str(s)
                .map(|u| Some(Some(u)))
                .map_err(|_| ApiError::field(key, "Not a valid id.")),
            None => Err(ApiError::field(key, "Not a valid id.")),
        },
        Some(_) => Err(ApiError::field(key, "Not a valid id.")),
    }
}

/// Absolute URL helper: the scheme and host of the request (`https://axiom.example`).
#[derive(Clone, Debug, Default)]
pub struct Links {
    pub base: String,
}

impl Links {
    pub fn new(base: impl Into<String>) -> Self {
        Links { base: base.into() }
    }
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }
}

/// Gives all texts in `v` the line breaks of the editor. It counts `\r\n` as one character and the
/// server counts two, so the positions of a change would not fit.
pub fn normalize_line_breaks(v: &mut Value) {
    match v {
        Value::String(s) if s.contains("\r\n") => *s = s.replace("\r\n", "\n"),
        Value::Array(items) => items.iter_mut().for_each(normalize_line_breaks),
        Value::Object(map) => map.values_mut().for_each(normalize_line_breaks),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_line_breaks;
    use serde_json::json;

    #[test]
    fn nested_strings_are_normalised() {
        let mut v = json!({
            "title": "a\r\nb",
            "data": {"list": ["x\r\ny\r\n", {"md": "\r\n\r\n"}], "n": 1, "lone": "a\rb"},
        });
        normalize_line_breaks(&mut v);
        assert_eq!(
            v,
            json!({
                "title": "a\nb",
                "data": {"list": ["x\ny\n", {"md": "\n\n"}], "n": 1, "lone": "a\rb"},
            })
        );
    }
}
