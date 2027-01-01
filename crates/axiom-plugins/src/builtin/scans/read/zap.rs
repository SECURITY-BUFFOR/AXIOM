//! OWASP ZAP reports in the "traditional" XML and JSON formats.
//!
//! XML: `OWASPZAPReport / site / alerts / alertitem`; JSON: `{"site": [{"@name", "alerts":
//! [...]}]}`. Both carry the same alert fields: `pluginid`, `alertRef` (plugin id plus variant),
//! `name`/`alert`, `riskcode` (0 informational … 3 high), `confidence` (0 = false positive),
//! HTML texts `desc`, `solution`, `otherinfo`, `reference`, `cweid`, and `instances` with
//! `uri`, `method`, `param`, `attack`, `evidence`, `otherinfo`. Older reports put `uri` and
//! `param` on the alert itself.

use axiom_cvss::Level;
use roxmltree::Node;
use serde_json::Value;

use super::{MAX_PLACES, ReadError, Results, child, child_html, child_text, children, short_name};
use crate::builtin::scans::model::{Observation, Place, Tool, cwe_link};
use crate::builtin::scans::text;

/// Longest attack/evidence text kept per instance.
const MAX_SNIPPET: usize = 1000;

/// Plugin ids of alerts that people add by hand, and of the results of all scripts.
const SHARED_IDS: [&str; 3] = ["-1", "50000", "50001"];

/// One alert, read from either format.
#[derive(Default)]
struct Alert {
    site: String,
    plugin_id: String,
    alert_ref: String,
    name: String,
    risk: String,
    confidence: String,
    desc: String,
    solution: String,
    other: String,
    reference: String,
    cwe: String,
    instances: Vec<Instance>,
}

#[derive(Default)]
struct Instance {
    uri: String,
    method: String,
    param: String,
    attack: String,
    evidence: String,
    other: String,
}

pub fn read_xml(root: Node) -> Result<Vec<Observation>, ReadError> {
    let mut out = Results::default();
    for site in children(root, "site") {
        let site_name = short_name(site.attribute("name").unwrap_or_default());
        for item in child(site, "alerts")
            .into_iter()
            .flat_map(|a| children(a, "alertitem"))
        {
            let mut instances: Vec<Instance> = child(item, "instances")
                .into_iter()
                .flat_map(|i| children(i, "instance"))
                .take(MAX_PLACES + 1)
                .map(|i| Instance {
                    uri: child_text(i, "uri"),
                    method: child_text(i, "method"),
                    param: child_text(i, "param"),
                    attack: child_text(i, "attack"),
                    evidence: child_text(i, "evidence"),
                    other: child_text(i, "otherinfo"),
                })
                .collect();
            if instances.is_empty() {
                instances.push(Instance {
                    uri: child_text(item, "uri"),
                    param: child_text(item, "param"),
                    ..Default::default()
                });
            }
            let name = child_text(item, "name");
            let alert = Alert {
                site: site_name.clone(),
                plugin_id: child_text(item, "pluginid"),
                alert_ref: child_text(item, "alertRef"),
                name: if name.is_empty() {
                    child_text(item, "alert")
                } else {
                    name
                },
                risk: child_text(item, "riskcode"),
                confidence: child_text(item, "confidence"),
                desc: child_html(item, "desc"),
                solution: child_html(item, "solution"),
                other: child_html(item, "otherinfo"),
                reference: child_html(item, "reference"),
                cwe: child_text(item, "cweid"),
                instances,
            };
            if let Some(o) = observation(alert) {
                out.add(o)?;
            }
        }
    }
    Ok(out.observations)
}

/// Whether a JSON document looks like a ZAP report.
pub fn is_json_report(v: &Value) -> bool {
    v.get("site").is_some_and(|s| s.is_array() || s.is_object())
        && (v.get("@version").is_some()
            || v.get("@programName").is_some()
            || v.get("@generated").is_some())
}

