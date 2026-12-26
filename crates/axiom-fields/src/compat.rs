//! Compatibility of data between two definitions.

use std::fmt;

use crate::catalogue::Scope;
use crate::design::DesignFields;
use crate::field::{Field, FieldType, join};

/// A field whose data cannot move from the source definition to the target definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incompatibility {
    pub scope: Option<Scope>,
    pub path: String,
    pub reason: String,
}

impl fmt::Display for Incompatibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.scope {
            Some(s) => write!(f, "{} field {}: {}", s.as_str(), self.path, self.reason),
            None => write!(f, "{}: {}", self.path, self.reason),
        }
    }
}

/// Compares the fields both lists have (by id). Fields only in `source` or only in `target`
/// are not reported: their data is kept or filled in by normalisation.
pub fn compare_fields(source: &[Field], target: &[Field]) -> Vec<Incompatibility> {
    let mut out = Vec::new();
    compare_lists(source, target, "", &mut out);
    out
}

fn compare_lists(source: &[Field], target: &[Field], base: &str, out: &mut Vec<Incompatibility>) {
    for a in source {
        if let Some(b) = target.iter().find(|b| b.id == a.id) {
            compare_field(a, b, &join(base, &a.id), out);
        }
    }
}

fn compare_field(a: &Field, b: &Field, path: &str, out: &mut Vec<Incompatibility>) {
    let mut push = |reason: String| {
        out.push(Incompatibility {
            scope: None,
            path: path.to_string(),
            reason,
        })
    };
    if a.field_type != b.field_type {
        push(format!(
            "the type changes from {} to {}",
            a.field_type, b.field_type
        ));
        return;
    }
    match a.field_type {
        FieldType::Enum => {
            let missing: Vec<&str> = a
                .choice_values()
                .filter(|v| !b.choice_values().any(|w| w == *v))
                .collect();
            if !missing.is_empty() {
                push(format!(
                    "the target has no choice for {}",
                    missing
                        .iter()
                        .map(|m| format!("\"{m}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        FieldType::Object => compare_lists(a.property_list(), b.property_list(), path, out),
        FieldType::List => match (&a.items, &b.items) {
            (Some(ia), Some(ib)) => compare_field(ia, ib, &format!("{path}[]"), out),
            (Some(_), None) => push("the target list has no item definition".into()),
            _ => {}
        },
        _ => {}
    }
}

impl DesignFields {
    /// Problems when data written for `self` is used with `target` (report fields compared
    /// across all sections, finding fields separately).
    pub fn compatibility_with(&self, target: &DesignFields) -> Vec<Incompatibility> {
        let mut out = Vec::new();
        let src_report = self.report_field_list();
        let dst_report = target.report_field_list();
        for mut i in compare_fields(&src_report, &dst_report) {
            i.scope = Some(Scope::Report);
            out.push(i);
        }
        for mut i in compare_fields(&self.finding_fields, &target.finding_fields) {
            i.scope = Some(Scope::Finding);
            out.push(i);
        }
        out
    }
}
