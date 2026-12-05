//! CVSS v4.0 scoring: MacroVectors and interpolation (specification section 8).
//!
//! The vector is placed in a MacroVector (levels of the equivalence sets EQ1…EQ6, tables
//! 24–30). The MacroVector's score comes from FIRST's lookup table and is lowered by the mean,
//! over the equivalence sets that have a lower MacroVector, of
//! `(score − lower score) × severity distance / depth`.
//!
//! Severity distances are measured in steps of 0.1 and depths are scaled the same way, as in
//! FIRST's reference calculator, so that results agree with it to the last bit (vectors that
//! land exactly on a rounding boundary would otherwise round differently).

use crate::parse::Metrics;
use crate::v4_table::MACRO_SCORES;

/// Distance of a metric value from the most severe value of the metric, in steps of 0.1.
/// Subsequent-system impacts share one scale on which only SI and SA can reach Safety (S).
fn level(metric: &str, value: &str) -> f64 {
    const STEPS: [f64; 4] = [0.0, 0.1, 0.2, 0.3];
    let order: &[&str] = match metric {
        "AV" => &["N", "A", "L", "P"],
        "PR" => &["N", "L", "H"],
        "UI" => &["N", "P", "A"],
        "AC" => &["L", "H"],
        "AT" => &["N", "P"],
        "VC" | "VI" | "VA" => &["H", "L", "N"],
        "SC" | "SI" | "SA" => &["S", "H", "L", "N"],
        "CR" | "IR" | "AR" => &["H", "M", "L"],
        _ => &[],
    };
    STEPS[order.iter().position(|v| *v == value).unwrap_or(0)]
}

/// Metric values after applying the environmental rules of section 4.2: a modified base metric
/// replaces the base metric unless it is `X`; E:X counts as Attacked; CR/IR/AR:X count as High.
struct Effective<'a>(&'a Metrics);

impl Effective<'_> {
    fn get(&self, metric: &str) -> &'static str {
        let m = self.0;
        match metric {
            "E" => match m.value("E", "X") {
                "X" => "A",
                v => v,
            },
            "CR" | "IR" | "AR" => match m.value(metric, "X") {
                "X" => "H",
                v => v,
            },
            _ => {
                let modified = match metric {
                    "AV" => "MAV",
                    "AC" => "MAC",
                    "AT" => "MAT",
                    "PR" => "MPR",
                    "UI" => "MUI",
                    "VC" => "MVC",
                    "VI" => "MVI",
                    "VA" => "MVA",
                    "SC" => "MSC",
                    "SI" => "MSI",
                    "SA" => "MSA",
                    _ => "",
                };
                match m.get(modified) {
                    Some(v) if v != "X" => v,
                    _ => m.value(metric, "N"),
                }
            }
        }
    }

    fn is(&self, metric: &str, value: &str) -> bool {
        self.get(metric) == value
    }
}

/// Levels of the six equivalence sets (tables 24–29).
fn macro_vector(e: &Effective) -> [usize; 6] {
    let eq1 = if e.is("AV", "N") && e.is("PR", "N") && e.is("UI", "N") {
        0
    } else if (e.is("AV", "N") || e.is("PR", "N") || e.is("UI", "N")) && !e.is("AV", "P") {
        1
    } else {
        2
    };
    let eq2 = if e.is("AC", "L") && e.is("AT", "N") {
        0
    } else {
        1
    };
    let eq3 = if e.is("VC", "H") && e.is("VI", "H") {
        0
    } else if e.is("VC", "H") || e.is("VI", "H") || e.is("VA", "H") {
        1
    } else {
        2
    };
    let eq4 = if e.is("SI", "S") || e.is("SA", "S") {
        0
    } else if e.is("SC", "H") || e.is("SI", "H") || e.is("SA", "H") {
        1
    } else {
        2
    };
    let eq5 = match e.get("E") {
        "A" => 0,
        "P" => 1,
        _ => 2,
    };
    let eq6 = if (e.is("CR", "H") && e.is("VC", "H"))
        || (e.is("IR", "H") && e.is("VI", "H"))
        || (e.is("AR", "H") && e.is("VA", "H"))
    {
        0
    } else {
        1
    };
    [eq1, eq2, eq3, eq4, eq5, eq6]
}

fn lookup(levels: [usize; 6]) -> Option<f64> {
    if levels.iter().any(|l| *l > 9) {
        return None;
    }
    let key: String = levels.iter().map(|l| char::from(b'0' + *l as u8)).collect();
    MACRO_SCORES
        .binary_search_by(|(k, _)| (*k).cmp(key.as_str()))
        .ok()
        .map(|i| MACRO_SCORES[i].1)
}

/// Highest severity vectors of each MacroVector level (specification tables 24–30, in the order
/// of FIRST's reference data), restricted to the metrics of the equivalence set.
fn eq1_highest(level: usize) -> &'static [&'static str] {
    match level {
        0 => &["AV:N/PR:N/UI:N"],
        1 => &["AV:A/PR:N/UI:N", "AV:N/PR:L/UI:N", "AV:N/PR:N/UI:P"],
        _ => &["AV:P/PR:N/UI:N", "AV:A/PR:L/UI:P"],
    }
}

fn eq2_highest(level: usize) -> &'static [&'static str] {
    match level {
        0 => &["AC:L/AT:N"],
        _ => &["AC:H/AT:N", "AC:L/AT:P"],
    }
}

