//! The field part of a design: report sections, finding fields, ordering and grouping.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::catalogue::{Scope, recompute_origins};
use crate::error::{DefinitionError, DefinitionErrors};
use crate::field::{Field, fields_to_json, join};

/// A section of the report with its fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ReportSection {
    pub id: String,
    pub label: String,
    pub fields: Vec<Field>,
    /// Keys other than `id`, `label` and `fields`, kept as they were.
    pub unknown: Map<String, Value>,
}

impl ReportSection {
    pub fn new(id: impl Into<String>, label: impl Into<String>, fields: Vec<Field>) -> Self {
        ReportSection {
            id: id.into(),
            label: label.into(),
            fields,
            unknown: Map::new(),
        }
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".into(), Value::String(self.id.clone()));
        m.insert("label".into(), Value::String(self.label.clone()));
        m.insert("fields".into(), fields_to_json(&self.fields));
        for (k, v) in &self.unknown {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }
}

/// Sort direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            SortOrder::Asc => "asc",
            SortOrder::Desc => "desc",
        }
    }
}

/// One entry of `finding_ordering` or `finding_grouping`.
#[derive(Clone, Debug, PartialEq)]
pub struct SortKey {
    pub field: String,
    pub order: SortOrder,
    pub unknown: Map<String, Value>,
}

impl SortKey {
    pub fn new(field: impl Into<String>, order: SortOrder) -> Self {
        SortKey {
            field: field.into(),
            order,
            unknown: Map::new(),
        }
    }

    fn from_json(v: &Value, path: &str) -> Result<SortKey, DefinitionError> {
        let obj = v
            .as_object()
            .ok_or_else(|| DefinitionError::new(path, "expected {field, order}"))?;
        let field = obj
            .get("field")
            .and_then(Value::as_str)
            .ok_or_else(|| DefinitionError::new(join(path, "field"), "the field id is missing"))?
            .to_string();
        let order = match obj.get("order").and_then(Value::as_str) {
            Some("asc") | None => SortOrder::Asc,
            Some("desc") => SortOrder::Desc,
            Some(other) => {
                return Err(DefinitionError::new(
                    join(path, "order"),
                    format!("order must be \"asc\" or \"desc\", not \"{other}\""),
                ));
            }
        };
        let unknown = obj
            .iter()
            .filter(|(k, _)| k.as_str() != "field" && k.as_str() != "order")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Ok(SortKey {
            field,
            order,
            unknown,
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("field".into(), Value::String(self.field.clone()));
        m.insert("order".into(), Value::String(self.order.as_str().into()));
        for (k, v) in &self.unknown {
            m.insert(k.clone(), v.clone());
        }
        Value::Object(m)
    }
}

/// The field definitions of a design.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignFields {
    pub report_sections: Vec<ReportSection>,
    pub finding_fields: Vec<Field>,
    pub finding_ordering: Vec<SortKey>,
    pub finding_grouping: Option<Vec<SortKey>>,
}

/// Keys of a design object that hold field definitions (v1 and v2).
const DEFINITION_KEYS_V1: [&str; 2] = ["report_fields", "finding_field_order"];

impl DesignFields {
    /// Reads the definition part of a design object, v1 or v2 (detected from `format` or from
    /// the shape). Origins are recomputed. The result is not validated; call
    /// [`DesignFields::validate`].
    pub fn from_design_json(design: &Value) -> Result<DesignFields, DefinitionErrors> {
        let obj = design
            .as_object()
            .ok_or_else(|| DefinitionError::new("", "a design must be an object"))?;
        let mut d = if is_v1(obj) {
            Self::parse_v1(obj)?
        } else {
            Self::parse_v2(obj)?
        };
        d.recompute_origins();
        Ok(d)
    }

