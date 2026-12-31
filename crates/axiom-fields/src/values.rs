//! Validation of field values.
//!
//! * **Lenient** (saving): every value has the JSON shape of its type: text types hold a
//!   string, numbers a number, booleans a boolean, lists an array, objects an object; `null`
//!   is accepted everywhere. Content rules are not applied, so unfinished work can be saved.
//! * **Strict** (publishing): additionally the content rules: `pattern`, CVSS vector and
//!   version, CWE from the catalogue, date format, number bounds, enum choices, project
//!   members, JSON text and JSON Schema.

use std::fmt;

use fancy_regex::Regex;
use serde_json::Value;

use crate::cvss_syntax::{CvssVersion, detect_version, is_valid_vector};
use crate::cwe;
use crate::field::{Field, FieldType, join};

/// What is wrong with a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IssueKind {
    /// The JSON shape does not fit the field type (the value cannot be rendered).
    WrongType,
    PatternMismatch,
    /// The field's own `pattern` is not a valid regular expression.
    InvalidPattern,
    InvalidCvss,
    CvssVersionMismatch,
    UnknownCwe,
    InvalidDate,
    OutOfRange,
    UnknownChoice,
    UnknownUser,
    InvalidJson,
    SchemaMismatch,
    /// The field's own `schema` is not a valid JSON Schema.
    InvalidSchema,
}

/// One problem with a value, located by its field path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueIssue {
    pub path: String,
    pub kind: IssueKind,
    pub message: String,
}

impl fmt::Display for ValueIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

type UserCheck<'a> = &'a dyn Fn(&str) -> bool;
type CvssCheck<'a> = &'a dyn Fn(&str) -> bool;

/// Validates values against field definitions.
#[derive(Clone, Copy)]
pub struct ValueChecker<'a> {
    strict: bool,
    /// Dates also when it is not strict.
    dates: bool,
    users: Option<UserCheck<'a>>,
    cvss: Option<CvssCheck<'a>>,
    patterns: bool,
    schemas: bool,
}

impl<'a> ValueChecker<'a> {
    /// What can be saved: the shape of every value, and dates.
    pub fn saving() -> Self {
        ValueChecker {
            dates: true,
            ..Self::lenient()
        }
    }

    /// Shape checks only.
    pub fn lenient() -> Self {
        ValueChecker {
            strict: false,
            dates: false,
            users: None,
            cvss: None,
            patterns: true,
            schemas: true,
        }
    }

    /// Shape and content checks (publishing).
    pub fn strict() -> Self {
        ValueChecker {
            strict: true,
            ..Self::saving()
        }
    }

    /// Strict, without `pattern`, `schema` and user checks: used for default values in a
    /// definition.
    pub(crate) fn for_defaults() -> Self {
        ValueChecker {
            strict: true,
            dates: true,
            users: None,
            cvss: None,
            patterns: false,
            schemas: false,
        }
    }

    /// In strict mode, `user` values must satisfy this predicate (for example: is a member of
    /// the project). Without it any text is accepted.
    pub fn with_users(mut self, is_known_user: &'a dyn Fn(&str) -> bool) -> Self {
        self.users = Some(is_known_user);
        self
    }

    /// Replaces the built-in CVSS syntax check (for example with a full CVSS implementation).
    /// The version restriction of `cvss_version` is still checked here.
    pub fn with_cvss(mut self, is_valid: &'a dyn Fn(&str) -> bool) -> Self {
        self.cvss = Some(is_valid);
        self
    }

    pub fn is_strict(&self) -> bool {
        self.strict
    }

    /// Checks a data object against a list of fields. Missing keys count as `null`; keys
    /// without a definition are ignored. `base` prefixes every reported path.
    pub fn check_data(&self, fields: &[Field], data: &Value, base: &str) -> Vec<ValueIssue> {
        let mut out = Vec::new();
        match data {
            Value::Object(m) => {
                for f in fields {
                    let v = m.get(&f.id).unwrap_or(&Value::Null);
                    self.walk(f, v, &join(base, &f.id), &mut out);
                }
            }
            Value::Null => {
                for f in fields {
                    self.walk(f, &Value::Null, &join(base, &f.id), &mut out);
                }
            }
            _ => out.push(issue(base, IssueKind::WrongType, "expected an object")),
        }
        out
    }