fn eq36_highest(eq3: usize, eq6: usize) -> &'static [&'static str] {
    match (eq3, eq6) {
        (0, 0) => &["VC:H/VI:H/VA:H/CR:H/IR:H/AR:H"],
        (0, _) => &[
            "VC:H/VI:H/VA:L/CR:M/IR:M/AR:H",
            "VC:H/VI:H/VA:H/CR:M/IR:M/AR:M",
        ],
        (1, 0) => &[
            "VC:L/VI:H/VA:H/CR:H/IR:H/AR:H",
            "VC:H/VI:L/VA:H/CR:H/IR:H/AR:H",
        ],
        (1, _) => &[
            "VC:L/VI:H/VA:L/CR:H/IR:M/AR:H",
            "VC:L/VI:H/VA:H/CR:H/IR:M/AR:M",
            "VC:H/VI:L/VA:H/CR:M/IR:H/AR:M",
            "VC:H/VI:L/VA:L/CR:M/IR:H/AR:H",
            "VC:L/VI:L/VA:H/CR:H/IR:H/AR:M",
        ],
        _ => &["VC:L/VI:L/VA:L/CR:H/IR:H/AR:H"],
    }
}

fn eq4_highest(level: usize) -> &'static [&'static str] {
    match level {
        0 => &["SC:H/SI:S/SA:S"],
        1 => &["SC:H/SI:H/SA:H"],
        _ => &["SC:L/SI:L/SA:L"],
    }
}

/// Depth of each MacroVector level as published with FIRST's reference data (maximal severity
/// distance inside the level, plus one), in steps.
fn depth_eq1(level: usize) -> f64 {
    [1.0, 4.0, 5.0][level]
}

fn depth_eq2(level: usize) -> f64 {
    [1.0, 2.0][level]
}

fn depth_eq36(eq3: usize, eq6: usize) -> f64 {
    match (eq3, eq6) {
        (0, 0) => 7.0,
        (0, _) => 6.0,
        (1, _) => 8.0,
        _ => 10.0,
    }
}

fn depth_eq4(level: usize) -> f64 {
    [6.0, 5.0, 4.0][level]
}

/// Per-metric distances of the vector from a highest severity vector, or None when the vector
/// is more severe than that highest vector in some metric (it is not reached from it).
fn distances(e: &Effective, highest: &str) -> Vec<f64> {
    highest
        .split('/')
        .filter_map(|p| p.split_once(':'))
        .map(|(k, v)| level(k, e.get(k)) - level(k, v))
        .collect()
}

/// Severity distance of the vector inside its MacroVector for one equivalence set: measured
/// from the first highest severity vector it is reachable from. If there is none, the
/// result is None and the caller measures every set from its last highest vector (`use_last`).
fn set_distance(e: &Effective, highest: &[&str], use_last: bool) -> Option<f64> {
    let sum = |d: Vec<f64>| d.into_iter().fold(0.0, |acc, x| acc + x);
    if use_last {
        return Some(sum(distances(e, highest[highest.len() - 1])));
    }
    highest
        .iter()
        .map(|h| distances(e, h))
        .find(|d| d.iter().all(|x| *x >= 0.0))
        .map(sum)
}

/// The CVSS v4.0 score (CVSS-B, -BT, -BE or -BTE depending on the metrics present).
pub(crate) fn score(m: &Metrics) -> f64 {
    let e = Effective(m);
    if ["VC", "VI", "VA", "SC", "SI", "SA"]
        .iter()
        .all(|k| e.is(k, "N"))
    {
        return 0.0;
    }
    let mv = macro_vector(&e);
    let [eq1, eq2, eq3, eq4, eq5, eq6] = mv;
    let Some(score) = lookup(mv) else {
        return 0.0;
    };

    let with = |i: usize, level: usize| {
        let mut l = mv;
        l[i] = level;
        l
    };
    // Next lower MacroVector of the joint EQ3+EQ6 set (table 30): 00 → the higher of 01 and
    // 10, 01 → 11, 10 → 11, 11 → 21, 21 → none.
    let lower36 = match (eq3, eq6) {
        (0, 0) => {
            let a = lookup(with(5, 1));
            let b = lookup(with(2, 1));
            match (a, b) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }
        }
        (0, 1) | (1, 1) => lookup(with(2, eq3 + 1)),
        (1, 0) => lookup(with(5, 1)),
        _ => None,
    };

    let sets = [
        eq1_highest(eq1),
        eq2_highest(eq2),
        eq36_highest(eq3, eq6),
        eq4_highest(eq4),
    ];
    let reached: Option<Vec<f64>> = sets.iter().map(|h| set_distance(&e, h, false)).collect();
    let dist = reached.unwrap_or_else(|| {
        sets.iter()
            .map(|h| set_distance(&e, h, true).unwrap_or(0.0))
            .collect()
    });

    // (lower MacroVector score, severity distance, depth) per equivalence set; EQ5 has a
    // single vector per level, so its distance is always 0.
    let parts = [
        (lookup(with(0, eq1 + 1)), dist[0], depth_eq1(eq1)),
        (lookup(with(1, eq2 + 1)), dist[1], depth_eq2(eq2)),
        (lower36, dist[2], depth_eq36(eq3, eq6)),
        (lookup(with(3, eq4 + 1)), dist[3], depth_eq4(eq4)),
        (lookup(with(4, eq5 + 1)), 0.0, 1.0),
    ];

    let mut total = 0.0;
    let mut count = 0;
    for (lower, d, depth) in parts {
        if let Some(lower) = lower {
            total += (score - lower) * (d / (depth * 0.1));
            count += 1;
        }
    }
    let mean = if count == 0 {
        0.0
    } else {
        total / f64::from(count)
    };
    let v = (score - mean).clamp(0.0, 10.0);
    (v * 10.0).round() / 10.0
}
