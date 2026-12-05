//! The field model and its JSON representation.
//!
//! A [`Field`] is read from and written to a JSON object. Keys this module does not know are
//! kept in [`Field::unknown`] and written back unchanged. Optional keys remember whether they
//! were present with a `null` value, so a definition read and written again keeps its shape.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Number, Value};

use crate::error::DefinitionError;

/// The data type of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldType {
    String,
    Markdown,
    Cvss,
    Cwe,
    Date,
    Number,
    Boolean,
    Enum,
    Combobox,
    User,
    Json,
    Object,
    List,
}

impl FieldType {
    /// Every type, in the order of the specification.
    pub const ALL: [FieldType; 13] = [
        FieldType::String,
        FieldType::Markdown,
        FieldType::Cvss,
        FieldType::Cwe,
        FieldType::Date,
        FieldType::Number,
        FieldType::Boolean,
        FieldType::Enum,
        FieldType::Combobox,
        FieldType::User,
        FieldType::Json,
        FieldType::Object,
        FieldType::List,
    ];

    /// The name used in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            FieldType::String => "string",
            FieldType::Markdown => "markdown",
            FieldType::Cvss => "cvss",
            FieldType::Cwe => "cwe",
            FieldType::Date => "date",
            FieldType::Number => "number",
            FieldType::Boolean => "boolean",
            FieldType::Enum => "enum",
            FieldType::Combobox => "combobox",
            FieldType::User => "user",
            FieldType::Json => "json",
            FieldType::Object => "object",
            FieldType::List => "list",
        }
    }

    /// Parses a JSON type name.
    pub fn from_name(name: &str) -> Option<FieldType> {
        FieldType::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// Types whose value is a piece of text (or null).
    pub fn is_text(self) -> bool {
        matches!(
            self,
            FieldType::String
                | FieldType::Markdown
                | FieldType::Cvss
                | FieldType::Cwe
                | FieldType::Date
                | FieldType::Enum
                | FieldType::Combobox
                | FieldType::User
        )
    }

    /// Types that contain other fields.
    pub fn is_container(self) -> bool {
        matches!(self, FieldType::Object | FieldType::List)
    }
}

impl fmt::Display for FieldType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a field comes from. Derived from the catalogue, see [`crate::catalogue`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Origin {
    Core,
    Predefined,
    #[default]
    Custom,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Core => "core",
            Origin::Predefined => "predefined",
            Origin::Custom => "custom",
        }
    }

    pub fn from_name(name: &str) -> Option<Origin> {
        match name {
            "core" => Some(Origin::Core),
            "predefined" => Some(Origin::Predefined),
            "custom" => Some(Origin::Custom),
            _ => None,
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One choice of an `enum` field.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub label: String,
    /// Keys other than `value` and `label`, kept as they were.
    pub unknown: Map<String, Value>,
}

impl Choice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Choice {
            value: value.into(),
            label: label.into(),
            unknown: Map::new(),
        }
    }

    fn from_json(v: &Value, path: &str) -> Result<Choice, DefinitionError> {
        let obj = v
            .as_object()
            .ok_or_else(|| DefinitionError::new(path, "a choice must be an object"))?;
        let value = match obj.get("value") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(_) => {
                return Err(DefinitionError::new(
                    format!("{path}.value"),
                    "the choice value must be text",
                ));
            }
        };
        let label = match obj.get("label") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(_) => {
                return Err(DefinitionError::new(
                    format!("{path}.label"),
                    "the choice label must be text",
                ));
            }
        };
        let unknown = obj
            .iter()
            .filter(|(k, _)| k.as_str() != "value" && k.as_str() != "label")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Ok(Choice {
            value,
            label,
            unknown,
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("value".into(), Value::String(self.value.clone()));
        m.insert("label".into(), Value::String(self.label.clone()));
        for (k, v) in &self.unknown {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }
}

/// Keys of a field object handled by [`Field`] (everything else is kept as unknown).
const KNOWN_KEYS: [&str; 18] = [
    "id",
    "type",
    "label",
    "help_text",
    "origin",
    "default",
    "required",
    "spellcheck",
    "pattern",
    "cvss_version",
    "choices",
    "suggestions",
    "minimum",
    "maximum",
    "schema",
    "properties",
    "items",
    "extra_info",
];

/// A field definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Identifier; empty for the element description (`items`) of a list.
    pub id: String,
    pub field_type: FieldType,
    pub label: String,
    pub help_text: Option<String>,
    pub origin: Origin,
    /// Default value; `None` when absent or `null`.
    pub default: Option<Value>,
    pub required: Option<bool>,
    pub spellcheck: Option<bool>,
    pub pattern: Option<String>,
    /// `CVSS:4.0`, `CVSS:3.1`, `CVSS:3.0`; `None` allows every version.
    pub cvss_version: Option<String>,
    pub choices: Option<Vec<Choice>>,
    pub suggestions: Option<Vec<String>>,
    pub minimum: Option<Number>,
    pub maximum: Option<Number>,
    /// JSON Schema for `json` fields.
    pub schema: Option<Value>,
    pub properties: Option<Vec<Field>>,
    pub items: Option<Box<Field>>,
    /// Free-form object, kept as it is.
    pub extra_info: Option<Value>,
    /// Keys this model does not know, written back unchanged.
    pub unknown: Map<String, Value>,
    /// Optional keys that were present with a `null` value.
    explicit_nulls: Vec<&'static str>,
}

