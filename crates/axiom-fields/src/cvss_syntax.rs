//! Syntax check of CVSS vectors (metric names and allowed values from the FIRST
//! specifications of CVSS v2.0, v3.0, v3.1 and v4.0). Scores are not computed here.

/// A CVSS version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CvssVersion {
    V2,
    V3_0,
    V3_1,
    V4_0,
}

impl CvssVersion {
    /// The prefix used in vectors and in `cvss_version` (`None` for v2, which has no prefix).
    pub fn prefix(self) -> Option<&'static str> {
        match self {
            CvssVersion::V2 => None,
            CvssVersion::V3_0 => Some("CVSS:3.0"),
            CvssVersion::V3_1 => Some("CVSS:3.1"),
            CvssVersion::V4_0 => Some("CVSS:4.0"),
        }
    }

    /// Parses a `cvss_version` setting (`CVSS:4.0`, `CVSS:3.1`, `CVSS:3.0`).
    pub fn from_setting(s: &str) -> Option<CvssVersion> {
        match s {
            "CVSS:4.0" => Some(CvssVersion::V4_0),
            "CVSS:3.1" => Some(CvssVersion::V3_1),
            "CVSS:3.0" => Some(CvssVersion::V3_0),
            _ => None,
        }
    }
}

/// `(metric, allowed values, mandatory)`.
type Metric = (&'static str, &'static [&'static str], bool);

const V2: &[Metric] = &[
    ("AV", &["L", "A", "N"], true),
    ("AC", &["H", "M", "L"], true),
    ("Au", &["M", "S", "N"], true),
    ("C", &["N", "P", "C"], true),
    ("I", &["N", "P", "C"], true),
    ("A", &["N", "P", "C"], true),
    ("E", &["U", "POC", "F", "H", "ND"], false),
    ("RL", &["OF", "TF", "W", "U", "ND"], false),
    ("RC", &["UC", "UR", "C", "ND"], false),
    ("CDP", &["N", "L", "LM", "MH", "H", "ND"], false),
    ("TD", &["N", "L", "M", "H", "ND"], false),
    ("CR", &["L", "M", "H", "ND"], false),
    ("IR", &["L", "M", "H", "ND"], false),
    ("AR", &["L", "M", "H", "ND"], false),
];

const V3: &[Metric] = &[
    ("AV", &["N", "A", "L", "P"], true),
    ("AC", &["L", "H"], true),
    ("PR", &["N", "L", "H"], true),
    ("UI", &["N", "R"], true),
    ("S", &["U", "C"], true),
    ("C", &["H", "L", "N"], true),
    ("I", &["H", "L", "N"], true),
    ("A", &["H", "L", "N"], true),
    ("E", &["X", "H", "F", "P", "U"], false),
    ("RL", &["X", "U", "W", "T", "O"], false),
    ("RC", &["X", "C", "R", "U"], false),
    ("CR", &["X", "H", "M", "L"], false),
    ("IR", &["X", "H", "M", "L"], false),
    ("AR", &["X", "H", "M", "L"], false),
    ("MAV", &["X", "N", "A", "L", "P"], false),
    ("MAC", &["X", "L", "H"], false),
    ("MPR", &["X", "N", "L", "H"], false),
    ("MUI", &["X", "N", "R"], false),
    ("MS", &["X", "U", "C"], false),
    ("MC", &["X", "H", "L", "N"], false),
    ("MI", &["X", "H", "L", "N"], false),
    ("MA", &["X", "H", "L", "N"], false),
];

const V4: &[Metric] = &[
    ("AV", &["N", "A", "L", "P"], true),
    ("AC", &["L", "H"], true),
    ("AT", &["N", "P"], true),
    ("PR", &["N", "L", "H"], true),
    ("UI", &["N", "P", "A"], true),
    ("VC", &["H", "L", "N"], true),
    ("VI", &["H", "L", "N"], true),
    ("VA", &["H", "L", "N"], true),
    ("SC", &["H", "L", "N"], true),
    ("SI", &["H", "L", "N"], true),
    ("SA", &["H", "L", "N"], true),
    ("E", &["X", "A", "P", "U"], false),
    ("CR", &["X", "H", "M", "L"], false),
    ("IR", &["X", "H", "M", "L"], false),
    ("AR", &["X", "H", "M", "L"], false),
    ("MAV", &["X", "N", "A", "L", "P"], false),
    ("MAC", &["X", "L", "H"], false),
    ("MAT", &["X", "N", "P"], false),
    ("MPR", &["X", "N", "L", "H"], false),
    ("MUI", &["X", "N", "P", "A"], false),
    ("MVC", &["X", "H", "L", "N"], false),
    ("MVI", &["X", "H", "L", "N"], false),
    ("MVA", &["X", "H", "L", "N"], false),
    ("MSC", &["X", "H", "L", "N"], false),
    ("MSI", &["X", "S", "H", "L", "N"], false),
    ("MSA", &["X", "S", "H", "L", "N"], false),
    ("S", &["X", "N", "P"], false),
    ("AU", &["X", "N", "Y"], false),
    ("R", &["X", "A", "U", "I"], false),
    ("V", &["X", "D", "C"], false),
    ("RE", &["X", "L", "M", "H"], false),
    ("U", &["X", "Clear", "Green", "Amber", "Red"], false),
];

/// The version of a vector, from its prefix (or v2 when it has the v2 base metrics).
pub fn detect_version(vector: &str) -> Option<CvssVersion> {
    if vector.starts_with("CVSS:4.0/") {
        Some(CvssVersion::V4_0)
    } else if vector.starts_with("CVSS:3.1/") {
        Some(CvssVersion::V3_1)
    } else if vector.starts_with("CVSS:3.0/") {
        Some(CvssVersion::V3_0)
    } else if !vector.starts_with("CVSS:") && check(vector, V2) {
        Some(CvssVersion::V2)
    } else {
        None
    }
}

/// True when the vector is a complete, well-formed vector of its version.
pub fn is_valid_vector(vector: &str) -> bool {
    let Some(version) = detect_version(vector) else {
        return false;
    };
    match version {
        CvssVersion::V2 => true,
        CvssVersion::V3_0 | CvssVersion::V3_1 => check(&vector[9..], V3),
        CvssVersion::V4_0 => check(&vector[9..], V4),
    }
}

fn check(body: &str, table: &[Metric]) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    for part in body.split('/') {
        let Some((name, value)) = part.split_once(':') else {
            return false;
        };
        let Some((_, allowed, _)) = table.iter().find(|(m, _, _)| *m == name) else {
            return false;
        };
        if !allowed.contains(&value) || seen.contains(&name) {
            return false;
        }
        seen.push(name);
    }
    table
        .iter()
        .filter(|(_, _, mandatory)| *mandatory)
        .all(|(m, _, _)| seen.contains(m))
}
