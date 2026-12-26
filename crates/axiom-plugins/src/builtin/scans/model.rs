//! What every reader produces: one [`Observation`] per scanner result and place, and the
//! issues ([`Issue`]) they are grouped into.

use axiom_cvss::Level;

/// Scanners whose exports can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tool {
    Nessus,
    Nmap,
    Burp,
    Zap,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Nessus, Tool::Nmap, Tool::Burp, Tool::Zap];

    /// Identifier used in API answers and template tags.
    pub fn key(self) -> &'static str {
        match self {
            Tool::Nessus => "nessus",
            Tool::Nmap => "nmap",
            Tool::Burp => "burp",
            Tool::Zap => "zap",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Nessus => "Nessus",
            Tool::Nmap => "Nmap",
            Tool::Burp => "Burp Suite",
            Tool::Zap => "OWASP ZAP",
        }
    }

    /// Accepted exports, for the user.
    pub fn inputs(self) -> &'static str {
        match self {
            Tool::Nessus => ".nessus file",
            Tool::Nmap => "XML output (-oX)",
            Tool::Burp => "XML issue export",
            Tool::Zap => "XML or JSON report",
        }
    }

    /// What the check id in template tags is for this tool.
    pub fn check_id_hint(self) -> &'static str {
        match self {
            Tool::Nessus => "plugin ID",
            Tool::Nmap => "always open-services",
            Tool::Burp => "issue type (decimal)",
            Tool::Zap => "alert reference or plugin id",
        }
    }
}

/// One result of a scanner at one place (host and port, URL…).
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub tool: Tool,
    /// Ids of the check that produced the result, most specific first (never empty).
    pub check_ids: Vec<String>,
    pub title: String,
    pub level: Level,
    /// A CVSS vector the scanner provides (already in the form AXIOM stores).
    pub cvss: Option<String>,
    /// The affected component as shown in the report.
    pub location: String,
    /// Markdown texts of the check (the same for every place it was found).
    pub summary: String,
    pub description: String,
    pub remediation: String,
    pub references: Vec<String>,
    /// What the scanner saw at this place (plain text, shown as a code block).
    pub evidence: Option<String>,
}

impl Observation {
    /// Grouping key: results with the same tool and check form one finding.
    pub fn group_key(&self) -> String {
        format!("{}:{}", self.tool.key(), self.check_ids[0])
    }
}

/// Every observation of one check, merged.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub key: String,
    pub tool: Tool,
    pub check_ids: Vec<String>,
    pub title: String,
    /// The highest level of the merged observations.
    pub level: Level,
    pub cvss: Option<String>,
    /// Affected components in the order they were first seen, without duplicates.
    pub locations: Vec<String>,
    pub summary: String,
    pub description: String,
    pub remediation: String,
    pub references: Vec<String>,
    /// `(location, evidence)` in the order seen.
    pub evidence: Vec<(String, String)>,
}

/// Merges observations into issues (first-seen order of the checks). Texts come from the
/// first observation of a check that has them; references are united.
pub fn group(observations: Vec<Observation>) -> Vec<Issue> {
    let mut issues: Vec<Issue> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for o in observations {
        let key = o.group_key();
        let i = *index.entry(key.clone()).or_insert_with(|| {
            issues.push(Issue {
                key,
                tool: o.tool,
                check_ids: o.check_ids.clone(),
                title: o.title.clone(),
                level: o.level,
                cvss: None,
                locations: Vec::new(),
                summary: String::new(),
                description: String::new(),
                remediation: String::new(),
                references: Vec::new(),
                evidence: Vec::new(),
            });
            issues.len() - 1
        });
        let issue = &mut issues[i];
        issue.level = issue.level.max(o.level);
        if issue.cvss.is_none() {
            issue.cvss = o.cvss;
        }
        for (dst, src) in [
            (&mut issue.summary, o.summary),
            (&mut issue.description, o.description),
            (&mut issue.remediation, o.remediation),
        ] {
            if dst.trim().is_empty() {
                *dst = src;
            }
        }
        for r in o.references {
            if !issue.references.contains(&r) {
                issue.references.push(r);
            }
        }
        if !o.location.is_empty() && !issue.locations.contains(&o.location) {
            issue.locations.push(o.location.clone());
        }
        if let Some(e) = o.evidence.filter(|e| !e.trim().is_empty())
            && !issue
                .evidence
                .iter()
                .any(|(l, x)| *l == o.location && *x == e)
        {
            issue.evidence.push((o.location, e));
        }
    }
    issues
}

/// Level from a scanner's word for it (`High`, `Information`, `None`, …).
pub fn level_from_word(word: &str) -> Level {
    match word.trim().to_ascii_lowercase().as_str() {
        "critical" => Level::Critical,
        "high" => Level::High,
        "medium" | "moderate" => Level::Medium,
        "low" => Level::Low,
        _ => Level::Info,
    }
}

/// Whether `s` is a CVSS vector AXIOM can score (any supported version).
pub fn valid_vector(s: &str) -> bool {
    axiom_cvss::Vector::parse(s).is_ok()
}

/// Link for a CVE id.
pub fn cve_link(id: &str) -> String {
    format!("https://www.cve.org/CVERecord?id={}", id.trim())
}

/// Link for a CWE number (`79` or `CWE-79`).
pub fn cwe_link(id: &str) -> Option<String> {
    let n = id.trim().trim_start_matches("CWE-").trim();
    (!n.is_empty() && n != "0" && n != "-1" && n.chars().all(|c| c.is_ascii_digit()))
        .then(|| format!("https://cwe.mitre.org/data/definitions/{n}.html"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(check: &str, loc: &str, level: Level) -> Observation {
        Observation {
            tool: Tool::Nessus,
            check_ids: vec![check.into()],
            title: format!("Check {check}"),
            level,
            cvss: None,
            location: loc.into(),
            summary: String::new(),
            description: if loc == "b" {
                "from b".into()
            } else {
                String::new()
            },
            remediation: String::new(),
            references: vec![format!("ref-{loc}")],
            evidence: Some(format!("seen at {loc}")),
        }
    }

    #[test]
    fn groups_by_check() {
        let issues = group(vec![
            obs("1", "a", Level::Low),
            obs("2", "a", Level::Info),
            obs("1", "b", Level::High),
            obs("1", "a", Level::Low),
        ]);
        assert_eq!(issues.len(), 2);
        let first = &issues[0];
        assert_eq!(first.key, "nessus:1");
        assert_eq!(first.locations, vec!["a", "b"]);
        assert_eq!(first.level, Level::High);
        assert_eq!(first.description, "from b");
        assert_eq!(first.references, vec!["ref-a", "ref-b"]);
        assert_eq!(first.evidence.len(), 2);
    }

    #[test]
    fn levels_and_links() {
        assert_eq!(level_from_word("Information"), Level::Info);
        assert_eq!(level_from_word(" HIGH "), Level::High);
        assert_eq!(
            cwe_link("CWE-79").as_deref(),
            Some("https://cwe.mitre.org/data/definitions/79.html")
        );
        assert_eq!(cwe_link("-1"), None);
        assert_eq!(cwe_link("0"), None);
    }
}
