//! Shaping data to a definition.

use serde_json::{Map, Value};

use crate::field::{Field, FieldType};

/// What a missing value becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillMode {
    /// The field's default (or `null` when it has none).
    #[default]
    Default,
    /// `null`.
    Empty,
}

/// Options of [`normalize`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct NormalizeOptions {
    pub mode: FillMode,
    /// Keep keys that have no definition (at every level) instead of removing them.
    pub keep_unknown: bool,
}

impl NormalizeOptions {
    pub fn defaults() -> Self {
        NormalizeOptions::default()
    }

    pub fn empty() -> Self {
        NormalizeOptions {
            mode: FillMode::Empty,
            keep_unknown: false,
        }
    }

    pub fn keep_unknown(mut self) -> Self {
        self.keep_unknown = true;
        self
    }
}

/// Returns an object with exactly one key per field (plus unknown keys when asked to keep
/// them).
///
/// * A missing key gets the default (mode [`FillMode::Default`]) or `null`
///   ([`FillMode::Empty`]). Lists become `[]` and objects are built recursively in both modes,
///   unless a list or object field has a default of its own in default mode.
/// * A present key is kept; objects and list elements are normalised recursively. A `null`
///   list becomes `[]` and a `null` object is built like a missing one.
/// * Values whose JSON shape does not fit are kept as they are (validation reports them).
pub fn normalize(fields: &[Field], data: &Value, opts: NormalizeOptions) -> Map<String, Value> {
    let empty = Map::new();
    let src = data.as_object().unwrap_or(&empty);
    let mut out = Map::new();
    for f in fields {
        let v = match src.get(&f.id) {
            Some(v) => normalize_value(f, v, opts),
            None => missing_value(f, opts),
        };
        out.insert(f.id.clone(), v);
    }
    if opts.keep_unknown {
        for (k, v) in src {
            if !out.contains_key(k) {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// Normalises one present value.
pub fn normalize_value(f: &Field, v: &Value, opts: NormalizeOptions) -> Value {
    match (f.field_type, v) {
        (FieldType::Object, Value::Object(_)) => {
            Value::Object(normalize(f.property_list(), v, opts))
        }
        (FieldType::Object, Value::Null) => {
            Value::Object(normalize(f.property_list(), &Value::Null, opts))
        }
        (FieldType::List, Value::Array(a)) => match &f.items {
            Some(item) => Value::Array(a.iter().map(|e| normalize_value(item, e, opts)).collect()),
            None => v.clone(),
        },
        (FieldType::List, Value::Null) => Value::Array(Vec::new()),
        _ => v.clone(),
    }
}

/// The value used for a missing key.
pub fn missing_value(f: &Field, opts: NormalizeOptions) -> Value {
    let default = match opts.mode {
        FillMode::Default => f.default.as_ref().filter(|d| !d.is_null()),
        FillMode::Empty => None,
    };
    match (f.field_type, default) {
        (FieldType::Object | FieldType::List, Some(d)) => normalize_value(f, d, opts),
        (FieldType::Object, None) => {
            Value::Object(normalize(f.property_list(), &Value::Null, opts))
        }
        (FieldType::List, None) => Value::Array(Vec::new()),
        (_, Some(d)) => d.clone(),
        (_, None) => Value::Null,
    }
}
