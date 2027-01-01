//! Nessus v2 files (`.nessus`): `NessusClientData_v2 / Report / ReportHost / ReportItem`.
//!
//! A `ReportItem` is one plugin result on one port of one host. Its attributes give the port,
//! protocol, service name, severity (0 informational … 4 critical), plugin id and name; child
//! elements carry the texts (`synopsis`, `description`, `solution`), references (`see_also`,
//! `cve`, `cwe`), CVSS vectors and the `plugin_output` seen on that host. The results of compliance
//! checks share one plugin and carry the name of the check in `cm:compliance-check-name`.

use axiom_cvss::Level;
use roxmltree::Node;

use super::{ReadError, Results, child_text, children, short_name, text_of};
use crate::builtin::scans::model::{
    Observation, Place, Tool, check_ids, cve_link, cwe_link, level_from_word, valid_vector,
};
use crate::builtin::scans::text;

/// Longest plugin output kept per host.
const MAX_OUTPUT: usize = 4000;

pub fn read(root: Node) -> Result<Vec<Observation>, ReadError> {
    let mut out = Results::default();
    for host in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "ReportHost")
    {
        let name = host_name(host);
        for item in children(host, "ReportItem") {
            if let Some(o) = observation(&name, item) {
                out.add(o)?;
            }
        }
    }
    Ok(out.observations)
}

/// The host as named in the report (IP or name), else its `host-ip` property.
fn host_name(host: Node) -> String {
    let attr = host.attribute("name").unwrap_or_default().trim();
    if !attr.is_empty() {
        return short_name(attr);
    }
    children(host, "HostProperties")
        .flat_map(|p| children(p, "tag"))
        .find(|t| matches!(t.attribute("name"), Some("host-ip" | "host-fqdn")))
        .map(|t| short_name(&text_of(t)))
        .unwrap_or_else(|| "unknown host".into())
}

fn level(item: Node) -> Level {
    match item.attribute("severity").map(str::trim) {
        Some("4") => Level::Critical,
        Some("3") => Level::High,
        Some("2") => Level::Medium,
        Some("1") => Level::Low,
        Some("0") => Level::Info,
        _ => level_from_word(&child_text(item, "risk_factor")),
    }
}

/// The CVSS vector to store: v3 first (Nessus writes it with or without the `CVSS:3.0/`
/// prefix), then v4, then v2 (without the `CVSS2#` prefix). Invalid vectors are ignored.
fn cvss(item: Node) -> Option<String> {
    let v3 = child_text(item, "cvss3_vector");
    let v3 = if v3.is_empty() || v3.starts_with("CVSS:") {
        v3
    } else {
        format!("CVSS:3.0/{v3}")
    };
    let v4 = child_text(item, "cvss4_vector");
    let v4 = if v4.is_empty() || v4.starts_with("CVSS:") {
        v4
    } else {
        format!("CVSS:4.0/{v4}")
    };
    let v2 = child_text(item, "cvss_vector");
    let v2 = v2.strip_prefix("CVSS2#").unwrap_or(&v2).to_string();
    [v3, v4, v2]
        .into_iter()
        .find(|v| !v.is_empty() && valid_vector(v))
}

fn location(host: &str, item: Node) -> String {
    let port = item.attribute("port").unwrap_or("0").trim();
    let proto = item.attribute("protocol").unwrap_or("tcp").trim();
    let svc = item.attribute("svc_name").unwrap_or_default().trim();
    let mut loc = host.to_string();
    if !port.is_empty() && port != "0" {
        loc.push_str(&format!(":{port}/{proto}"));
        // Nessus marks guessed service names with a trailing "?".
        let svc = svc.trim_end_matches('?');
        if !svc.is_empty() && svc != "general" {
            loc.push_str(&format!(" ({svc})"));
        }
    }
    loc
}

fn references(item: Node) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    for s in children(item, "see_also") {
        for url in text_of(s).split_whitespace() {
            if url.starts_with("http://") || url.starts_with("https://") {
                refs.push(url.to_string());
            }
        }
    }
    for c in children(item, "cve") {
        let id = text_of(c).trim().to_string();
        if !id.is_empty() {
            refs.push(cve_link(&id));
        }
    }
    for c in children(item, "cwe") {
        if let Some(l) = cwe_link(&text_of(c)) {
            refs.push(l);
        }
    }
    text::unique(refs)
}

/// Nessus writes `n/a` for texts it does not have.
fn markdown(item: Node, name: &str) -> String {
    let t = child_text(item, name);
    if t.eq_ignore_ascii_case("n/a") {
        String::new()
    } else {
        text::plain(&t)
    }
}

/// The name of a compliance check. A host that passed is not affected like those that failed.
fn compliance_check(item: Node) -> Option<String> {
    let name = Some(child_text(item, "compliance-check-name")).filter(|n| !n.is_empty())?;
    let passed = child_text(item, "compliance-result").eq_ignore_ascii_case("passed");
    Some(if passed {
        format!("{name} (passed)")
    } else {
        name
    })
}

