//! CVSS vectors: version detection, validation, scores and qualitative levels.
//!
//! Implemented from FIRST's specifications: the CVSS v2.0 guide, the CVSS v3.0 and v3.1
//! specification documents and the CVSS v4.0 specification with its MacroVector lookup table.
//!
//! ```
//! let r = axiom_cvss::assess("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H");
//! assert_eq!(r.final_score, Some(9.9));
//! assert_eq!(r.level.as_str(), "critical");
//! ```

mod parse;
mod v2;
mod v3;
mod v4;
#[rustfmt::skip]
mod v4_table;

use std::fmt;

use serde::Serialize;

/// CVSS version of a vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Version {
    #[serde(rename = "CVSS:2.0")]
    V2,
    #[serde(rename = "CVSS:3.0")]
    V3_0,
    #[serde(rename = "CVSS:3.1")]
    V3_1,
    #[serde(rename = "CVSS:4.0")]
    V4_0,
}

impl Version {
    /// Identifier as used in design field definitions (`cvss_version`): `CVSS:4.0`, `CVSS:3.1`,
    /// `CVSS:3.0`; v2 vectors, which carry no prefix, are reported as `CVSS:2.0`.
    pub fn as_str(self) -> &'static str {
        match self {
            Version::V2 => "CVSS:2.0",
            Version::V3_0 => "CVSS:3.0",
            Version::V3_1 => "CVSS:3.1",
            Version::V4_0 => "CVSS:4.0",
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Qualitative severity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl Level {
    /// All levels, most severe first.
    pub const ALL: [Level; 5] = [
        Level::Critical,
        Level::High,
        Level::Medium,
        Level::Low,
        Level::Info,
    ];

    /// `critical`, `high`, `medium`, `low` or `info`.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Critical => "critical",
            Level::High => "high",
            Level::Medium => "medium",
            Level::Low => "low",
            Level::Info => "info",
        }
    }

    /// 5 for critical down to 1 for info.
    pub fn number(self) -> u8 {
        match self {
            Level::Critical => 5,
            Level::High => 4,
            Level::Medium => 3,
            Level::Low => 2,
            Level::Info => 1,
        }
    }

    /// Parse a level name (`critical` … `info`).
    pub fn parse(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.as_str() == s)
    }

    /// Level of a score: 9.0–10.0 critical, 7.0–8.9 high, 4.0–6.9 medium, 0.1–3.9 low,
    /// 0 or no score info.
    pub fn for_score(score: Option<f64>) -> Level {
        match score {
            Some(s) if s >= 9.0 => Level::Critical,
            Some(s) if s >= 7.0 => Level::High,
            Some(s) if s >= 4.0 => Level::Medium,
            Some(s) if s > 0.0 => Level::Low,
            _ => Level::Info,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Level of a score (see [`Level::for_score`]).
pub fn rating_for_score(score: Option<f64>) -> Level {
    Level::for_score(score)
}

/// Why a string is not a valid CVSS vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CvssError {
    /// Empty or `n/a`: no vector given.
    Empty,
    /// A `CVSS:` prefix other than 3.0, 3.1 or 4.0.
    UnknownVersion,
    /// A part that is not `metric:value`.
    Malformed(String),
    /// A metric the version does not define.
    UnknownMetric(String),
    /// A value the metric does not allow (metric, value).
    InvalidValue(String, String),
    /// A metric given more than once.
    DuplicateMetric(String),
    /// A mandatory base metric is missing.
    MissingMetric(String),
}

impl fmt::Display for CvssError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CvssError::Empty => write!(f, "no CVSS vector"),
            CvssError::UnknownVersion => write!(f, "unsupported CVSS version"),
            CvssError::Malformed(p) => write!(f, "malformed CVSS vector part \"{p}\""),
            CvssError::UnknownMetric(k) => write!(f, "unknown CVSS metric \"{k}\""),
            CvssError::InvalidValue(k, v) => {
                write!(f, "invalid value \"{v}\" for CVSS metric \"{k}\"")
            }
            CvssError::DuplicateMetric(k) => write!(f, "CVSS metric \"{k}\" given more than once"),
            CvssError::MissingMetric(k) => write!(f, "missing CVSS base metric \"{k}\""),
        }
    }
}

