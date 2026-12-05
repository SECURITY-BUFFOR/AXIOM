//! What a new design starts with: report sections and fields, finding fields and ordering
//! (from the field catalogue), a simple report template and styles, and preview data.

use axiom_fields::catalogue::{Scope, catalogue_field, core_fields};
use axiom_fields::{DesignFields, Field, FieldType, ReportSection, SortKey, SortOrder};
use serde_json::{Map, Value, json};

fn text(id: &str, label: &str, default: &str) -> Field {
    Field::new(id, FieldType::String, label)
        .with_default(json!(default))
        .with_required(true)
        .with_spellcheck(false)
}

fn markdown(id: &str, label: &str, help: &str, default: &str) -> Field {
    Field::new(id, FieldType::Markdown, label)
        .with_help(help)
        .with_default(json!(default))
        .with_required(true)
        .with_spellcheck(true)
}

/// Field definitions of a new design.
pub fn default_fields() -> DesignFields {
    let title = catalogue_field(Scope::Report, "title")
        .cloned()
        .expect("the report title is a core field")
        .with_default(json!("TODO: Report title"))
        .with_required(true);
    let report_sections = vec![
        ReportSection::new(
            "executive_summary",
            "Management Summary",
            vec![markdown(
                "executive_summary",
                "Management Summary",
                "The overall result for decision makers: what was tested, what was found, what to do first.",
                "TODO: Summarise the result of the assessment for management.",
            )],
        ),
        ReportSection::new(
            "scope",
            "Scope",
            vec![
                markdown(
                    "scope",
                    "Scope",
                    "Systems and applications that were tested, and anything that was excluded.",
                    "TODO: List the tested systems.",
                ),
                text("duration", "Duration", "TODO: person days"),
                Field::new("start_date", FieldType::Date, "Start of testing"),
                Field::new("end_date", FieldType::Date, "End of testing"),
            ],
        ),
        ReportSection::new(
            "appendix",
            "Appendix",
            vec![
                Field::new("appendix", FieldType::Markdown, "Appendix")
                    .with_help("Additional material, for example tool output or a glossary.")
                    .with_spellcheck(true),
            ],
        ),
        ReportSection::new(
            "other",
            "Other",
            vec![
                title,
                text("customer", "Customer", "TODO: Customer name"),
                Field::new("report_date", FieldType::Date, "Report date"),
                Field::new("report_version", FieldType::String, "Report version")
                    .with_default(json!("1.0")),
            ],
        ),
    ];
    let mut finding_fields: Vec<Field> = core_fields(Scope::Finding).cloned().collect();
    finding_fields.extend(
        axiom_fields::catalogue::DEFAULT_FINDING_FIELDS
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

const TEMPLATE: &str = r#"<section class="title-page">
  <h1>{{ report.title }}</h1>
  <p>{{ report.customer }}</p>
  <p v-if="report.report_date">{{ report.report_date }}, version {{ report.report_version }}</p>
</section>
<pagebreak />

<table-of-contents v-slot="tocItems">
  <h1>Contents</h1>
  <ul class="toc">
    <li v-for="item in tocItems" :class="'toc-level' + item.level">
      <a :href="item.href">{{ item.title }}</a>
    </li>
  </ul>
</table-of-contents>
<pagebreak />

<h1 id="executive_summary" class="in-toc numbered">Management Summary</h1>
<markdown :text="report.executive_summary" />

<h1 id="scope" class="in-toc numbered">Scope</h1>
<markdown :text="report.scope" />
<p v-if="report.start_date">Testing took place from {{ report.start_date }} to {{ report.end_date }} ({{ report.duration }}).</p>

<h1 id="findings" class="in-toc numbered">Findings</h1>
<section v-for="finding in findings" :key="finding.id">
  <h2 :id="finding.id" class="in-toc numbered">{{ finding.title }}</h2>
  <p><strong>Risk:</strong> {{ finding.cvss.level }} ({{ finding.cvss.score ?? 'n/a' }})</p>
  <markdown :text="finding.summary" />
  <h3>Description</h3>
  <markdown :text="finding.description" />
  <h3>Impact</h3>
  <markdown :text="finding.impact" />
  <h3>Recommendation</h3>
  <markdown :text="finding.recommendation" />
  <template v-if="finding.references && finding.references.length">
    <h3>References</h3>
    <ul><li v-for="ref in finding.references">{{ ref }}</li></ul>
  </template>
</section>

<section v-if="report.appendix" class="appendix">
  <h1 id="appendix" class="in-toc numbered">Appendix</h1>
  <markdown :text="report.appendix" />
</section>
"#;

const STYLES: &str = r#"@import "/assets/global/base.css";

@page {
  size: A4 portrait;
  margin: 25mm 20mm 25mm 20mm;
  @bottom-right { content: counter(page) " / " counter(pages); font-size: 9pt; }
}

.title-page { padding-top: 60mm; }
.title-page h1 { font-size: 2.6rem; }
.toc { list-style: none; padding-left: 0; }
.toc a { color: inherit; text-decoration: none; }
.toc a::after { content: leader(".") target-counter(attr(href), page); }
.toc-level2 { padding-left: 1.5em; }
.todo { color: #c00; font-weight: bold; }
"#;

fn preview_data() -> Value {
    json!({
        "report": {
            "title": "Penetration Test Report",
            "customer": "Example Corp.",
            "report_date": "2026-01-15",
            "report_version": "1.0",
            "executive_summary": "We tested the web shop of Example Corp. and found **two** vulnerabilities.",
            "scope": "* `https://shop.example.com`\n* `https://api.example.com`",
            "duration": "5 person days",
            "start_date": "2026-01-05",
            "end_date": "2026-01-09",
            "appendix": "",
        },
        "findings": [
            {
                "id": "6f9ab1f0-1c11-4f53-9a43-0c6a8f3b1e01",
                "created": "2026-01-06T10:00:00Z",
                "title": "Reflected cross-site scripting",
                "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N",
                "summary": "The search page includes the query in the page without encoding it.",
                "description": "Searching for `<script>alert(1)</script>` runs the script in the browser.",
                "impact": "Attackers can act in the name of users who open a prepared link.",
                "recommendation": "Encode all output for the context it is written into.",
                "short_recommendation": "Encode output.",
                "references": ["https://owasp.org/www-community/attacks/xss/"],
                "affected_components": ["https://shop.example.com/search"],
            },
            {
                "id": "6f9ab1f0-1c11-4f53-9a43-0c6a8f3b1e02",
                "created": "2026-01-07T10:00:00Z",
                "title": "Missing security headers",
                "cvss": "CVSS:3.1/AV:N/AC:H/PR:N/UI:R/S:U/C:L/I:N/A:N",
                "summary": "Responses lack headers that harden browsers against attacks.",
                "description": "`Content-Security-Policy` and `Strict-Transport-Security` are not sent.",
                "impact": "Other weaknesses are easier to exploit.",
                "recommendation": "Send a restrictive Content Security Policy and HSTS.",
                "short_recommendation": "Add security headers.",
                "references": [],
                "affected_components": ["https://shop.example.com"],
            }
        ],
    })
}

/// The body of a new design (everything except the metadata columns).
pub fn default_body() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("report_template".into(), json!(TEMPLATE));
    m.insert("report_styles".into(), json!(STYLES));
    m.insert("report_preview_data".into(), preview_data());
    default_fields().write_into(&mut m);
    m.insert("default_notes".into(), json!([]));
    m
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_design_is_valid() {
        let fields = super::default_fields();
        fields.validate().expect("valid");
        assert!(fields.report_sections.len() >= 4);
        assert!(fields.section_of("title").is_some_and(|s| s.id == "other"));
    }
}
