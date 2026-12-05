//! Small helpers shared by the builtin plugins.

use axiom_fields::{Field, FieldType};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::manifest::{Backend, BackendKind, Frontend, Hooks, Manifest};
use crate::registry::REPLACED_BY;

/// The manifest of a builtin plugin.
pub fn manifest(
    id: &str,
    name: &str,
    description: &str,
    configuration: Vec<Field>,
    events: &[&str],
    frontend: bool,
) -> Manifest {
    Manifest {
        id: id.parse().expect("valid plugin id"),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        description: description.into(),
        min_axiom_version: None,
        backend: Backend {
            kind: BackendKind::Builtin,
            ..Default::default()
        },
        frontend: Frontend {
            entry: frontend.then(|| "plugin.js".into()),
            static_dir: None,
        },
        configuration,
        hooks: Hooks {
            events: events.iter().map(|e| e.to_string()).collect(),
        },
    }
}

/// A setting shown on the settings page.
pub fn setting(id: &str, ty: FieldType, label: &str, default: Value, help: &str) -> Field {
    let mut f = Field::new(id, ty, label).with_help(help);
    if !default.is_null() {
        f = f.with_default(default);
    }
    f
}

/// A setting of a former plugin name, still read while `replaced_by` is not set. Hidden from
/// the settings page.
pub fn legacy_setting(id: &str, ty: FieldType, replaced_by: &str) -> Field {
    Field::new(id, ty, id)
        .with_help(format!("Deprecated: use {replaced_by}."))
        .with_extra_info("internal", json!(true))
        .with_extra_info(REPLACED_BY, json!(replaced_by))
}

pub fn uuid(id: &str) -> Uuid {
    id.parse().expect("valid plugin id")
}

/// `name` as a file-name friendly slug (lowercase letters, digits and dashes).
pub fn slug(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn slugs() {
        assert_eq!(
            super::slug("Weak TLS: protocol (1.0)!", "x"),
            "weak-tls-protocol-1-0"
        );
        assert_eq!(super::slug("Ünïcode", "x"), "n-code");
        assert_eq!(super::slug("***", "finding"), "finding");
    }
}