impl std::error::Error for CvssError {}

/// Scores of a vector. For v4.0 there is a single score, reported as `base`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scores {
    pub base: f64,
    /// Present when the vector defines a temporal metric (v2, v3.x).
    pub temporal: Option<f64>,
    /// Present when the vector defines an environmental metric (v2, v3.x).
    pub environmental: Option<f64>,
}

/// A validated CVSS vector.
#[derive(Debug, Clone)]
pub struct Vector {
    text: String,
    version: Version,
    metrics: parse::Metrics,
}

impl Vector {
    /// Parse and validate a vector. Metric order does not matter; every mandatory base metric
    /// must be present exactly once and every metric must have an allowed value.
    pub fn parse(s: &str) -> Result<Vector, CvssError> {
        let text = s.trim();
        if is_no_vector(text) {
            return Err(CvssError::Empty);
        }
        let (version, metrics) = parse::read_metrics(text)?;
        Ok(Vector {
            text: text.to_string(),
            version,
            metrics,
        })
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Value of a metric as written in the vector.
    pub fn metric(&self, key: &str) -> Option<&'static str> {
        self.metrics.get(key)
    }

    fn scores(&self) -> Scores {
        match self.version {
            Version::V2 => v2::score(&self.metrics),
            Version::V3_0 | Version::V3_1 => v3::score(self.version, &self.metrics),
            Version::V4_0 => Scores {
                base: v4::score(&self.metrics),
                temporal: None,
                environmental: None,
            },
        }
    }

    /// Scores and level of this vector.
    pub fn assess(&self) -> Evaluation {
        let s = self.scores();
        let final_score = s.environmental.or(s.temporal).unwrap_or(s.base);
        let level = Level::for_score(Some(final_score));
        Evaluation {
            vector: self.text.clone(),
            version: Some(self.version),
            score: Some(final_score),
            level,
            level_number: level.number(),
            base: Some(s.base),
            temporal: s.temporal,
            environmental: s.environmental,
            final_score: Some(final_score),
        }
    }
}

/// Result of evaluating a vector string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evaluation {
    /// The input, trimmed.
    pub vector: String,
    /// None when there is no valid vector.
    pub version: Option<Version>,
    /// Same as `final_score`.
    pub score: Option<f64>,
    pub level: Level,
    pub level_number: u8,
    pub base: Option<f64>,
    /// v2/v3.x only, when the vector defines a temporal metric.
    pub temporal: Option<f64>,
    /// v2/v3.x only, when the vector defines an environmental metric.
    pub environmental: Option<f64>,
    /// The most specific score: environmental, else temporal, else base. For v4.0 the single
    /// CVSS-B/BT/BE/BTE score.
    #[serde(rename = "final")]
    pub final_score: Option<f64>,
}

impl Evaluation {
    fn without_score(vector: &str) -> Evaluation {
        Evaluation {
            vector: vector.to_string(),
            version: None,
            score: None,
            level: Level::Info,
            level_number: Level::Info.number(),
            base: None,
            temporal: None,
            environmental: None,
            final_score: None,
        }
    }
}

fn is_no_vector(s: &str) -> bool {
    s.is_empty() || s.eq_ignore_ascii_case("n/a")
}

/// Evaluate a vector string. Empty, `n/a` and invalid vectors give no score and level info.
pub fn assess(s: &str) -> Evaluation {
    match Vector::parse(s) {
        Ok(v) => v.assess(),
        Err(_) => Evaluation::without_score(s.trim()),
    }
}

/// Version of a valid vector.
pub fn vector_version(s: &str) -> Option<Version> {
    Vector::parse(s).ok().map(|v| v.version)
}

/// True for a valid vector of any supported version.
pub fn vector_is_valid(s: &str) -> bool {
    Vector::parse(s).is_ok()
}

/// True for a valid CVSS v2 vector (also accepted with surrounding parentheses or a `CVSS2#`
/// prefix).
pub fn is_v2_vector(s: &str) -> bool {
    vector_version(s) == Some(Version::V2)
}