impl Field {
    /// A field with only the mandatory parts set.
    pub fn new(id: impl Into<String>, field_type: FieldType, label: impl Into<String>) -> Self {
        Field {
            id: id.into(),
            field_type,
            label: label.into(),
            help_text: None,
            origin: Origin::Custom,
            default: None,
            required: None,
            spellcheck: None,
            pattern: None,
            cvss_version: None,
            choices: None,
            suggestions: None,
            minimum: None,
            maximum: None,
            schema: None,
            properties: None,
            items: None,
            extra_info: None,
            unknown: Map::new(),
            explicit_nulls: Vec::new(),
        }
    }

    /// A list field whose elements are described by `item`.
    pub fn list(id: impl Into<String>, label: impl Into<String>, item: Field) -> Self {
        let mut f = Field::new(id, FieldType::List, label);
        f.items = Some(Box::new(item));
        f
    }

    /// An object field with the given properties.
    pub fn object(id: impl Into<String>, label: impl Into<String>, properties: Vec<Field>) -> Self {
        let mut f = Field::new(id, FieldType::Object, label);
        f.properties = Some(properties);
        f
    }

    /// An enum field with the given `(value, label)` choices.
    pub fn choice(
        id: impl Into<String>,
        label: impl Into<String>,
        choices: &[(&str, &str)],
    ) -> Self {
        let mut f = Field::new(id, FieldType::Enum, label);
        f.choices = Some(choices.iter().map(|(v, l)| Choice::new(*v, *l)).collect());
        f
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help_text = Some(help.into());
        self
    }

    pub fn with_default(mut self, default: Value) -> Self {
        self.default = (!default.is_null()).then_some(default);
        self
    }

    pub fn with_required(mut self, required: bool) -> Self {
        self.required = Some(required);
        self
    }

    pub fn with_spellcheck(mut self, spellcheck: bool) -> Self {
        self.spellcheck = Some(spellcheck);
        self
    }

