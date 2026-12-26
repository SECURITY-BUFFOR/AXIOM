//! Bundled CWE catalogue (MITRE CWE, all entries that are not deprecated).
//!
//! Source: MITRE's complete CWE list <https://cwe.mitre.org/data/xml/cwec_latest.xml.zip>
//! (CWE version 5.0, 2026-10-28), cross-checked against the comprehensive view
//! <https://cwe.mitre.org/data/csv/2000.csv.zip>. CWE content is © The MITRE Corporation and
//! used under the CWE terms of use (<https://cwe.mitre.org/about/termsofuse.html>). The data file
//! keeps, per entry, its id, kind, status, name, short description and parent.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// What a CWE entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CweKind {
    /// A weakness (pillar, class, base or variant).
    Weakness,
    /// A category that groups weaknesses (listed as "Grouping" in CWE 5.0), such as CWE-16.
    Category,
}

/// One entry of the catalogue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CweEntry {
    pub id: u32,
    pub kind: CweKind,
    /// MITRE status: `Stable`, `Draft`, `Incomplete` or `Obsolete`.
    pub status: String,
    pub name: String,
    pub description: String,
    /// For weaknesses, the primary parent (`ChildOf` in the research view 1000, else another
    /// `ChildOf` given by MITRE that is not deprecated). `None` for the top-level pillars, for
    /// categories (MITRE gives them members, not a parent), and for CWE-378 and CWE-379, whose
    /// only listed parent (CWE-377) is deprecated.
    pub parent: Option<u32>,
}

impl CweEntry {
    /// `CWE-<id>`.
    pub fn reference(&self) -> String {
        format!("CWE-{}", self.id)
    }
}

#[derive(Deserialize)]
struct DataFile {
    version: String,
    date: String,
    entries: Vec<CweEntry>,
}

struct Catalogue {
    version: String,
    date: String,
    entries: Vec<CweEntry>,
    by_id: HashMap<u32, usize>,
}

fn data() -> &'static Catalogue {
    static DATA: OnceLock<Catalogue> = OnceLock::new();
    DATA.get_or_init(|| {
        let file: DataFile = serde_json::from_str(include_str!("../data/cwe.json"))
            .expect("bundled CWE data is valid JSON");
        let by_id = file
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id, i))
            .collect();
        Catalogue {
            version: file.version,
            date: file.date,
            entries: file.entries,
            by_id,
        }
    })
}

/// CWE version and release date of the bundled data.
pub fn catalogue_version() -> (&'static str, &'static str) {
    let d = data();
    (&d.version, &d.date)
}

/// All entries, ordered by id.
pub fn all() -> &'static [CweEntry] {
    &data().entries
}

/// The entry with this numeric id.
pub fn lookup(id: u32) -> Option<&'static CweEntry> {
    let d = data();
    d.by_id.get(&id).map(|&i| &d.entries[i])
}

/// Parses `CWE-<number>` (the form stored in `cwe` fields).
pub fn parse_reference(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("CWE-")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || digits.starts_with('0') {
        return None;
    }
    digits.parse().ok()
}

/// The entry for a `CWE-<number>` reference.
pub fn lookup_reference(text: &str) -> Option<&'static CweEntry> {
    parse_reference(text).and_then(lookup)
}

/// Direct children of a weakness in the research view.
pub fn children(id: u32) -> impl Iterator<Item = &'static CweEntry> {
    all().iter().filter(move |e| e.parent == Some(id))
}

/// The chain of parents of a weakness, nearest first.
pub fn ancestors(id: u32) -> Vec<&'static CweEntry> {
    let mut out = Vec::new();
    let mut current = lookup(id).and_then(|e| e.parent);
    while let Some(p) = current {
        let Some(e) = lookup(p) else { break };
        if out.iter().any(|x: &&CweEntry| x.id == e.id) {
            break;
        }
        out.push(e);
        current = e.parent;
    }
    out
}

/// Entries whose reference, name or description contains `text` (case-insensitive).
pub fn search(text: &str) -> Vec<&'static CweEntry> {
    let needle = text.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    all()
        .iter()
        .filter(|e| {
            e.reference().to_lowercase().contains(&needle)
                || e.name.to_lowercase().contains(&needle)
                || e.description.to_lowercase().contains(&needle)
        })
        .collect()
}
