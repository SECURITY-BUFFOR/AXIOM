//! Validation of field definitions.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::catalogue::{Scope, catalogue_field, core_fields};
use crate::cvss_syntax::CvssVersion;
use crate::design::DesignFields;
use crate::error::{DefinitionError, DefinitionErrors};
use crate::field::{Field, FieldType, Origin, join};
use crate::values::{ValueChecker, anchored};

/// True when `id` is a valid field or section identifier.
pub fn is_valid_id(id: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-zA-Z_][a-zA-Z0-9_]*$").expect("valid regex"))
        .is_match(id)
}

impl DesignFields {
    /// Checks the definition. Every problem is reported with its location in the design JSON.
    pub fn validate(&self) -> Result<(), DefinitionErrors> {
        let mut errors = Vec::new();

        // Sections and report fields (ids unique across all sections).
        let mut section_ids = HashSet::new();
        let mut report_ids = HashSet::new();
        for (i, s) in self.report_sections.iter().enumerate() {
            let spath = format!("report_sections[{i}]");
            check_id(
                &s.id,
                &join(&spath, "id"),
                &mut section_ids,
                "section",
                &mut errors,
            );
            for (j, f) in s.fields.iter().enumerate() {
                let fpath = format!("{spath}.fields[{j}]");
                check_id(
                    &f.id,
                    &join(&fpath, "id"),
                    &mut report_ids,
                    "field",
                    &mut errors,
                );
                check_field(
                    f,
                    &fpath,
                    catalogue_field(Scope::Report, &f.id),
                    &mut errors,
                );
            }
        }

        let mut finding_ids = HashSet::new();
        for (i, f) in self.finding_fields.iter().enumerate() {
            let fpath = format!("finding_fields[{i}]");
            check_id(
                &f.id,
                &join(&fpath, "id"),
                &mut finding_ids,
                "field",
                &mut errors,
            );
            check_field(
                f,
                &fpath,
                catalogue_field(Scope::Finding, &f.id),
                &mut errors,
            );
        }

        for core in core_fields(Scope::Report) {
            if self.report_field(&core.id).is_none() {
                errors.push(DefinitionError::new(
                    "report_sections",
                    format!("the core report field \"{}\" is missing", core.id),
                ));
            }
        }
        for core in core_fields(Scope::Finding) {
            if self.finding_field(&core.id).is_none() {
                errors.push(DefinitionError::new(
                    "finding_fields",
                    format!("the core finding field \"{}\" is missing", core.id),
                ));
            }
        }

        let sort_lists = [
            ("finding_ordering", Some(&self.finding_ordering)),
            ("finding_grouping", self.finding_grouping.as_ref()),
        ];
        for (key, list) in sort_lists {
            for (i, k) in list.into_iter().flatten().enumerate() {
                // `severity` is the finding's level when the design has no such field (S07).
                if self.finding_field(&k.field).is_none()
                    && k.field != crate::finding_order::SEVERITY
                {
                    errors.push(DefinitionError::new(
                        format!("{key}[{i}].field"),
                        format!("there is no finding field \"{}\"", k.field),
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(DefinitionErrors(errors))
        }
    }
}

/// Fields of the report and of a finding that AXIOM sets itself. A design field with such an id
/// never appears in a report.
const OWN_REPORT_IDS: [&str; 5] = ["id", "created", "language", "tags", "findings"];
const OWN_FINDING_IDS: [&str; 4] = ["id", "created", "order", "data"];

impl DesignFields {
    /// Refuses ids of fields that AXIOM uses itself. Those that `before` has already may stay,
    /// so that designs from older versions can still be changed.
    pub fn check_new_ids(&self, before: Option<&DesignFields>) -> Result<(), DefinitionErrors> {
        let mut errors = Vec::new();
        let mut check = |id: &str, path: String, own: &[&str], known: bool| {
            if own.contains(&id) && !known {
                let message =
                    format!("the id \"{id}\" is used by AXIOM itself, please choose another one");
                errors.push(DefinitionError::new(path, message));
            }
        };
        for (i, s) in self.report_sections.iter().enumerate() {
            for (j, f) in s.fields.iter().enumerate() {
                let known = before.is_some_and(|b| b.report_fields().any(|o| o.id == f.id));
                let path = format!("report_sections[{i}].fields[{j}].id");
                check(&f.id, path, &OWN_REPORT_IDS, known);
            }
        }
        for (i, f) in self.finding_fields.iter().enumerate() {
            let known = before.is_some_and(|b| b.finding_field(&f.id).is_some());
            let path = format!("finding_fields[{i}].id");
            check(&f.id, path, &OWN_FINDING_IDS, known);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(DefinitionErrors(errors))
        }
    }
}

/// Reads and validates the definition part of a design JSON object in one step.
pub fn parse_and_validate(design: &Value) -> Result<DesignFields, DefinitionErrors> {
    let d = DesignFields::from_design_json(design)?;
    d.validate()?;
    Ok(d)
}

/// Validates a plain list of fields (for example settings or plugin configuration): ids,
/// types, choices, nested fields, defaults and patterns. No core fields are required.
pub fn validate_field_list(fields: &[Field], path: &str) -> Result<(), DefinitionErrors> {
    let mut errors = Vec::new();
    let mut ids = HashSet::new();
    for (i, f) in fields.iter().enumerate() {
        let fpath = format!("{path}[{i}]");
        check_id(&f.id, &join(&fpath, "id"), &mut ids, "field", &mut errors);
        check_field(f, &fpath, None, &mut errors);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(DefinitionErrors(errors))
    }
}

fn check_id(
    id: &str,
    path: &str,
    seen: &mut HashSet<String>,
    what: &str,
    errors: &mut Vec<DefinitionError>,
) {
    if id.is_empty() {
        errors.push(DefinitionError::new(
            path,
            format!("the {what} id is missing"),
        ));
    } else if !is_valid_id(id) {
        errors.push(DefinitionError::new(
            path,
            format!(
                "\"{id}\" is not a valid id (letters, digits and _, not starting with a digit)"
            ),
        ));
    } else if !seen.insert(id.to_string()) {
        errors.push(DefinitionError::new(
            path,
            format!("the {what} id \"{id}\" is used twice"),
        ));
    }
}

/// Checks one field and its children. `entry` is the matching catalogue field, if any.
fn check_field(f: &Field, path: &str, entry: Option<&Field>, errors: &mut Vec<DefinitionError>) {
    let err = |key: &str, msg: String| DefinitionError::new(join(path, key), msg);

    if let Some(e) = entry
        && e.field_type != f.field_type
    {
        let kind = if e.origin == Origin::Core {
            "core"
        } else {
            "predefined"
        };
        errors.push(err(
            "type",
            format!(
                "the {kind} field \"{}\" must have type {}, not {}",
                if f.id.is_empty() { &e.id } else { &f.id },
                e.field_type,
                f.field_type
            ),
        ));
    }

    match f.field_type {
        FieldType::Enum => match &f.choices {
            None => errors.push(err("choices", "an enum needs choices".into())),
            Some(c) if c.is_empty() => errors.push(err("choices", "an enum needs choices".into())),
            Some(c) => {
                let mut seen = HashSet::new();
                for (i, choice) in c.iter().enumerate() {
                    let cpath = format!("{}[{i}].value", join(path, "choices"));
                    if choice.value.is_empty() {
                        errors.push(DefinitionError::new(cpath, "the choice value is empty"));
                    } else if !seen.insert(choice.value.as_str()) {
                        errors.push(DefinitionError::new(
                            cpath,
                            format!("the choice value \"{}\" is used twice", choice.value),
                        ));
                    }
                }
            }
        },
        FieldType::List => match &f.items {
            None => errors.push(err("items", "a list needs an items definition".into())),
            Some(items) => {
                let sub = entry.and_then(|e| e.items.as_deref());
                check_field(items, &join(path, "items"), sub, errors);
            }
        },
        FieldType::Object => match &f.properties {
            None => errors.push(err("properties", "an object needs properties".into())),
            Some(p) if p.is_empty() => {
                errors.push(err("properties", "an object needs properties".into()))
            }
            Some(props) => {
                let mut ids = HashSet::new();
                for (i, p) in props.iter().enumerate() {
                    let ppath = format!("{}[{i}]", join(path, "properties"));
                    check_id(&p.id, &join(&ppath, "id"), &mut ids, "property", errors);
                    let sub = entry.and_then(|e| e.property(&p.id));
                    check_field(p, &ppath, sub, errors);
                }
            }
        },
        FieldType::Cvss => {
            if let Some(v) = &f.cvss_version
                && CvssVersion::from_setting(v).is_none()
            {
                errors.push(err(
                    "cvss_version",
                    format!("\"{v}\" is not CVSS:4.0, CVSS:3.1, CVSS:3.0 or null"),
                ));
            }
        }
        FieldType::Number => {
            if let (Some(min), Some(max)) = (f.minimum_f64(), f.maximum_f64())
                && min > max
            {
                errors.push(err(
                    "minimum",
                    "the minimum is larger than the maximum".into(),
                ));
            }
        }
        FieldType::Json => {
            if let Some(schema) = f.schema.as_ref().filter(|s| !s.is_null())
                && let Err(e) = jsonschema::validator_for(schema)
            {
                errors.push(err("schema", format!("not a valid JSON schema: {e}")));
            }
        }
        _ => {}
    }

    if let Some(p) = &f.pattern
        && let Err(e) = anchored(p)
    {
        errors.push(err(
            "pattern",
            format!("not a valid regular expression: {e}"),
        ));
    }

    if let Some(d) = &f.default {
        let problems = ValueChecker::for_defaults().check_value(f, d, "");
        if let Some(first) = problems.first() {
            let at = if first.path.is_empty() {
                String::new()
            } else {
                format!(" at {}", first.path)
            };
            errors.push(err(
                "default",
                format!(
                    "the default does not fit the {} type{at}: {}",
                    f.field_type, first.message
                ),
            ));
        }
    }
}