    fn parse_v2(obj: &Map<String, Value>) -> Result<DesignFields, DefinitionErrors> {
        let mut errors = Vec::new();
        let mut report_sections = Vec::new();
        match obj.get("report_sections") {
            None | Some(Value::Null) => {}
            Some(Value::Array(sections)) => {
                for (i, s) in sections.iter().enumerate() {
                    let path = format!("report_sections[{i}]");
                    match parse_section(s, &path, |fv, fpath| match fv {
                        Value::Array(a) => a
                            .iter()
                            .enumerate()
                            .map(|(j, f)| Field::from_json(f, &format!("{fpath}[{j}]")))
                            .collect(),
                        _ => Err(DefinitionError::new(fpath, "expected a list of fields")),
                    }) {
                        Ok(s) => report_sections.push(s),
                        Err(e) => errors.push(e),
                    }
                }
            }
            Some(_) => errors.push(DefinitionError::new(
                "report_sections",
                "expected a list of sections",
            )),
        }
        let mut finding_fields = Vec::new();
        match obj.get("finding_fields") {
            None | Some(Value::Null) => {}
            Some(Value::Array(a)) => {
                for (i, f) in a.iter().enumerate() {
                    match Field::from_json(f, &format!("finding_fields[{i}]")) {
                        Ok(f) => finding_fields.push(f),
                        Err(e) => errors.push(e),
                    }
                }
            }
            Some(_) => errors.push(DefinitionError::new(
                "finding_fields",
                "expected a list of fields",
            )),
        }
        let (finding_ordering, finding_grouping) = parse_sorting(obj, &mut errors);
        if errors.is_empty() {
            Ok(DesignFields {
                report_sections,
                finding_fields,
                finding_ordering,
                finding_grouping,
            })
        } else {
            Err(DefinitionErrors(errors))
        }
    }

    fn parse_v1(obj: &Map<String, Value>) -> Result<DesignFields, DefinitionErrors> {
        let mut errors = Vec::new();
        let keyed = |key: &str, errors: &mut Vec<DefinitionError>| -> Vec<Field> {
            let mut out = Vec::new();
            match obj.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::Object(m)) => {
                    for (id, f) in m {
                        match Field::from_json_v1(f, &join(key, id)) {
                            Ok(mut f) => {
                                f.id = id.clone();
                                out.push(f);
                            }
                            Err(e) => errors.push(e),
                        }
                    }
                }
                Some(_) => errors.push(DefinitionError::new(key, "expected an object keyed by id")),
            }
            out
        };
        let mut report_fields = keyed("report_fields", &mut errors);
        let mut finding_fields = keyed("finding_fields", &mut errors);

        // Sections list field ids; take the fields out of the keyed collection in that order.
        let mut report_sections = Vec::new();
        if let Some(Value::Array(sections)) = obj.get("report_sections") {
            for (i, s) in sections.iter().enumerate() {
                let path = format!("report_sections[{i}]");
                let section = parse_section(s, &path, |fv, fpath| {
                    let ids = fv.as_array().ok_or_else(|| {
                        DefinitionError::new(fpath, "expected a list of field ids")
                    })?;
                    let mut fields = Vec::new();
                    for (j, id) in ids.iter().enumerate() {
                        let id = id.as_str().ok_or_else(|| {
                            DefinitionError::new(format!("{fpath}[{j}]"), "expected a field id")
                        })?;
                        match report_fields.iter().position(|f| f.id == id) {
                            Some(pos) => fields.push(report_fields.remove(pos)),
                            None => {
                                return Err(DefinitionError::new(
                                    format!("{fpath}[{j}]"),
                                    format!("no report field with id \"{id}\""),
                                ));
                            }
                        }
                    }
                    Ok(fields)
                });
                match section {
                    Ok(s) => report_sections.push(s),
                    Err(e) => errors.push(e),
                }
            }
        }
        // Report fields no section mentions are kept in an extra section so they are not lost.
        if !report_fields.is_empty() {
            let mut id = String::from("other");
            while report_sections.iter().any(|s| s.id == id) {
                id.push('_');
            }
            report_sections.push(ReportSection::new(id, "Other", report_fields));
        }

        if let Some(Value::Array(order)) = obj.get("finding_field_order") {
            let mut ordered = Vec::with_capacity(finding_fields.len());
            for id in order.iter().filter_map(Value::as_str) {
                if let Some(pos) = finding_fields.iter().position(|f| f.id == id) {
                    ordered.push(finding_fields.remove(pos));
                }
            }
            ordered.append(&mut finding_fields);
            finding_fields = ordered;
        }