    /// Checks one value; `path` is the value's field path.
    pub fn check_value(&self, field: &Field, value: &Value, path: &str) -> Vec<ValueIssue> {
        let mut out = Vec::new();
        self.walk(field, value, path, &mut out);
        out
    }

    fn walk(&self, f: &Field, v: &Value, path: &str, out: &mut Vec<ValueIssue>) {
        if v.is_null() {
            return;
        }
        let t = f.field_type;
        if t.is_text() {
            let Value::String(s) = v else {
                out.push(issue(path, IssueKind::WrongType, "expected text"));
                return;
            };
            if self.dates && t == FieldType::Date && !s.is_empty() && !is_date(s) {
                out.push(issue(
                    path,
                    IssueKind::InvalidDate,
                    "expected a date as YYYY-MM-DD",
                ));
            }
            if self.strict {
                self.text_rules(f, s, path, out);
            }
            return;
        }
        match t {
            FieldType::Number => {
                let Value::Number(n) = v else {
                    out.push(issue(path, IssueKind::WrongType, "expected a number"));
                    return;
                };
                if self.strict {
                    let x = n.as_f64().unwrap_or(f64::NAN);
                    if !x.is_finite() {
                        out.push(issue(
                            path,
                            IssueKind::OutOfRange,
                            "the number is not finite",
                        ));
                    } else if let Some(min) = f.minimum_f64().filter(|m| x < *m) {
                        out.push(issue(
                            path,
                            IssueKind::OutOfRange,
                            format!("must be at least {min}"),
                        ));
                    } else if let Some(max) = f.maximum_f64().filter(|m| x > *m) {
                        out.push(issue(
                            path,
                            IssueKind::OutOfRange,
                            format!("must be at most {max}"),
                        ));
                    }
                }
            }
            FieldType::Boolean => {
                if !v.is_boolean() {
                    out.push(issue(path, IssueKind::WrongType, "expected true or false"));
                }
            }
            FieldType::Json => {
                if self.strict {
                    self.json_rules(f, v, path, out);
                }
            }
            FieldType::Object => {
                let Value::Object(m) = v else {
                    out.push(issue(path, IssueKind::WrongType, "expected an object"));
                    return;
                };
                for p in f.property_list() {
                    let pv = m.get(&p.id).unwrap_or(&Value::Null);
                    self.walk(p, pv, &join(path, &p.id), out);
                }
            }
            FieldType::List => {
                let Value::Array(a) = v else {
                    out.push(issue(path, IssueKind::WrongType, "expected a list"));
                    return;
                };
                if let Some(item) = &f.items {
                    for (i, e) in a.iter().enumerate() {
                        self.walk(item, e, &format!("{path}[{i}]"), out);
                    }
                }
            }
            _ => {}
        }
    }