    pub fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }

    /// Sets one key of `extra_info` (creating the object when needed).
    pub fn with_extra_info(mut self, key: &str, value: Value) -> Self {
        self.set_extra_info(key, value);
        self
    }

    /// Sets one key of `extra_info` (creating the object when needed).
    pub fn set_extra_info(&mut self, key: &str, value: Value) {
        if !matches!(self.extra_info, Some(Value::Object(_))) {
            self.extra_info = Some(Value::Object(Map::new()));
        }
        if let Some(Value::Object(m)) = &mut self.extra_info {
            m.insert(key.to_string(), value);
        }
    }

    /// Reads one key of `extra_info`.
    pub fn extra_info_value(&self, key: &str) -> Option<&Value> {
        self.extra_info.as_ref()?.as_object()?.get(key)
    }

    /// `required` with `false` when absent.
    pub fn is_required(&self) -> bool {
        self.required.unwrap_or(false)
    }

    /// Values of the enum choices (empty for other types).
    pub fn choice_values(&self) -> impl Iterator<Item = &str> {
        self.choices.iter().flatten().map(|c| c.value.as_str())
    }

    /// Properties of an object field (empty for other types).
    pub fn property_list(&self) -> &[Field] {
        self.properties.as_deref().unwrap_or(&[])
    }

    /// A property of an object field by id.
    pub fn property(&self, id: &str) -> Option<&Field> {
        self.property_list().iter().find(|p| p.id == id)
    }

    /// `minimum` as a float.
    pub fn minimum_f64(&self) -> Option<f64> {
        self.minimum.as_ref().and_then(Number::as_f64)
    }

    /// `maximum` as a float.
    pub fn maximum_f64(&self) -> Option<f64> {
        self.maximum.as_ref().and_then(Number::as_f64)
    }

    /// Reads a field from its JSON object. `path` is used in error messages.
    pub fn from_json(v: &Value, path: &str) -> Result<Field, DefinitionError> {
        Self::parse(v, path, false)
    }

    /// Like [`Field::from_json`], also accepting the v1 shape where `properties` is an object
    /// keyed by property id and nested fields have no `id` key.
    pub fn from_json_v1(v: &Value, path: &str) -> Result<Field, DefinitionError> {
        Self::parse(v, path, true)
    }

    fn parse(v: &Value, path: &str, v1: bool) -> Result<Field, DefinitionError> {
        let obj = v
            .as_object()
            .ok_or_else(|| DefinitionError::new(path, "a field must be an object"))?;
        let at = |key: &str| join(path, key);
        let mut nulls: Vec<&'static str> = Vec::new();

        let id = match obj.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(_) => return Err(DefinitionError::new(at("id"), "the id must be text")),
        };
        let field_type = match obj.get("type") {
            Some(Value::String(s)) => FieldType::from_name(s).ok_or_else(|| {
                DefinitionError::new(at("type"), format!("unknown field type \"{s}\""))
            })?,
            Some(Value::Null) | None => {
                return Err(DefinitionError::new(at("type"), "the type is missing"));
            }
            Some(_) => return Err(DefinitionError::new(at("type"), "the type must be text")),
        };
        let label = match obj.get("label") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(_) => return Err(DefinitionError::new(at("label"), "the label must be text")),
        };
        // The origin is recomputed later; an unknown name is not an error.
        let origin = obj
            .get("origin")
            .and_then(Value::as_str)
            .and_then(Origin::from_name)
            .unwrap_or_default();

        let mut opt = |key: &'static str| -> Option<&Value> {
            match obj.get(key) {
                Some(Value::Null) => {
                    nulls.push(key);
                    None
                }
                other => other,
            }
        };

        let help_text = match opt("help_text") {
            None => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(DefinitionError::new(
                    at("help_text"),
                    "the help text must be text",
                ));
            }
        };
        let default = opt("default").cloned();
        let required = opt_bool(opt("required"), &at("required"))?;
        let spellcheck = opt_bool(opt("spellcheck"), &at("spellcheck"))?;
        let pattern = opt_text(opt("pattern"), &at("pattern"), "the pattern must be text")?;
        let cvss_version = opt_text(
            opt("cvss_version"),
            &at("cvss_version"),
            "the CVSS version must be text",
        )?;
        let choices = match opt("choices") {
            None => None,
            Some(Value::Array(a)) => Some(
                a.iter()
                    .enumerate()
                    .map(|(i, c)| Choice::from_json(c, &format!("{}[{i}]", at("choices"))))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => {
                return Err(DefinitionError::new(
                    at("choices"),
                    "choices must be a list",
                ));
            }
        };
        let suggestions = match opt("suggestions") {
            None => None,
            Some(Value::Array(a)) => Some(
                a.iter()
                    .enumerate()
                    .map(|(i, s)| match s {
                        Value::String(s) => Ok(s.clone()),
                        _ => Err(DefinitionError::new(
                            format!("{}[{i}]", at("suggestions")),
                            "a suggestion must be text",
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => {
                return Err(DefinitionError::new(
                    at("suggestions"),
                    "suggestions must be a list",
                ));
            }
        };
        let minimum = opt_number(opt("minimum"), &at("minimum"))?;
        let maximum = opt_number(opt("maximum"), &at("maximum"))?;
        let schema = opt("schema").cloned();
        let properties = match opt("properties") {
            None => None,
            Some(Value::Array(a)) => Some(
                a.iter()
                    .enumerate()
                    .map(|(i, p)| Field::parse(p, &format!("{}[{i}]", at("properties")), v1))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(Value::Object(m)) if v1 => Some(
                m.iter()
                    .map(|(k, p)| {
                        let mut f = Field::parse(p, &join(&at("properties"), k), v1)?;
                        if f.id.is_empty() {
                            f.id = k.clone();
                        }
                        Ok(f)
                    })
                    .collect::<Result<Vec<_>, DefinitionError>>()?,
            ),
            Some(_) => {
                return Err(DefinitionError::new(
                    at("properties"),
                    "properties must be a list",
                ));
            }
        };
        let items = match opt("items") {
            None => None,
            Some(i @ Value::Object(_)) => Some(Box::new(Field::parse(i, &at("items"), v1)?)),
            Some(_) => {
                return Err(DefinitionError::new(
                    at("items"),
                    "items must be a field object",
                ));
            }
        };
        let extra_info = opt("extra_info").cloned();

        let unknown = obj
            .iter()
            .filter(|(k, _)| !KNOWN_KEYS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        Ok(Field {
            id,
            field_type,
            label,
            help_text,
            origin,
            default,
            required,
            spellcheck,
            pattern,
            cvss_version,
            choices,
            suggestions,
            minimum,
            maximum,
            schema,
            properties,
            items,
            extra_info,
            unknown,
            explicit_nulls: nulls,
        })
    }

    /// Writes the field as a JSON object.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), Value::String(self.id.clone()));
        m.insert(
            "type".into(),
            Value::String(self.field_type.as_str().into()),
        );
        m.insert("label".into(), Value::String(self.label.clone()));
        m.insert("origin".into(), Value::String(self.origin.as_str().into()));
        let mut put = |key: &'static str, v: Option<Value>| match v {
            Some(v) => {
                m.insert(key.into(), v);
            }
            None if self.explicit_nulls.contains(&key) => {
                m.insert(key.into(), Value::Null);
            }
            None => {}
        };
        put("default", self.default.clone());
        put("required", self.required.map(Value::Bool));
        put("help_text", self.help_text.clone().map(Value::String));
        put("spellcheck", self.spellcheck.map(Value::Bool));
        put("pattern", self.pattern.clone().map(Value::String));
        put("cvss_version", self.cvss_version.clone().map(Value::String));
        put(
            "choices",
            self.choices
                .as_ref()
                .map(|c| Value::Array(c.iter().map(Choice::to_json).collect())),
        );
        put(
            "suggestions",
            self.suggestions
                .as_ref()
                .map(|s| Value::Array(s.iter().cloned().map(Value::String).collect())),
        );
        put("minimum", self.minimum.clone().map(Value::Number));
        put("maximum", self.maximum.clone().map(Value::Number));
        put("schema", self.schema.clone());
        put(
            "properties",
            self.properties
                .as_ref()
                .map(|p| Value::Array(p.iter().map(Field::to_json).collect())),
        );
        put("items", self.items.as_ref().map(|i| i.to_json()));
        put("extra_info", self.extra_info.clone());
        for (k, v) in &self.unknown {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }
}

impl Serialize for Field {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Field {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Field::from_json(&v, "").map_err(serde::de::Error::custom)
    }
}

/// Reads a list of fields (`path` names the list in errors).
pub fn fields_from_json(v: &Value, path: &str) -> Result<Vec<Field>, DefinitionError> {
    match v {
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, f)| Field::from_json(f, &format!("{path}[{i}]")))
            .collect(),
        _ => Err(DefinitionError::new(path, "expected a list of fields")),
    }
}

/// Writes a list of fields.
pub fn fields_to_json(fields: &[Field]) -> Value {
    Value::Array(fields.iter().map(Field::to_json).collect())
}

/// `parent.key`, or `key` at the top level.
pub(crate) fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn opt_bool(v: Option<&Value>, path: &str) -> Result<Option<bool>, DefinitionError> {
    match v {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(DefinitionError::new(path, "expected true or false")),
    }
}

fn opt_text(v: Option<&Value>, path: &str, msg: &str) -> Result<Option<String>, DefinitionError> {
    match v {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(DefinitionError::new(path, msg)),
    }
}

fn opt_number(v: Option<&Value>, path: &str) -> Result<Option<Number>, DefinitionError> {
    match v {
        None => Ok(None),
        Some(Value::Number(n)) => Ok(Some(n.clone())),
        Some(_) => Err(DefinitionError::new(path, "expected a number")),
    }
}