        let (finding_ordering, finding_grouping) = parse_sorting(obj, &mut errors);
        if errors.is_empty() {
            Ok(DesignFields {
                report_sections,
                finding_fields,
                finding_ordering,
                finding_grouping,
            })
        } else {
            Err(DefinitionErrors(errors))
        }
    }

    /// Writes the definition in v2 form into a design object, replacing v1 keys (and a
    /// `format` of `projecttypes/v1` by `projecttypes/v2`).
    pub fn write_into(&self, design: &mut Map<String, Value>) {
        for k in DEFINITION_KEYS_V1 {
            design.remove(k);
        }
        if design.get("format").and_then(Value::as_str) == Some("projecttypes/v1") {
            design.insert("format".into(), Value::String("projecttypes/v2".into()));
        }
        if let Value::Object(m) = self.to_json() {
            for (k, v) in m {
                design.insert(k, v);
            }
        }
    }

    /// The v2 keys `report_sections`, `finding_fields`, `finding_ordering`, `finding_grouping`.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert(
            "report_sections".into(),
            Value::Array(
                self.report_sections
                    .iter()
                    .map(ReportSection::to_json)
                    .collect(),
            ),
        );
        m.insert(
            "finding_fields".into(),
            fields_to_json(&self.finding_fields),
        );
        m.insert(
            "finding_ordering".into(),
            Value::Array(self.finding_ordering.iter().map(SortKey::to_json).collect()),
        );
        m.insert(
            "finding_grouping".into(),
            match &self.finding_grouping {
                Some(g) => Value::Array(g.iter().map(SortKey::to_json).collect()),
                None => Value::Null,
            },
        );
        Value::Object(m)
    }

    /// Recomputes `origin` of every field from the catalogue.
    pub fn recompute_origins(&mut self) {
        for s in &mut self.report_sections {
            recompute_origins(Scope::Report, &mut s.fields);
        }
        recompute_origins(Scope::Finding, &mut self.finding_fields);
    }

    /// All report fields, section by section.
    pub fn report_fields(&self) -> impl Iterator<Item = &Field> {
        self.report_sections.iter().flat_map(|s| s.fields.iter())
    }

    /// A report field by id (any section).
    pub fn report_field(&self, id: &str) -> Option<&Field> {
        self.report_fields().find(|f| f.id == id)
    }

    /// The section that holds a report field.
    pub fn section_of(&self, field_id: &str) -> Option<&ReportSection> {
        self.report_sections
            .iter()
            .find(|s| s.fields.iter().any(|f| f.id == field_id))
    }

    /// A finding field by id.
    pub fn finding_field(&self, id: &str) -> Option<&Field> {
        self.finding_fields.iter().find(|f| f.id == id)
    }

    /// Report fields of all sections as one list (copies).
    pub fn report_field_list(&self) -> Vec<Field> {
        self.report_fields().cloned().collect()
    }
}

impl Serialize for DesignFields {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DesignFields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        DesignFields::from_design_json(&v).map_err(serde::de::Error::custom)
    }
}

/// True for a v1 design object.
///
/// The shape decides when it is clear (`report_fields` present or `finding_fields` keyed by id
/// means v1, a `finding_fields` list means v2); otherwise the `format` key does.
pub fn is_v1(obj: &Map<String, Value>) -> bool {
    if obj.contains_key("report_fields") || obj.get("finding_fields").is_some_and(Value::is_object)
    {
        return true;
    }
    if obj.get("finding_fields").is_some_and(Value::is_array) {
        return false;
    }
    obj.get("format")
        .and_then(Value::as_str)
        .is_some_and(|f| f.ends_with("/v1"))
}

fn parse_section(
    v: &Value,
    path: &str,
    mut fields: impl FnMut(&Value, &str) -> Result<Vec<Field>, DefinitionError>,
) -> Result<ReportSection, DefinitionError> {
    let obj = v
        .as_object()
        .ok_or_else(|| DefinitionError::new(path, "a section must be an object"))?;
    let id = match obj.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(_) => {
            return Err(DefinitionError::new(
                join(path, "id"),
                "the id must be text",
            ));
        }
    };
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let fields = match obj.get("fields") {
        None | Some(Value::Null) => Vec::new(),
        Some(fv) => fields(fv, &join(path, "fields"))?,
    };
    let unknown = obj
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "label" | "fields"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(ReportSection {
        id,
        label,
        fields,
        unknown,
    })
}

fn parse_sorting(
    obj: &Map<String, Value>,
    errors: &mut Vec<DefinitionError>,
) -> (Vec<SortKey>, Option<Vec<SortKey>>) {
    let mut list = |key: &str| -> Option<Vec<SortKey>> {
        match obj.get(key) {
            None | Some(Value::Null) => None,
            Some(Value::Array(a)) => Some(
                a.iter()
                    .enumerate()
                    .filter_map(|(i, e)| {
                        SortKey::from_json(e, &format!("{key}[{i}]"))
                            .map_err(|e| errors.push(e))
                            .ok()
                    })
                    .collect(),
            ),
            Some(_) => {
                errors.push(DefinitionError::new(
                    key,
                    "expected a list of {field, order}",
                ));
                None
            }
        }
    };
    let ordering = list("finding_ordering").unwrap_or_default();
    let grouping = list("finding_grouping");
    (ordering, grouping)
}
