//! Nessus v2 files (`.nessus`): `NessusClientData_v2 / Report / ReportHost / ReportItem`.
//!
//! A `ReportItem` is one plugin result on one port of one host. Its attributes give the port,
//! protocol, service name, severity (0 informational … 4 critical), plugin id and name; child
//! elements carry the texts (`synopsis`, `description`, `solution`), references (`see_also`,
//! `cve`, `cwe`), CVSS vectors and the `plugin_output` seen on that host.

use axiom_cvss::Level;
use roxmltree::Node;

use super::{child_text, children, text_of};
use crate::builtin::scans::model::{
    Observation, Tool, cve_link, cwe_link, level_from_word, valid_vector,
};
use crate::builtin::scans::text;

/// Longest plugin output kept per host.
const MAX_OUTPUT: usize = 4000;

pub fn read(root: Node) -> Vec<Observation> {
    let mut out = Vec::new();
    for host in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "ReportHost")
    {
        let name = host_name(host);
        for item in children(host, "ReportItem") {
            if let Some(o) = observation(&name, item) {
                out.push(o);
            }
        }
    }
    out
}

/// The host as named in the report (IP or name), else its `host-ip` property.
fn host_name(host: Node) -> String {
    let attr = host.attribute("name").unwrap_or_default().trim();
    if !attr.is_empty() {
        return attr.to_string();
    }
    children(host, "HostProperties")
        .flat_map(|p| children(p, "tag"))
        .find(|t| matches!(t.attribute("name"), Some("host-ip" | "host-fqdn")))
        .map(|t| text_of(t).trim().to_string())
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
    let mut add = |r: String| {
        if !r.is_empty() && !refs.contains(&r) {
            refs.push(r);
        }
    };
    for s in children(item, "see_also") {
        for url in text_of(s).split_whitespace() {
            if url.starts_with("http://") || url.starts_with("https://") {
                add(url.to_string());
            }
        }
    }
    for c in children(item, "cve") {
        let id = text_of(c).trim().to_string();
        if !id.is_empty() {
            add(cve_link(&id));
        }
    }
    for c in children(item, "cwe") {
        if let Some(l) = cwe_link(&text_of(c)) {
            add(l);
        }
    }
    refs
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

fn observation(host: &str, item: Node) -> Option<Observation> {
    let id = item
        .attribute("pluginID")
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = item
        .attribute("pluginName")
        .map(str::to_string)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| child_text(item, "plugin_name"));
    if id.is_empty() && title.trim().is_empty() {
        return None;
    }
    let check = if id.is_empty() {
        title.trim().to_string()
    } else {
        id
    };
    let output = child_text(item, "plugin_output");
    Some(Observation {
        tool: Tool::Nessus,
        check_ids: vec![check],
        title: title.trim().to_string(),
        level: level(item),
        cvss: cvss(item),
        location: location(host, item),
        summary: markdown(item, "synopsis"),
        description: markdown(item, "description"),
        remediation: markdown(item, "solution"),
        references: references(item),
        evidence: (!output.is_empty())
            .then(|| text::code_block(&text::truncate(&output, MAX_OUTPUT))),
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
