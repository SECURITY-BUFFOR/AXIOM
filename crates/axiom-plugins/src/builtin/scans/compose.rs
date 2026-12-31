//! Finding data for an issue: the importer's own texts, or a template's texts with the scan's
//! affected components (and rating, when the template has none).

use std::collections::{HashMap, HashSet};

use axiom_fields::{Field, FieldType};
use serde_json::{Map, Value, json};

use super::model::{Issue, Tool};
use super::text;

/// Places shown with their evidence in a finding's description; the rest are only listed.
const MAX_EVIDENCE: usize = 10;

/// The finding fields of a design, as far as the importer needs to know them.
pub struct Fields {
    ids: HashSet<String>,
    /// Id and label of the field for everything that has no field of its own.
    text: Option<(String, String)>,
}

impl Fields {
    pub fn new(fields: &[Field]) -> Self {
        // Without a description, the first long text takes its place.
        let text = fields.iter().find(|f| f.id == "description").or_else(|| {
            fields
                .iter()
                .find(|f| f.field_type == FieldType::Markdown && f.id != "recommendation")
        });
        Self {
            ids: fields.iter().map(|f| f.id.clone()).collect(),
            text: text.map(|f| (f.id.clone(), f.label.clone())),
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// What the user should know about texts of the scan that have no field of their own.
    pub fn warning(&self) -> Option<String> {
        let missing: Vec<&str> = SCAN_FIELDS
            .iter()
            .filter(|(id, _)| !self.has(id))
            .map(|(_, name)| *name)
            .collect();
        let design = "The project's design has no";
        match &self.text {
            None => Some(format!(
                "{design} field for longer texts. These parts of the scan will be missing in the findings: {}.",
                missing.join(", ")
            )),
            Some((id, _)) if id == "description" => (!self.has("affected_components")).then(|| {
                format!("{design} affected components field: affected hosts and URLs are listed in the description instead.")
            }),
            Some((_, label)) => Some(format!(
                "{design} description field. The field \"{label}\" takes these parts of the scan: {}.",
                missing.join(", ")
            )),
        }
    }
}

/// Fields that the importer fills with texts of the scan, and what is in them.
const SCAN_FIELDS: [(&str, &str); 5] = [
    ("summary", "summary"),
    ("description", "description and evidence"),
    ("recommendation", "recommendation"),
    ("references", "references"),
    ("affected_components", "affected hosts and URLs"),
];

fn has_value(data: &Map<String, Value>, key: &str) -> bool {
    match data.get(key) {
        Some(Value::String(s)) => !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("n/a"),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn markdown_list(items: &[String], link: bool) -> String {
    items
        .iter()
        .map(|i| {
            if link
                && (i.starts_with("https://") || i.starts_with("http://"))
                && !i.contains(['<', '>', ' '])
            {
                format!("- <{i}>")
            } else {
                format!("- {}", text::plain(i))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The scanner's evidence as Markdown: a table of services for Nmap, otherwise one block per
/// place (the first [`MAX_EVIDENCE`]).
fn evidence(issue: &Issue) -> String {
    if issue.tool == Tool::Nmap {
        let mut out = String::from("| Service | Detected software |\n| --- | --- |\n");
        let mut software: HashMap<&str, &str> = HashMap::new();
        for (loc, e) in &issue.evidence {
            software.entry(loc).or_insert(e);
        }
        for loc in &issue.locations {
            let found = software.get(loc.as_str()).unwrap_or(&"").replace('\n', " ");
            out.push_str(&format!("| {} | {found} |\n", text::plain(loc)));
        }
        return out;
    }
    if issue.evidence.is_empty() {
        return String::new();
    }
    let mut out = String::from("**Scanner evidence**\n\n");
    for (loc, e) in issue.evidence.iter().take(MAX_EVIDENCE) {
        out.push_str(&format!("*{}*\n\n{e}\n\n", text::plain(loc)));
    }
    let more = issue.evidence.len().saturating_sub(MAX_EVIDENCE);
    if more > 0 {
        out.push_str(&format!(
            "Evidence for {more} more {} is not shown.\n",
            if more == 1 { "place" } else { "places" }
        ));
    }
    out
}

/// Data of a finding written from the scanner's texts.
pub fn from_issue(issue: &Issue, fields: &Fields) -> Map<String, Value> {
    let mut d = Map::new();
    d.insert("title".into(), json!(issue.title));
    if let Some(v) = &issue.cvss {
        d.insert("cvss".into(), json!(v));
    }
    d.insert("severity".into(), json!(issue.level.as_str()));
    if !issue.summary.is_empty() {
        d.insert("summary".into(), json!(issue.summary));
    }
    let description = text::tidy(&format!("{}\n\n{}", issue.description, evidence(issue)));
    d.insert("description".into(), json!(description));
    if !issue.remediation.is_empty() {
        d.insert("recommendation".into(), json!(issue.remediation));
    }
    if !issue.references.is_empty() {
        d.insert("references".into(), json!(issue.references));
    }
    d.insert("affected_components".into(), json!(issue.locations));
    fit_to_design(
        &mut d,
        fields,
        &[
            "description",
            "summary",
            "recommendation",
            "references",
            "affected_components",
        ],
    );
    d
}

/// Data of a finding from a template: the template's values, the scan's affected components,
/// and the scan's CVSS vector and severity only when the template does not rate the issue.
pub fn from_template(
    issue: &Issue,
    template: Map<String, Value>,
    fields: &Fields,
) -> Map<String, Value> {
    let mut d = template;
    if !has_value(&d, "title") {
        d.insert("title".into(), json!(issue.title));
    }
    let rated = d
        .get("cvss")
        .and_then(Value::as_str)
        .is_some_and(super::model::valid_vector);
    if !rated {
        if let Some(v) = &issue.cvss {
            d.insert("cvss".into(), json!(v));
        }
        if !has_value(&d, "severity") {
            d.insert("severity".into(), json!(issue.level.as_str()));
        }
    }
    d.insert("affected_components".into(), json!(issue.locations));
    fit_to_design(&mut d, fields, &["affected_components"]);
    d
}

/// Values of `keys` whose field the design does not have are added to its description (or the
/// field that takes its place), so nothing from the scan is lost.
fn fit_to_design(d: &mut Map<String, Value>, fields: &Fields, keys: &[&str]) {
    let Some((target, _)) = &fields.text else {
        return;
    };
    let mut extra = Vec::new();
    for key in keys {
        if fields.has(key) || !has_value(d, key) {
            continue;
        }
        let (heading, body) = match (*key, d.get(*key)) {
            ("description", Some(Value::String(s))) => {
                extra.push(s.clone());
                continue;
            }
            ("summary", Some(Value::String(s))) => ("Summary", s.clone()),
            ("recommendation", Some(Value::String(s))) => ("Recommendation", s.clone()),
            ("references", Some(Value::Array(a))) => {
                ("References", markdown_list(&strings(a), true))
            }
            ("affected_components", Some(Value::Array(a))) => {
                ("Affected components", markdown_list(&strings(a), false))
            }
            _ => continue,
        };
        extra.push(format!("**{heading}**\n\n{body}"));
    }
    if extra.is_empty() {
        return;
    }
    let text = d
        .get(target)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    d.insert(
        target.clone(),
        json!(text::tidy(&format!("{text}\n\n{}", extra.join("\n\n")))),
    );
}

fn strings(a: &[Value]) -> Vec<String> {
    a.iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use axiom_cvss::Level;

    use super::*;

    /// A design with these fields; own ones are given as `id:Label` (Markdown).
    fn design(fields: &[&str]) -> Fields {
        let field = |f: &&str| match f.split_once(':') {
            Some((id, label)) => json!({"id": id, "type": "markdown", "label": label}),
            None if ["summary", "description", "recommendation"].contains(f) => {
                json!({"id": f, "type": "markdown", "label": f})
            }
            None => json!({"id": f, "type": "string", "label": f}),
        };
        let fields: Vec<Value> = fields.iter().map(field).collect();
        let design = json!({"finding_fields": fields});
        Fields::new(
            &axiom_fields::DesignFields::from_design_json(&design)
                .unwrap()
                .finding_fields,
        )
    }

    fn all() -> Fields {
        design(&[
            "title",
            "cvss",
            "severity",
            "summary",
            "description",
            "recommendation",
            "references",
            "affected_components",
        ])
    }

    fn issue(tool: Tool) -> Issue {
        Issue {
            key: format!("{}:1", tool.key()),
            tool,
            check_ids: vec!["1".into()],
            title: "Weak thing".into(),
            level: Level::High,
            cvss: Some("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N".into()),
            locations: vec!["a:1/tcp (x_y)".into(), "b".into()],
            summary: "Short.".into(),
            description: "Long text.".into(),
            remediation: "Fix it.".into(),
            references: vec!["https://example.test/r".into()],
            evidence: vec![("a:1/tcp (x_y)".into(), "```\nout\n```".into())],
        }
    }

    #[test]
    fn importer_texts() {
        let d = from_issue(&issue(Tool::Nessus), &all());
        assert_eq!(d["title"], "Weak thing");
        assert_eq!(d["severity"], "high");
        assert_eq!(d["summary"], "Short.");
        assert_eq!(d["recommendation"], "Fix it.");
        assert_eq!(d["references"], json!(["https://example.test/r"]));
        assert_eq!(d["affected_components"], json!(["a:1/tcp (x_y)", "b"]));
        assert_eq!(
            d["description"],
            "Long text.\n\n**Scanner evidence**\n\n*a:1/tcp (x\\_y)*\n\n```\nout\n```"
        );
    }

    #[test]
    fn missing_fields_go_to_the_description() {
        let few = design(&["title", "description", "cvss"]);
        let d = from_issue(&issue(Tool::Nessus), &few);
        let desc = d["description"].as_str().unwrap();
        assert!(desc.contains("**Summary**\n\nShort."), "{desc}");
        assert!(desc.contains("**Recommendation**\n\nFix it."), "{desc}");
        assert!(
            desc.contains("**References**\n\n- <https://example.test/r>"),
            "{desc}"
        );
        assert!(
            desc.ends_with("**Affected components**\n\n- a:1/tcp (x\\_y)\n- b"),
            "{desc}"
        );
    }

    #[test]
    fn a_design_without_a_description_loses_nothing() {
        let own = design(&["title", "recommendation", "details:Details"]);
        let d = from_issue(&issue(Tool::Nessus), &own);
        let details = d["details"].as_str().unwrap();
        assert!(
            details.starts_with("Long text.\n\n**Scanner evidence**"),
            "{details}"
        );
        assert!(details.contains("**Summary**\n\nShort."), "{details}");
        assert!(details.contains("- a:1/tcp (x\\_y)\n- b"), "{details}");
        assert_eq!(d["recommendation"], "Fix it.");
        assert_eq!(
            own.warning().unwrap(),
            "The project's design has no description field. The field \"Details\" takes these parts of the scan: \
             summary, description and evidence, references, affected hosts and URLs."
        );
        // The text of a template in that field stays in front.
        let t = json!({"title": "T", "details": "Own words."});
        let d = from_template(&issue(Tool::Burp), t.as_object().unwrap().clone(), &own);
        assert_eq!(
            d["details"],
            "Own words.\n\n**Affected components**\n\n- a:1/tcp (x\\_y)\n- b"
        );
    }

    #[test]
    fn a_design_without_long_texts_says_what_will_be_missing() {
        let few = design(&["title", "cvss", "references"]);
        assert_eq!(
            few.warning().unwrap(),
            "The project's design has no field for longer texts. These parts of the scan will be missing in the findings: \
             summary, description and evidence, recommendation, affected hosts and URLs."
        );
        assert_eq!(all().warning(), None);
        let place = design(&["title", "description"]).warning().unwrap();
        assert!(
            place.ends_with("are listed in the description instead."),
            "{place}"
        );
    }

    /// `text` without its fenced code blocks and the code in its lines (never evaluated).
    fn outside_code(text: &str) -> String {
        let mut fence: Option<String> = None;
        let mut out = Vec::new();
        for line in text.lines() {
            match &fence {
                Some(f) if line == f => fence = None,
                Some(_) => {}
                None if line.starts_with("```") => fence = Some(line.to_string()),
                None => out.push(without_code(line)),
            }
        }
        out.join("\n")
    }

    /// `line` without code between equal runs of backticks, read as Markdown does.
    fn without_code(line: &str) -> String {
        let (mut out, mut rest) = (String::new(), line);
        while let Some(at) = rest.find(['`', '\\']) {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with('\\') {
                let end = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            let run = rest.len() - rest.trim_start_matches('`').len();
            let mut from = run;
            let end = loop {
                let Some(next) = rest[from..].find('`').map(|i| from + i) else {
                    break None;
                };
                let len = rest[next..].len() - rest[next..].trim_start_matches('`').len();
                from = next + len;
                if len == run {
                    break Some(from);
                }
            };
            out.push_str(if end.is_some() { "" } else { &rest[..run] });
            rest = &rest[end.unwrap_or(run)..];
        }
        out + rest
    }

    fn assert_inert(key: &str, value: &Value) {
        match value {
            Value::Array(a) => a.iter().for_each(|v| assert_inert(key, v)),
            Value::String(s) => {
                let text = outside_code(s);
                assert!(!text.contains("{{"), "{key} has an expression: {s}");
                if matches!(key, "summary" | "description" | "recommendation") {
                    // An unescaped brace could also start an attribute block (`{v-html=…}`).
                    let bare = text.replace("\\{", "");
                    assert!(!bare.contains('{'), "{key} has an unescaped brace: {s}");
                }
            }
            _ => {}
        }
    }

    /// Reports evaluate `{{ … }}` in Markdown. Scanner results quote what the scanned hosts
    /// answered, so none of it may arrive as an expression.
    #[test]
    fn scanner_texts_never_become_template_code() {
        const X: &str = "{{ 7*7 }} {{{ 7*7 }}} {v-html=\"7*7\"}";
        const HTML: &str = "<p>{{ 7*7 }} {<span></span>{ 7*7 }} &#123;&#123; 7*7 }} <code>{{ 7*7 }}</code><code>a`b {{ 7*7 }}</code> \
            <a href=\"https://e.test/{{7*7}}\">x</a> <a href=\"https://e.test/{{7*7}}\">https://e.test/{{7*7}}</a> \
            {v-html=\"7*7\"}</p><pre>{{ 7*7 }}</pre>";
        let x = X.replace('"', "&quot;");
        let files = [
            format!(
                "<issues><issue><name>{x}</name><type>1</type><severity>High</severity><confidence>{x}</confidence>\
                 <host>http://h/{x}</host><path>/{x}</path><issueBackground><![CDATA[{HTML}]]></issueBackground>\
                 <remediationBackground><![CDATA[{HTML}]]></remediationBackground><remediationDetail>{x}</remediationDetail>\
                 <references><![CDATA[{HTML}]]></references><issueDetail><![CDATA[{HTML}]]></issueDetail>\
                 <issueDetailItems><issueDetailItem>{x}</issueDetailItem></issueDetailItems></issue></issues>"
            ),
            format!(
                "<NessusClientData_v2><Report><ReportHost name=\"{x}\"><ReportItem port=\"1\" svc_name=\"{x}\" severity=\"2\" \
                 pluginID=\"1\" pluginName=\"{x}\"><synopsis>{x}</synopsis><description>{x}</description><solution>{x}</solution>\
                 <see_also>https://e.test/{{{{7*7}}}}</see_also><cve>{x}</cve><plugin_output>{x}</plugin_output>\
                 </ReportItem></ReportHost></Report></NessusClientData_v2>"
            ),
            format!(
                "<nmaprun><host><address addr=\"192.0.2.1\"/><hostnames><hostname name=\"{x}\"/></hostnames><ports>\
                 <port protocol=\"tcp\" portid=\"80\"><state state=\"open\"/><service name=\"{x}\" product=\"{x}\" version=\"{x}\" extrainfo=\"{x}\"/></port>\
                 </ports></host></nmaprun>"
            ),
            format!(
                "<OWASPZAPReport><site name=\"{x}\"><alerts><alertitem><pluginid>1</pluginid><name>{x}</name><riskcode>2</riskcode>\
                 <desc><![CDATA[{HTML}]]></desc><solution><![CDATA[{HTML}]]></solution><otherinfo><![CDATA[{HTML}]]></otherinfo>\
                 <reference><![CDATA[{HTML} https://e.test/{{{{8*8}}}}]]></reference><instances><instance><uri>https://e.test/{x}</uri>\
                 <method>{x}</method><param>{x}</param><attack>{x}</attack><evidence>{x}</evidence><otherinfo>{x}</otherinfo>\
                 </instance></instances></alertitem></alerts></site></OWASPZAPReport>"
            ),
        ];
        let few = design(&["title", "description"]);
        for file in files {
            let read = super::super::read::read(file.as_bytes()).unwrap();
            let issues = super::super::model::group(read.observations);
            assert_eq!(issues.len(), 1);
            for data in [
                from_issue(&issues[0], &all()),
                from_issue(&issues[0], &few),
                from_template(&issues[0], Map::new(), &all()),
            ] {
                data.iter().for_each(|(k, v)| assert_inert(k, v));
            }
        }
    }

    #[test]
    fn nmap_table() {
        let mut i = issue(Tool::Nmap);
        i.evidence = vec![("b".into(), "nginx 1.2".into())];
        let d = from_issue(&i, &all());
        assert_eq!(
            d["description"],
            "Long text.\n\n| Service | Detected software |\n| --- | --- |\n| a:1/tcp (x\\_y) |  |\n| b | nginx 1.2 |"
        );
    }

    #[test]
    fn template_values_win() {
        let t = json!({"title": "From template", "cvss": "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:L/I:N/A:N", "description": "T"});
        let d = from_template(&issue(Tool::Burp), t.as_object().unwrap().clone(), &all());
        assert_eq!(d["title"], "From template");
        assert_eq!(d["cvss"], "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:L/I:N/A:N");
        assert!(d.get("severity").is_none());
        assert_eq!(d["affected_components"], json!(["a:1/tcp (x_y)", "b"]));
        assert_eq!(d["description"], "T");
        // A template without a rating takes the scan's.
        let t = json!({"title": "", "cvss": "n/a"});
        let d = from_template(&issue(Tool::Burp), t.as_object().unwrap().clone(), &all());
        assert_eq!(d["title"], "Weak thing");
        assert_eq!(d["cvss"], "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N");
        assert_eq!(d["severity"], "high");
    }
}
