//! Splitting a vector string into metrics and checking them against a version's metric table.

use std::collections::HashMap;

use crate::{CvssError, Version};

/// One metric of a version: its abbreviation, the allowed values and whether the base group
/// requires it.
pub(crate) struct MetricDef {
    pub key: &'static str,
    pub values: &'static [&'static str],
    pub required: bool,
}

const fn req(key: &'static str, values: &'static [&'static str]) -> MetricDef {
    MetricDef {
        key,
        values,
        required: true,
    }
}

const fn opt(key: &'static str, values: &'static [&'static str]) -> MetricDef {
    MetricDef {
        key,
        values,
        required: false,
    }
}

/// CVSS v2.0 guide, table 13.
const V2: &[MetricDef] = &[
    req("AV", &["L", "A", "N"]),
    req("AC", &["H", "M", "L"]),
    req("Au", &["M", "S", "N"]),
    req("C", &["N", "P", "C"]),
    req("I", &["N", "P", "C"]),
    req("A", &["N", "P", "C"]),
    opt("E", &["U", "POC", "F", "H", "ND"]),
    opt("RL", &["OF", "TF", "W", "U", "ND"]),
    opt("RC", &["UC", "UR", "C", "ND"]),
    opt("CDP", &["N", "L", "LM", "MH", "H", "ND"]),
    opt("TD", &["N", "L", "M", "H", "ND"]),
    opt("CR", &["L", "M", "H", "ND"]),
    opt("IR", &["L", "M", "H", "ND"]),
    opt("AR", &["L", "M", "H", "ND"]),
];

/// CVSS v3.0 and v3.1 specifications, section 6 (vector string).
const V3: &[MetricDef] = &[
    req("AV", &["N", "A", "L", "P"]),
    req("AC", &["L", "H"]),
    req("PR", &["N", "L", "H"]),
    req("UI", &["N", "R"]),
    req("S", &["U", "C"]),
    req("C", &["H", "L", "N"]),
    req("I", &["H", "L", "N"]),
    req("A", &["H", "L", "N"]),
    opt("E", &["X", "H", "F", "P", "U"]),
    opt("RL", &["X", "U", "W", "T", "O"]),
    opt("RC", &["X", "C", "R", "U"]),
    opt("CR", &["X", "H", "M", "L"]),
    opt("IR", &["X", "H", "M", "L"]),
    opt("AR", &["X", "H", "M", "L"]),
    opt("MAV", &["X", "N", "A", "L", "P"]),
    opt("MAC", &["X", "L", "H"]),
    opt("MPR", &["X", "N", "L", "H"]),
    opt("MUI", &["X", "N", "R"]),
    opt("MS", &["X", "U", "C"]),
    opt("MC", &["X", "H", "L", "N"]),
    opt("MI", &["X", "H", "L", "N"]),
    opt("MA", &["X", "H", "L", "N"]),
];

/// CVSS v4.0 specification, section 7 (vector string).
const V4: &[MetricDef] = &[
    req("AV", &["N", "A", "L", "P"]),
    req("AC", &["L", "H"]),
    req("AT", &["N", "P"]),
    req("PR", &["N", "L", "H"]),
    req("UI", &["N", "P", "A"]),
    req("VC", &["H", "L", "N"]),
    req("VI", &["H", "L", "N"]),
    req("VA", &["H", "L", "N"]),
    req("SC", &["H", "L", "N"]),
    req("SI", &["H", "L", "N"]),
    req("SA", &["H", "L", "N"]),
    opt("E", &["X", "A", "P", "U"]),
    opt("CR", &["X", "H", "M", "L"]),
    opt("IR", &["X", "H", "M", "L"]),
    opt("AR", &["X", "H", "M", "L"]),
    opt("MAV", &["X", "N", "A", "L", "P"]),
    opt("MAC", &["X", "L", "H"]),
    opt("MAT", &["X", "N", "P"]),
    opt("MPR", &["X", "N", "L", "H"]),
    opt("MUI", &["X", "N", "P", "A"]),
    opt("MVC", &["X", "H", "L", "N"]),
    opt("MVI", &["X", "H", "L", "N"]),
    opt("MVA", &["X", "H", "L", "N"]),
    opt("MSC", &["X", "H", "L", "N"]),
    opt("MSI", &["X", "S", "H", "L", "N"]),
    opt("MSA", &["X", "S", "H", "L", "N"]),
    opt("S", &["X", "N", "P"]),
    opt("AU", &["X", "N", "Y"]),
    opt("R", &["X", "A", "U", "I"]),
    opt("V", &["X", "D", "C"]),
    opt("RE", &["X", "L", "M", "H"]),
    opt("U", &["X", "Clear", "Green", "Amber", "Red"]),
];

fn table(version: Version) -> &'static [MetricDef] {
    match version {
        Version::V2 => V2,
        Version::V3_0 | Version::V3_1 => V3,
        Version::V4_0 => V4,
    }
}

/// Metric values of a valid vector, keyed by abbreviation. Values point into the static
/// tables above, so lookups compare against the canonical spelling.
#[derive(Debug, Clone)]
pub(crate) struct Metrics(HashMap<&'static str, &'static str>);

impl Metrics {
    /// The value given in the vector, if any.
    pub fn get(&self, key: &str) -> Option<&'static str> {
        self.0.get(key).copied()
    }

    /// The value given in the vector, or `default` when absent.
    pub fn value(&self, key: &str, default: &'static str) -> &'static str {
        self.get(key).unwrap_or(default)
    }

    /// True when any of `keys` is present with a value other than "not defined".
    pub fn any_defined(&self, keys: &[&str], not_defined: &str) -> bool {
        keys.iter()
            .any(|k| self.get(k).is_some_and(|v| v != not_defined))
    }
}

/// Strip the wrappers some tools put around v2 vectors: surrounding parentheses (NVD style)
/// and a `CVSS2#` prefix (scanner style).
fn unwrap_v2(s: &str) -> &str {
    let s = s
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .unwrap_or(s);
    s.strip_prefix("CVSS2#").unwrap_or(s)
}

/// Detect the version of a (trimmed, non-empty) vector and return the metric part.
fn split_version(s: &str) -> Result<(Version, &str), CvssError> {
    for (prefix, version) in [
        ("CVSS:4.0/", Version::V4_0),
        ("CVSS:3.1/", Version::V3_1),
        ("CVSS:3.0/", Version::V3_0),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return Ok((version, rest));
        }
    }
    if s.starts_with("CVSS:") {
        return Err(CvssError::UnknownVersion);
    }
    Ok((Version::V2, unwrap_v2(s)))
}

/// Parse and validate a vector. `s` must already be trimmed and non-empty.
pub(crate) fn read_metrics(s: &str) -> Result<(Version, Metrics), CvssError> {
    let (version, body) = split_version(s)?;
    let defs = table(version);
    let mut map: HashMap<&'static str, &'static str> = HashMap::new();
    for part in body.split('/') {
        let (key, value) = part
            .split_once(':')
            .ok_or_else(|| CvssError::Malformed(part.to_string()))?;
        let def = defs
            .iter()
            .find(|d| d.key == key)
            .ok_or_else(|| CvssError::UnknownMetric(key.to_string()))?;
        let canonical = def
            .values
            .iter()
            .find(|v| **v == value)
            .ok_or_else(|| CvssError::InvalidValue(key.to_string(), value.to_string()))?;
        if map.insert(def.key, canonical).is_some() {
            return Err(CvssError::DuplicateMetric(key.to_string()));
        }
    }
    if let Some(missing) = defs.iter().find(|d| d.required && !map.contains_key(d.key)) {
        return Err(CvssError::MissingMetric(missing.key.to_string()));
    }
    Ok((version, Metrics(map)))
}