/// A JSON value as text (ZAP writes numbers as strings, but accept both).
fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(x)) => x.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn list(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o @ Value::Object(_)) => vec![o],
        _ => Vec::new(),
    }
}

pub fn read_json(v: &Value) -> Result<Vec<Observation>, ReadError> {
    let mut out = Results::default();
    for site in list(v.get("site")) {
        let site_name = short_name(&s(site, "@name"));
        for a in list(site.get("alerts")) {
            let mut instances: Vec<Instance> = list(a.get("instances"))
                .into_iter()
                .take(MAX_PLACES + 1)
                .map(|i| Instance {
                    uri: s(i, "uri"),
                    method: s(i, "method"),
                    param: s(i, "param"),
                    attack: s(i, "attack"),
                    evidence: s(i, "evidence"),
                    other: s(i, "otherinfo"),
                })
                .collect();
            if instances.is_empty() {
                instances.push(Instance {
                    uri: s(a, "uri"),
                    param: s(a, "param"),
                    ..Default::default()
                });
            }
            let name = s(a, "name");
            let alert = Alert {
                site: site_name.clone(),
                plugin_id: s(a, "pluginid"),
                alert_ref: s(a, "alertRef"),
                name: if name.is_empty() { s(a, "alert") } else { name },
                risk: s(a, "riskcode"),
                confidence: s(a, "confidence"),
                desc: s(a, "desc"),
                solution: s(a, "solution"),
                other: s(a, "otherinfo"),
                reference: s(a, "reference"),
                cwe: s(a, "cweid"),
                instances,
            };
            if let Some(o) = observation(alert) {
                out.add(o)?;
            }
        }
    }
    Ok(out.observations)
}

fn level(riskcode: &str) -> Level {
    match riskcode {
        "3" => Level::High,
        "2" => Level::Medium,
        "1" => Level::Low,
        _ => Level::Info,
    }
}

/// URLs in a reference text (one per line or paragraph, or as links).
fn references(html: &str, cwe: &str) -> Vec<String> {
    let text = text::html_text(html);
    let words = text
        .split_whitespace()
        .map(|w| w.trim_end_matches(['.', ',', ';']))
        .filter(|w| w.starts_with("http://") || w.starts_with("https://"))
        .map(str::to_string);
    text::unique(
        text::links(html)
            .into_iter()
            .chain(words)
            .chain(cwe_link(cwe)),
    )
}

fn instance_evidence(i: &Instance) -> Option<String> {
    let mut lines = Vec::new();
    if !i.method.is_empty() {
        lines.push(format!("- Method: {}", text::plain(&i.method)));
    }
    if !i.param.is_empty() {
        lines.push(format!("- Parameter: {}", text::plain(&i.param)));
    }
    let mut out = lines.join("\n");
    for (label, value) in [("Attack", &i.attack), ("Evidence", &i.evidence)] {
        if !value.is_empty() {
            out.push_str(&format!(
                "\n\n{label}:\n\n{}",
                text::code_block(&text::truncate(value, MAX_SNIPPET))
            ));
        }
    }
    if !i.other.is_empty() {
        out.push_str(&format!("\n\n{}", text::html(&i.other)));
    }
    let out = text::tidy(&out);
    (!out.is_empty()).then_some(out)
}

fn observation(a: Alert) -> Option<Observation> {
    // Alerts the tester marked as false positives are not offered.
    if a.confidence == "0" {
        return None;
    }
    let shared = SHARED_IDS.contains(&a.plugin_id.as_str());
    let mut ids = [a.alert_ref, a.plugin_id, a.name.clone()];
    if shared {
        ids.rotate_right(1);
    }
    let ids = text::unique(ids.into_iter().filter(|id| !id.is_empty()));
    if ids.is_empty() {
        return None;
    }
    let mut description = text::html(&a.desc);
    let other = text::html(&a.other);
    if !other.is_empty() {
        description = format!("{description}\n\n{other}").trim().to_string();
    }
    let place = |i: &Instance| {
        let uri = if i.uri.is_empty() { &a.site } else { &i.uri };
        Place {
            location: if i.param.is_empty() {
                uri.clone()
            } else {
                format!("{uri} [{} parameter]", i.param)
            },
            evidence: instance_evidence(i),
        }
    };
    Some(Observation {
        tool: Tool::Zap,
        check_ids: ids,
        title: a.name,
        level: level(&a.risk),
        cvss: None,
        places: a.instances.iter().map(place).collect(),
        summary: String::new(),
        description,
        remediation: text::html(&a.solution),
        references: references(&a.reference, &a.cwe),
    })
}