/// True for a valid CVSS v3.0 or v3.1 vector.
pub fn is_v3_vector(s: &str) -> bool {
    matches!(vector_version(s), Some(Version::V3_0 | Version::V3_1))
}

/// True for a valid CVSS v4.0 vector.
pub fn is_v4_vector(s: &str) -> bool {
    vector_version(s) == Some(Version::V4_0)
}

/// Field validation: `n/a` (or empty) is always accepted; otherwise the value must be a valid
/// vector and, when `version` (`CVSS:4.0`, `CVSS:3.1`, `CVSS:3.0`) is given, of that version.
pub fn vector_fits_field(s: &str, version: Option<&str>) -> bool {
    if is_no_vector(s.trim()) {
        return true;
    }
    match (vector_version(s), version) {
        (Some(_), None) => true,
        (Some(v), Some(want)) => v.as_str() == want,
        (None, _) => false,
    }
}

/// The final score of a vector (None for empty, `n/a` or invalid).
pub fn final_score_of(s: &str) -> Option<f64> {
    assess(s).final_score
}

/// Level of a vector string (info when there is no score).
pub fn vector_rating(s: &str) -> Level {
    assess(s).level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(rating_for_score(Some(9.0)), Level::Critical);
        assert_eq!(rating_for_score(Some(10.0)), Level::Critical);
        assert_eq!(rating_for_score(Some(8.9)), Level::High);
        assert_eq!(rating_for_score(Some(7.0)), Level::High);
        assert_eq!(rating_for_score(Some(6.9)), Level::Medium);
        assert_eq!(rating_for_score(Some(4.0)), Level::Medium);
        assert_eq!(rating_for_score(Some(3.9)), Level::Low);
        assert_eq!(rating_for_score(Some(0.1)), Level::Low);
        assert_eq!(rating_for_score(Some(0.0)), Level::Info);
        assert_eq!(rating_for_score(None), Level::Info);
        assert_eq!(rating_for_score(Some(f64::NAN)), Level::Info);
        assert_eq!(rating_for_score(Some(9.5)).as_str(), "critical");
        let numbers: Vec<u8> = Level::ALL.iter().map(|l| l.number()).collect();
        assert_eq!(numbers, [5, 4, 3, 2, 1]);
        assert_eq!(Level::parse("medium"), Some(Level::Medium));
    }

    #[test]
    fn no_vector() {
        for s in ["", "  ", "n/a", "N/A"] {
            let r = assess(s);
            assert_eq!(r.final_score, None);
            assert_eq!(r.version, None);
            assert_eq!(r.level, Level::Info);
            assert_eq!(r.level_number, 1);
            assert!(!vector_is_valid(s));
            assert!(vector_fits_field(s, Some("CVSS:3.1")));
        }
    }

    #[test]
    fn version_checks() {
        let v31 = "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H";
        assert!(vector_fits_field(v31, Some("CVSS:3.1")));
        assert!(!vector_fits_field(v31, Some("CVSS:4.0")));
        assert!(vector_fits_field(v31, None));
        assert!(!vector_fits_field("CVSS:3.1/AV:N", None));
        assert!(is_v2_vector("AV:N/AC:L/Au:N/C:P/I:P/A:P"));
        assert!(is_v2_vector("(AV:N/AC:L/Au:N/C:P/I:P/A:P)"));
        assert!(is_v2_vector("CVSS2#AV:N/AC:L/Au:N/C:P/I:P/A:P"));
        assert!(!is_v2_vector(v31));
        assert!(is_v3_vector(v31));
        assert_eq!(final_score_of(v31), Some(9.9));
        assert_eq!(final_score_of("garbage"), None);
    }

    #[test]
    fn serializes_like_report_data() {
        let r = assess("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H");
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["version"], "CVSS:3.1");
        assert_eq!(json["level"], "critical");
        assert_eq!(json["level_number"], 5);
        assert_eq!(json["final"], 9.9);
        assert_eq!(json["score"], 9.9);
        assert_eq!(json["temporal"], serde_json::Value::Null);
    }
}
