//! Finding data for an issue: the importer's own texts, or a template's texts with the scan's
//! affected components (and rating, when the template has none).

use serde_json::{Map, Value, json};

use super::model::{Issue, Tool};
use super::text;

/// Places shown with their evidence in a finding's description; the rest are only listed.
const MAX_EVIDENCE: usize = 10;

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
        for loc in &issue.locations {
            let found = issue
                .evidence
                .iter()
                .find(|(l, _)| l == loc)
                .map(|(_, e)| e.replace('\n', " "))
                .unwrap_or_default();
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
pub fn from_issue(issue: &Issue, has_field: &dyn Fn(&str) -> bool) -> Map<String, Value> {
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
        has_field,
        &[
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
    has_field: &dyn Fn(&str) -> bool,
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
    fit_to_design(&mut d, has_field, &["affected_components"]);
    d
}

/// Values of `keys` whose field the design does not have are added to the description (when
/// the design has one), so nothing from the scan is lost.
fn fit_to_design(d: &mut Map<String, Value>, has_field: &dyn Fn(&str) -> bool, keys: &[&str]) {
    if !has_field("description") {
        return;
    }
    let mut extra = Vec::new();
    for key in keys {
        if has_field(key) || !has_value(d, key) {
            continue;
        }
        let (heading, body) = match (*key, d.get(*key)) {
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
    let description = d
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    d.insert(
        "description".into(),
        json!(text::tidy(&format!(
            "{description}\n\n{}",
            extra.join("\n\n")
        ))),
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
        let all = |_: &str| true;
        let d = from_issue(&issue(Tool::Nessus), &all);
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
        let few = |f: &str| matches!(f, "title" | "description" | "cvss");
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

    /// `text` without its fenced code blocks (their content is never evaluated).
    fn outside_code(text: &str) -> String {
        let mut fence: Option<String> = None;
        let mut out = Vec::new();
        for line in text.lines() {
            match &fence {
                Some(f) if line == f => fence = None,
                Some(_) => {}
                None if line.starts_with("```") => fence = Some(line.to_string()),
                None => out.push(line),
            }
        }
        out.join("\n")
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
        const HTML: &str = "<p>{{ 7*7 }} {<span></span>{ 7*7 }} &#123;&#123; 7*7 }} <code>{{ 7*7 }}</code> \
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
        let all = |_: &str| true;
        let few = |f: &str| matches!(f, "title" | "description");
        for file in files {
            let read = super::super::read::read(file.as_bytes()).unwrap();
            let issues = super::super::model::group(read.observations);
            assert_eq!(issues.len(), 1);
            for data in [
                from_issue(&issues[0], &all),
                from_issue(&issues[0], &few),
                from_template(&issues[0], Map::new(), &all),
            ] {
                data.iter().for_each(|(k, v)| assert_inert(k, v));
            }
        }
    }

    #[test]
    fn nmap_table() {
        let mut i = issue(Tool::Nmap);
        i.evidence = vec![("b".into(), "nginx 1.2".into())];
        let d = from_issue(&i, &|_| true);
        assert_eq!(
            d["description"],
            "Long text.\n\n| Service | Detected software |\n| --- | --- |\n| a:1/tcp (x\\_y) |  |\n| b | nginx 1.2 |"
        );
    }

    #[test]
    fn template_values_win() {
        let all = |_: &str| true;
        let t = json!({"title": "From template", "cvss": "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:L/I:N/A:N", "description": "T"});
        let d = from_template(&issue(Tool::Burp), t.as_object().unwrap().clone(), &all);
        assert_eq!(d["title"], "From template");
        assert_eq!(d["cvss"], "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:L/I:N/A:N");
        assert!(d.get("severity").is_none());
        assert_eq!(d["affected_components"], json!(["a:1/tcp (x_y)", "b"]));
        assert_eq!(d["description"], "T");
        // A template without a rating takes the scan's.
        let t = json!({"title": "", "cvss": "n/a"});
        let d = from_template(&issue(Tool::Burp), t.as_object().unwrap().clone(), &all);
        assert_eq!(d["title"], "Weak thing");
        assert_eq!(d["cvss"], "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N");
        assert_eq!(d["severity"], "high");
    }
}