#[cfg(test)]
mod tests {
    use crate::builtin::scans::model::{Issue, Tool, group};
    use crate::builtin::scans::read::read;
    use axiom_cvss::Level;

    fn issues(name: &str) -> Vec<Issue> {
        let data = std::fs::read(format!(
            "{}/tests/fixtures/scans/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let f = read(&data).unwrap();
        assert_eq!(f.tool, Tool::Zap);
        group(f.observations)
    }

    /// The XML and JSON samples describe the same scan.
    fn check(issues: &[Issue]) {
        assert_eq!(issues.len(), 3, "the false positive is skipped");
        let csp = &issues[0];
        assert_eq!(csp.key, "zap:10038-1");
        assert_eq!(
            csp.check_ids,
            vec![
                "10038-1",
                "10038",
                "Content Security Policy (CSP) Header Not Set"
            ]
        );
        assert_eq!(csp.level, Level::Medium);
        assert_eq!(
            csp.locations,
            vec![
                "https://shop.example.test/",
                "https://shop.example.test/robots.txt"
            ]
        );
        assert_eq!(
            csp.description,
            "Content Security Policy (CSP) is an added layer of security that helps to detect and mitigate certain types of attacks."
        );
        assert_eq!(
            csp.references,
            vec![
                "https://developer.mozilla.org/en-US/docs/Web/HTTP/CSP",
                "https://www.w3.org/TR/CSP/",
                "https://cwe.mitre.org/data/definitions/693.html",
            ]
        );
        assert_eq!(csp.evidence[0].1, "- Method: GET");
        let sqli = &issues[1];
        assert_eq!(sqli.level, Level::High);
        assert_eq!(
            sqli.locations,
            vec!["https://shop.example.test/search [q parameter]"]
        );
        let ev = &sqli.evidence[0].1;
        assert!(
            ev.starts_with("- Method: GET\n- Parameter: q\n\nAttack:\n\n```\nfoo' OR '1'='1\n```"),
            "{ev}"
        );
        assert!(
            ev.contains("The page results were successfully manipulated"),
            "{ev}"
        );
        assert!(
            sqli.remediation
                .starts_with("Do not trust client side input"),
            "{}",
            sqli.remediation
        );
        let info = &issues[2];
        assert_eq!(info.level, Level::Info);
        assert_eq!(info.key, "zap:10027");
        assert_eq!(info.locations, vec!["https://api.example.test"]);
    }

    #[test]
    fn alerts_of_people_and_scripts_keep_their_own_titles() {
        let file = br#"{"@version": "1", "site": {"@name": "https://a.test", "alerts": [
            {"pluginid": "-1", "alertRef": "-1", "name": "Weak password", "riskcode": "3"},
            {"pluginid": "-1", "alertRef": "-1", "name": "Open redirect", "riskcode": "1"},
            {"pluginid": "50000", "name": "Script A"},
            {"pluginid": "50000", "name": "Script B"}]}}"#;
        let issues = group(read(file).unwrap().observations);
        let titles: Vec<_> = issues.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Weak password", "Open redirect", "Script A", "Script B"]
        );
        assert_eq!(issues[1].level, Level::Low);
        assert_eq!(issues[1].check_ids, ["Open redirect", "-1"]);
    }

    #[test]
    fn xml_report() {
        check(&issues("zap.xml"));
    }

    #[test]
    fn json_report() {
        check(&issues("zap.json"));
    }
}