fn observation(host: &str, item: Node) -> Option<Observation> {
    let id = item
        .attribute("pluginID")
        .unwrap_or_default()
        .trim()
        .to_string();
    let compliance = compliance_check(item);
    let shared = id.is_empty() || compliance.is_some();
    let title = compliance.unwrap_or_else(|| {
        item.attribute("pluginName")
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| child_text(item, "plugin_name"))
    });
    let check_ids = check_ids(shared, &id, &title);
    if check_ids.is_empty() {
        return None;
    }
    let output = child_text(item, "plugin_output");
    Some(Observation {
        tool: Tool::Nessus,
        check_ids,
        title,
        level: level(item),
        cvss: cvss(item),
        places: vec![Place {
            location: location(host, item),
            evidence: (!output.is_empty())
                .then(|| text::code_block(&text::truncate(&output, MAX_OUTPUT))),
        }],
        summary: markdown(item, "synopsis"),
        description: markdown(item, "description"),
        remediation: markdown(item, "solution"),
        references: references(item),
    })
}

#[cfg(test)]
mod tests {
    use crate::builtin::scans::model::{Tool, group};
    use crate::builtin::scans::read::read;
    use axiom_cvss::Level;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn compliance_checks_are_findings_of_their_own() {
        let item = |host: &str, name: &str, result: &str, severity: u8| {
            format!(
                "<ReportHost name=\"{host}\"><ReportItem port=\"0\" pluginID=\"21156\" pluginName=\"Windows Compliance Checks\" severity=\"{severity}\">\
                 <description>{name} : [{result}]</description><cm:compliance-check-name>{name}</cm:compliance-check-name>\
                 <cm:compliance-result>{result}</cm:compliance-result></ReportItem></ReportHost>"
            )
        };
        let file = format!(
            "<NessusClientData_v2><Report xmlns:cm=\"http://www.nessus.org/cm\">{}{}{}{}</Report></NessusClientData_v2>",
            item("a", "1.1 Password history", "FAILED", 3),
            item("a", "1.2 Password length", "FAILED", 3),
            item("b", "1.1 Password history", "PASSED", 0),
            item("c", "1.1 Password history", "FAILED", 3)
        );
        let issues = group(read(file.as_bytes()).unwrap().observations);
        let found: Vec<_> = issues
            .iter()
            .map(|i| (i.title.as_str(), i.level, i.locations.join(" ")))
            .collect();
        assert_eq!(
            found,
            [
                ("1.1 Password history", Level::High, "a c".into()),
                ("1.2 Password length", Level::High, "a".into()),
                ("1.1 Password history (passed)", Level::Info, "b".into()),
            ]
        );
        assert_eq!(issues[0].check_ids, ["1.1 Password history", "21156"]);
    }

    #[test]
    fn reads_the_sample() {
        let f = read(&fixture("sample.nessus")).unwrap();
        assert_eq!(f.tool, Tool::Nessus);
        assert_eq!(f.observations.len(), 4);
        let issues = group(f.observations);
        assert_eq!(issues.len(), 3);
        let tls = &issues[0];
        assert_eq!(tls.key, "nessus:900001");
        assert_eq!(tls.title, "Weak TLS protocol enabled");
        assert_eq!(tls.level, Level::High);
        assert_eq!(
            tls.cvss.as_deref(),
            Some("CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N")
        );
        assert_eq!(
            tls.locations,
            vec!["10.0.0.5:443/tcp (www)", "10.0.0.6:443/tcp (www)"]
        );
        assert_eq!(
            tls.references,
            vec![
                "https://example.org/tls-guidance",
                "https://www.cve.org/CVERecord?id=CVE-2014-3566"
            ]
        );
        assert_eq!(issues[1].level, Level::Info);
        assert_eq!(issues[1].locations, vec!["10.0.0.5"]);
        assert_eq!(issues[2].level, Level::Low);
        assert_eq!(issues[2].cvss, None);
    }

    #[test]
    fn reads_vectors_properties_and_output() {
        let f = read(&fixture("scans/extended.nessus")).unwrap();
        let issues = group(f.observations);
        let by = |k: &str| issues.iter().find(|i| i.key == k).unwrap();
        // v3 with prefix, kept as it is.
        let ssl = by("nessus:51192");
        assert_eq!(
            ssl.cvss.as_deref(),
            Some("CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:N")
        );
        assert_eq!(ssl.level, Level::Medium);
        assert_eq!(ssl.locations, vec!["web01.example.test:8443/tcp (https)"]);
        assert!(ssl.evidence[0].1.starts_with("```\n"));
        assert!(ssl.evidence[0].1.contains("|-Subject : CN=web01"));
        assert_eq!(ssl.references.len(), 2, "{:?}", ssl.references);
        // Only a v2 vector: stored without the CVSS2# prefix.
        let old = by("nessus:10107");
        assert_eq!(old.cvss.as_deref(), Some("AV:N/AC:L/Au:N/C:P/I:N/A:N"));
        assert_eq!(old.remediation, "");
        // Critical with v4 and v3 vectors: v3 is preferred.
        let crit = by("nessus:200001");
        assert_eq!(crit.level, Level::Critical);
        assert!(crit.cvss.as_deref().unwrap().starts_with("CVSS:3.1/"));
        assert_eq!(
            crit.summary,
            "Remote code execution in the \\<admin\\> console."
        );
        // A host without a name attribute is named by its host-ip property.
        assert_eq!(crit.locations, vec!["192.0.2.20:9090/tcp"]);
        // An invalid vector is dropped; the severity attribute decides the level.
        let bad = by("nessus:200002");
        assert_eq!(bad.cvss, None);
        assert_eq!(bad.level, Level::Low);
        assert_eq!(
            bad.references,
            vec!["https://cwe.mitre.org/data/definitions/16.html"]
        );
    }
}
