//! Core and predefined fields, origin recomputation and the default design.

use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::design::{DesignFields, ReportSection, SortKey, SortOrder};
use crate::field::{Field, FieldType, Origin};

/// Which part of a design a field list belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Report,
    Finding,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Report => "report",
            Scope::Finding => "finding",
        }
    }
}

/// OWASP Web Security Testing Guide (v4.2) category codes with a short name.
pub const WSTG_CATEGORIES: [(&str, &str); 12] = [
    ("WSTG-INFO", "Information gathering"),
    ("WSTG-CONF", "Configuration and deployment management"),
    ("WSTG-IDNT", "Identity management"),
    ("WSTG-ATHN", "Authentication"),
    ("WSTG-ATHZ", "Authorization"),
    ("WSTG-SESS", "Session management"),
    ("WSTG-INPV", "Input validation"),
    ("WSTG-ERRH", "Error handling"),
    ("WSTG-CRYP", "Weak cryptography"),
    ("WSTG-BUSL", "Business logic"),
    ("WSTG-CLNT", "Client side"),
    ("WSTG-APIT", "API"),
];

/// Severity levels of the predefined `severity` field, lowest first.
pub const SEVERITY_LEVELS: [(&str, &str); 5] = [
    ("info", "Informational"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("critical", "Critical"),
];

/// Values of the predefined `retest_status` field.
pub const RETEST_STATES: [(&str, &str); 6] = [
    ("open", "Still open"),
    ("resolved", "Fixed"),
    ("partial", "Partly fixed"),
    ("changed", "Situation changed"),
    ("accepted", "Risk accepted"),
    ("new", "Found during re-test"),
];

struct Catalogue {
    report: Vec<Field>,
    finding: Vec<Field>,
}

fn text(id: &str, t: FieldType, label: &str, help: &str) -> Field {
    let f = Field::new(id, t, label).with_help(help);
    if matches!(t, FieldType::String | FieldType::Markdown) {
        f.with_spellcheck(true)
    } else {
        f
    }
}

fn build() -> Catalogue {
    let core = Origin::Core;
    let pre = Origin::Predefined;
    let report = vec![
        text(
            "title",
            FieldType::String,
            "Report title",
            "Name of the report as printed on the cover page.",
        )
        .with_default(json!("Security assessment report"))
        .with_required(true)
        .with_origin(core),
        Field::new("is_retest", FieldType::Boolean, "Re-test report")
            .with_help("Tick when this report documents a re-test of earlier findings.")
            .with_default(json!(false))
            .with_origin(pre),
    ];

    let string_item = |label: &str| {
        Field::new("", FieldType::String, label)
            .with_spellcheck(false)
            .with_origin(pre)
    };
    let mut cvss = Field::new("cvss", FieldType::Cvss, "CVSS")
        .with_help("CVSS vector of the finding, or n/a when no score applies.")
        .with_default(json!("n/a"))
        .with_origin(pre);
    cvss.cvss_version = None;

    let finding = vec![
        text(
            "title",
            FieldType::String,
            "Title",
            "Short name of the vulnerability.",
        )
        .with_default(json!("New finding"))
        .with_required(true)
        .with_origin(core),
        cvss,
        text(
            "summary",
            FieldType::Markdown,
            "Summary",
            "A few sentences for readers without a technical background.",
        )
        .with_origin(pre),
        text(
            "description",
            FieldType::Markdown,
            "Description",
            "Technical explanation of the issue and how it was found, with evidence.",
        )
        .with_origin(pre),
        text(
            "precondition",
            FieldType::Markdown,
            "Preconditions",
            "What an attacker needs before the issue can be exploited.",
        )
        .with_origin(pre),
        text(
            "impact",
            FieldType::Markdown,
            "Impact",
            "What could happen if the issue were exploited.",
        )
        .with_origin(pre),
        text(
            "recommendation",
            FieldType::Markdown,
            "Recommendation",
            "How to fix or mitigate the issue.",
        )
        .with_origin(pre),
        text(
            "short_recommendation",
            FieldType::String,
            "Short recommendation",
            "One-line fix, used in summary tables.",
        )
        .with_origin(pre),
        Field::list("references", "References", string_item("Reference"))
            .with_help("Links to advisories, standards or vendor documentation.")
            .with_origin(pre),
        Field::list(
            "affected_components",
            "Affected components",
            string_item("Component"),
        )
        .with_help("Hosts, URLs or components where the issue was found.")
        .with_origin(pre),
        Field::choice("wstg_category", "OWASP WSTG category", &WSTG_CATEGORIES)
            .with_help("Category of the OWASP Web Security Testing Guide the test belongs to.")
            .with_origin(pre),
        Field::choice("severity", "Severity", &SEVERITY_LEVELS)
            .with_help("Rating used when no CVSS score is given.")
            .with_origin(pre),
        text(
            "retest_notes",
            FieldType::Markdown,
            "Re-test notes",
            "What was checked during the re-test and what was observed.",
        )
        .with_origin(pre),
        Field::choice("retest_status", "Re-test result", &RETEST_STATES)
            .with_help("State of the finding after the re-test.")
            .with_origin(pre),
    ];
    Catalogue { report, finding }
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(build)
}

/// Core and predefined fields of one scope (core fields first).
pub fn catalogue_fields(scope: Scope) -> &'static [Field] {
    match scope {
        Scope::Report => &catalogue().report,
        Scope::Finding => &catalogue().finding,
    }
}