    fn text_rules(&self, f: &Field, s: &str, path: &str, out: &mut Vec<ValueIssue>) {
        match f.field_type {
            FieldType::String => {
                if let Some(p) = f
                    .pattern
                    .as_deref()
                    .filter(|p| self.patterns && !p.is_empty())
                    && !s.is_empty()
                {
                    let matched = anchored(p).map(|re| re.is_match(s).map_err(Box::new));
                    match matched {
                        Ok(Ok(true)) => {}
                        Ok(Ok(false)) => out.push(issue(
                            path,
                            IssueKind::PatternMismatch,
                            format!("does not match the pattern {p}"),
                        )),
                        Ok(Err(e)) => out.push(issue(
                            path,
                            IssueKind::InvalidPattern,
                            format!("the field's pattern could not be applied: {e}"),
                        )),
                        Err(e) => out.push(issue(
                            path,
                            IssueKind::InvalidPattern,
                            format!("the field's pattern is not a valid regular expression: {e}"),
                        )),
                    }
                }
            }
            FieldType::Cvss => {
                if s.is_empty() || s == "n/a" {
                    return;
                }
                let valid = match self.cvss {
                    Some(check) => check(s),
                    None => is_valid_vector(s),
                };
                if !valid {
                    out.push(issue(
                        path,
                        IssueKind::InvalidCvss,
                        "not a valid CVSS vector (use n/a when no score applies)",
                    ));
                    return;
                }
                if let Some(want) = f
                    .cvss_version
                    .as_deref()
                    .and_then(CvssVersion::from_setting)
                    && detect_version(s) != Some(want)
                {
                    out.push(issue(
                        path,
                        IssueKind::CvssVersionMismatch,
                        format!(
                            "this field expects a {} vector",
                            want.prefix().unwrap_or("CVSS v2")
                        ),
                    ));
                }
            }
            FieldType::Cwe => {
                if !s.is_empty() && cwe::lookup_reference(s).is_none() {
                    out.push(issue(
                        path,
                        IssueKind::UnknownCwe,
                        format!("{s} is not a known CWE (expected CWE-<number>)"),
                    ));
                }
            }
            FieldType::Enum => {
                if !f.choice_values().any(|c| c == s) {
                    out.push(issue(
                        path,
                        IssueKind::UnknownChoice,
                        format!("\"{s}\" is not one of the choices"),
                    ));
                }
            }
            FieldType::User => {
                if let Some(known) = self.users
                    && !s.is_empty()
                    && !known(s)
                {
                    out.push(issue(
                        path,
                        IssueKind::UnknownUser,
                        "the user is not a member of the project",
                    ));
                }
            }
            _ => {}
        }
    }

    fn json_rules(&self, f: &Field, v: &Value, path: &str, out: &mut Vec<ValueIssue>) {
        let parsed;
        let value = match v {
            Value::String(s) if s.trim().is_empty() => return,
            Value::String(s) => match serde_json::from_str::<Value>(s) {
                Ok(p) => {
                    parsed = p;
                    &parsed
                }
                Err(e) => {
                    out.push(issue(
                        path,
                        IssueKind::InvalidJson,
                        format!("not valid JSON: {e}"),
                    ));
                    return;
                }
            },
            other => other,
        };
        if !self.schemas {
            return;
        }
        let Some(schema) = f.schema.as_ref().filter(|s| !s.is_null()) else {
            return;
        };
        match crate::schema::validator(schema) {
            Ok(validator) => {
                if let Some(e) = validator.iter_errors(value).next() {
                    out.push(issue(
                        path,
                        IssueKind::SchemaMismatch,
                        format!("does not match the JSON schema: {e}"),
                    ));
                }
            }
            Err(e) => out.push(issue(
                path,
                IssueKind::InvalidSchema,
                format!("the field's JSON schema is invalid: {e}"),
            )),
        }
    }
}

fn issue(path: &str, kind: IssueKind, message: impl Into<String>) -> ValueIssue {
    ValueIssue {
        path: path.to_string(),
        kind,
        message: message.into(),
    }
}

/// Compiles a `pattern` so that it must match the whole value. Look-around, backreferences
/// and atomic groups are supported (fancy-regex syntax, close to JavaScript and PCRE).
pub fn anchored(pattern: &str) -> Result<Regex, Box<fancy_regex::Error>> {
    Regex::new(&format!("\\A(?:{pattern})\\z")).map_err(Box::new)
}

/// `YYYY-MM-DD` naming a real calendar day.
pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// True when a value counts as not filled in: `null`, blank text, an empty list, or an object
/// whose properties are all empty.
pub fn is_empty_value(field: &Field, value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) if field.field_type == FieldType::Object => field
            .property_list()
            .iter()
            .all(|p| is_empty_value(p, m.get(&p.id).unwrap_or(&Value::Null))),
        _ => false,
    }
}
