//! Burp Suite XML issue export: `issues / issue`.
//!
//! An issue is one problem at one place: `type` (the issue type index, decimal), `name`,
//! `host` (base URL, with an `ip` attribute), `path`, `location` (path plus the insertion
//! point, e.g. `/search [q parameter]`), `severity` (High, Medium, Low, Information, or False
//! positive), `confidence` (Certain, Firm, Tentative) and HTML texts: `issueBackground`,
//! `remediationBackground`, `issueDetail`, `remediationDetail`, `references`,
//! `vulnerabilityClassifications`. Requests and responses (`requestresponse`, optionally
//! base64-encoded) are not imported.

use roxmltree::Node;

use super::{child_html, child_text, children};
use crate::builtin::scans::model::{Observation, Tool, level_from_word};
use crate::builtin::scans::text;

pub fn read(root: Node) -> Vec<Observation> {
    children(root, "issue").filter_map(observation).collect()
}

fn observation(issue: Node) -> Option<Observation> {
    let severity = child_text(issue, "severity");
    // Issues the tester marked as false positives are not offered.
    if severity.eq_ignore_ascii_case("false positive") {
        return None;
    }
    let title = child_text(issue, "name");
    let type_id = child_text(issue, "type");
    let check = if type_id.is_empty() {
        title.clone()
    } else {
        type_id
    };
    if check.is_empty() {
        return None;
    }
    let host = child_text(issue, "host");
    let path = child_text(issue, "path");
    let place = child_text(issue, "location");
    let location = if place.starts_with('/') {
        format!("{}{place}", host.trim_end_matches('/'))
    } else if !path.is_empty() {
        format!("{}{path}", host.trim_end_matches('/'))
    } else {
        host.clone()
    };

    let references_html = format!(
        "{}{}",
        child_html(issue, "references"),
        child_html(issue, "vulnerabilityClassifications")
    );
    let mut remediation = text::html(&child_html(issue, "remediationBackground"));
    let remediation_detail = text::html(&child_html(issue, "remediationDetail"));
    if remediation.is_empty() {
        remediation = remediation_detail.clone();
    }

    let mut evidence = Vec::new();
    let confidence = child_text(issue, "confidence");
    if !confidence.is_empty() {
        evidence.push(format!("Confidence: {}", text::plain(&confidence)));
    }
    let detail = text::html(&child_html(issue, "issueDetail"));
    if !detail.is_empty() {
        evidence.push(detail);
    }
    // Item lists (e.g. the affected cookies) are shown as a list.
    let items: Vec<String> = children(issue, "issueDetailItems")
        .flat_map(|i| children(i, "issueDetailItem"))
        .map(|i| format!("- {}", text::plain(super::text_of(i).trim())))
        .collect();
    if !items.is_empty() {
        evidence.push(items.join("\n"));
    }
    if !remediation_detail.is_empty() && remediation_detail != remediation {
        evidence.push(remediation_detail);
    }

    Some(Observation {
        tool: Tool::Burp,
        check_ids: vec![check],
        title,
        level: level_from_word(&severity),
        cvss: None,
        location,
        summary: String::new(),
        description: text::html(&child_html(issue, "issueBackground")),
        remediation,
        references: text::links(&references_html),
        evidence: (!evidence.is_empty()).then(|| evidence.join("\n\n")),
    })
}

#[cfg(test)]
mod tests {
    use crate::builtin::scans::model::{Tool, group};
    use crate::builtin::scans::read::read;
    use axiom_cvss::Level;

    #[test]
    fn issues_are_grouped_by_type() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/scans/burp.xml"
        ))
        .unwrap();
        let f = read(&data).unwrap();
        assert_eq!(f.tool, Tool::Burp);
        let issues = group(f.observations);
        assert_eq!(issues.len(), 3, "the false positive is skipped");
        let xss = &issues[0];
        assert_eq!(xss.key, "burp:2097920");
        assert_eq!(xss.title, "Cross-site scripting (reflected)");
        assert_eq!(xss.level, Level::High);
        assert_eq!(
            xss.locations,
            vec![
                "https://shop.example.test/search [q parameter]",
                "https://shop.example.test/item [id parameter]",
            ]
        );
        assert!(
            xss.description
                .starts_with("Reflected cross-site scripting"),
            "{}",
            xss.description
        );
        assert!(!xss.description.contains('<') || xss.description.contains("\\<"));
        assert!(
            xss.remediation.contains("- Input should be validated"),
            "{}",
            xss.remediation
        );
        assert_eq!(
            xss.references,
            vec![
                "https://portswigger.net/web-security/cross-site-scripting/reflected",
                "https://cwe.mitre.org/data/definitions/79.html",
            ]
        );
        let (loc, ev) = &xss.evidence[0];
        assert_eq!(loc, "https://shop.example.test/search [q parameter]");
        assert!(
            ev.starts_with("Confidence: Certain\n\nThe value of the **q** request parameter"),
            "{ev}"
        );
        let cookie = &issues[1];
        assert_eq!(cookie.level, Level::Info);
        assert_eq!(cookie.locations, vec!["https://shop.example.test/"]);
        assert!(
            cookie.evidence[0].1.contains("- session\\_id"),
            "{:?}",
            cookie.evidence
        );
        let tls = &issues[2];
        assert_eq!(tls.level, Level::Medium);
        assert_eq!(
            tls.remediation,
            "Configure the server to use TLS 1.2 or later."
        );
    }
}