/// The catalogue entry for a top-level field id, if any.
pub fn catalogue_field(scope: Scope, id: &str) -> Option<&'static Field> {
    catalogue_fields(scope).iter().find(|f| f.id == id)
}

/// Core fields of a scope (they must exist in every design).
pub fn core_fields(scope: Scope) -> impl Iterator<Item = &'static Field> {
    catalogue_fields(scope)
        .iter()
        .filter(|f| f.origin == Origin::Core)
}

/// Predefined fields of a scope (a design may include them).
pub fn predefined_fields(scope: Scope) -> impl Iterator<Item = &'static Field> {
    catalogue_fields(scope)
        .iter()
        .filter(|f| f.origin == Origin::Predefined)
}

/// Sets `origin` on every field of a top-level list, recursively.
///
/// A top-level field takes the origin of the catalogue entry with the same id. Properties and
/// list items of a catalogue field take that origin when the catalogue field has a matching
/// property (same id) or items; everything else is custom.
pub fn recompute_origins(scope: Scope, fields: &mut [Field]) {
    for f in fields {
        let entry = catalogue_field(scope, &f.id);
        assign(f, entry);
    }
}

fn assign(field: &mut Field, entry: Option<&Field>) {
    field.origin = entry.map_or(Origin::Custom, |e| e.origin);
    if let Some(props) = &mut field.properties {
        for p in props {
            let sub = entry.and_then(|e| e.property(&p.id));
            assign(p, sub);
        }
    }
    if let Some(items) = &mut field.items {
        let sub = entry.and_then(|e| e.items.as_deref());
        assign(items, sub);
    }
}

/// The finding field ids a new design starts with (besides the core ones).
pub const DEFAULT_FINDING_FIELDS: [&str; 8] = [
    "cvss",
    "summary",
    "description",
    "impact",
    "recommendation",
    "short_recommendation",
    "references",
    "affected_components",
];

/// Field definitions of a new design.
pub fn default_design() -> DesignFields {
    let title = catalogue_field(Scope::Report, "title")
        .cloned()
        .expect("report title is in the catalogue");
    let md = |id: &str, label: &str, help: &str| {
        Field::new(id, FieldType::Markdown, label)
            .with_help(help)
            .with_spellcheck(true)
    };
    let report_sections = vec![
        ReportSection::new(
            "general",
            "General",
            vec![
                title,
                Field::new("customer", FieldType::String, "Customer")
                    .with_help("Organisation the assessment was done for.")
                    .with_spellcheck(false),
                Field::new("start_date", FieldType::Date, "Start of testing"),
                Field::new("end_date", FieldType::Date, "End of testing"),
            ],
        ),
        ReportSection::new(
            "summary",
            "Management summary",
            vec![md(
                "executive_summary",
                "Management summary",
                "Overall result of the assessment for decision makers.",
            )],
        ),
        ReportSection::new(
            "scope",
            "Scope",
            vec![md(
                "scope",
                "Scope",
                "Systems and applications that were tested, and anything excluded.",
            )],
        ),
    ];
    let mut finding_fields: Vec<Field> = core_fields(Scope::Finding).cloned().collect();
    finding_fields.extend(
        DEFAULT_FINDING_FIELDS
            .iter()
            .filter_map(|id| catalogue_field(Scope::Finding, id).cloned()),
    );
    let mut d = DesignFields {
        report_sections,
        finding_fields,
        finding_ordering: vec![
            SortKey::new("cvss", SortOrder::Desc),
            SortKey::new("title", SortOrder::Asc),
        ],
        finding_grouping: None,
    };
    d.recompute_origins();
    d
}

/// The catalogue as JSON: `{"report": [...], "finding": [...]}`.
pub fn catalogue_json() -> Value {
    json!({
        "report": crate::field::fields_to_json(catalogue_fields(Scope::Report)),
        "finding": crate::field::fields_to_json(catalogue_fields(Scope::Finding)),
    })
}
