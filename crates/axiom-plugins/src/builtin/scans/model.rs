//! What every reader produces: one [`Observation`] per scanner result with the places where it
//! was found, and the issues ([`Issue`]) they are grouped into.

use std::collections::{HashMap, HashSet};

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

/// Where a scanner found something.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// The affected component as shown in the report (host and port, URL…).
    pub location: String,
    /// What the scanner saw there (Markdown).
    pub evidence: Option<String>,
}

/// One result of a scanner.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub tool: Tool,
    /// Ids of the check that produced the result, most specific first (never empty).
    pub check_ids: Vec<String>,
    pub title: String,
    pub level: Level,
    /// A CVSS vector the scanner provides (already in the form AXIOM stores).
    pub cvss: Option<String>,
    /// Every place it was found at. A list, so that long texts are not copied for each of them.
    pub places: Vec<Place>,
    /// Markdown texts of the check (the same for every place).
    pub summary: String,
    pub description: String,
    pub remediation: String,
    pub references: Vec<String>,
}

impl Observation {
    /// Grouping key: results with the same tool, check and title form one finding. The check alone
    /// is not enough, because scanners give results of extensions, scripts and people one number.
    pub fn group_key(&self) -> String {
        let (check, title) = (&self.check_ids[0], &self.title);
        normalise(&format!("{}:{check}:{title}", self.tool.key()))
    }
}

/// A title without differences that nobody sees as one (case, spaces, line breaks).
pub fn normalise(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// Ids of a result, most specific first. Its name comes first when its number is `shared` by
/// results that have nothing to do with each other: template tags with it would fit them all.
pub fn check_ids(shared: bool, number: &str, name: &str) -> Vec<String> {
    let ids = if shared { [name, number] } else { [number, ""] };
    let ids = ids.into_iter().filter(|id| !id.is_empty());
    ids.map(str::to_string).collect()
}

/// Every observation of one check, merged.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    /// Tool and check, e.g. `nessus:51192`.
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

/// An issue while it is being merged, with what it has already.
struct Merging {
    issue: Issue,
    locations: HashSet<String>,
    evidence: HashSet<(String, String)>,
    references: HashSet<String>,
}

/// Merges observations into issues (first-seen order of the checks). Texts come from the
/// first observation of a check that has them; references are united.
pub fn group(observations: Vec<Observation>) -> Vec<Issue> {
    let mut issues: Vec<Merging> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for o in observations {
        let i = *index.entry(o.group_key()).or_insert_with(|| {
            issues.push(Merging {
                issue: Issue {
                    key: format!("{}:{}", o.tool.key(), o.check_ids[0]),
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
                },
                locations: HashSet::new(),
                evidence: HashSet::new(),
                references: HashSet::new(),
            });
            issues.len() - 1
        });
        issues[i].add(o);
    }
    issues.into_iter().map(|m| m.issue).collect()
}

impl Merging {
    fn add(&mut self, o: Observation) {
        let issue = &mut self.issue;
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
            if self.references.insert(r.clone()) {
                issue.references.push(r);
            }
        }
        for Place { location, evidence } in o.places {
            if !location.is_empty() && self.locations.insert(location.clone()) {
                issue.locations.push(location.clone());
            }
            if let Some(e) = evidence.filter(|e| !e.trim().is_empty()) {
                let seen = (location, e);
                if self.evidence.insert(seen.clone()) {
                    issue.evidence.push(seen);
                }
            }
        }
    }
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
            places: vec![Place {
                location: loc.into(),
                evidence: Some(format!("seen at {loc}")),
            }],
            summary: String::new(),
            description: if loc == "b" {
                "from b".into()
            } else {
                String::new()
            },
            remediation: String::new(),
            references: vec![format!("ref-{loc}")],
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
