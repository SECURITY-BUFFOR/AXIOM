//! CVSS v3.0 and v3.1 equations (specification section 7 / v3.0 section 8).

use crate::parse::Metrics;
use crate::{Scores, Version};

/// "Round up" to one decimal. Uses the integer technique of the v3.1 specification,
/// appendix A, so that inputs such as 0.30000000000000004 are not pushed up a step.
pub(crate) fn round_up(x: f64) -> f64 {
    let scaled = (x * 100_000.0).round() as i64;
    if scaled % 10_000 == 0 {
        scaled as f64 / 100_000.0
    } else {
        ((scaled / 10_000) + 1) as f64 / 10.0
    }
}

/// `x` to the power `n` by repeated multiplication, so that the browser implementation, which
/// does the same, gets bit-identical results.
fn pow_n(x: f64, n: u32) -> f64 {
    (0..n).fold(1.0, |acc, _| acc * x)
}

fn attack_vector(v: &str) -> f64 {
    match v {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        _ => 0.2,
    }
}

fn attack_complexity(v: &str) -> f64 {
    if v == "L" { 0.77 } else { 0.44 }
}

fn privileges(v: &str, scope_changed: bool) -> f64 {
    match (v, scope_changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        (_, false) => 0.27,
        (_, true) => 0.5,
    }
}

fn user_interaction(v: &str) -> f64 {
    if v == "N" { 0.85 } else { 0.62 }
}

fn cia(v: &str) -> f64 {
    match v {
        "H" => 0.56,
        "L" => 0.22,
        _ => 0.0,
    }
}

fn exploit_maturity(v: &str) -> f64 {
    match v {
        "F" => 0.97,
        "P" => 0.94,
        "U" => 0.91,
        _ => 1.0,
    }
}

fn remediation(v: &str) -> f64 {
    match v {
        "W" => 0.97,
        "T" => 0.96,
        "O" => 0.95,
        _ => 1.0,
    }
}

fn confidence(v: &str) -> f64 {
    match v {
        "R" => 0.96,
        "U" => 0.92,
        _ => 1.0,
    }
}

fn requirement(v: &str) -> f64 {
    match v {
        "H" => 1.5,
        "L" => 0.5,
        _ => 1.0,
    }
}

const TEMPORAL: &[&str] = &["E", "RL", "RC"];
const ENVIRONMENTAL: &[&str] = &[
    "CR", "IR", "AR", "MAV", "MAC", "MPR", "MUI", "MS", "MC", "MI", "MA",
];

/// A modified metric's value, falling back to the base metric when absent or `X`.
fn modified(m: &Metrics, base_key: &str, modified_key: &str) -> &'static str {
    match m.get(modified_key) {
        Some(v) if v != "X" => v,
        _ => m.value(base_key, "X"),
    }
}

pub(crate) fn score(version: Version, m: &Metrics) -> Scores {
    let scope_changed = m.value("S", "U") == "C";
    let iss = 1.0
        - (1.0 - cia(m.value("C", "N")))
            * (1.0 - cia(m.value("I", "N")))
            * (1.0 - cia(m.value("A", "N")));
    let impact = if scope_changed {
        7.52 * (iss - 0.029) - 3.25 * pow_n(iss - 0.02, 15)
    } else {
        6.42 * iss
    };
    let exploitability = 8.22
        * attack_vector(m.value("AV", "N"))
        * attack_complexity(m.value("AC", "L"))
        * privileges(m.value("PR", "N"), scope_changed)
        * user_interaction(m.value("UI", "N"));
    let base = if impact <= 0.0 {
        0.0
    } else if scope_changed {
        round_up((1.08 * (impact + exploitability)).min(10.0))
    } else {
        round_up((impact + exploitability).min(10.0))
    };

    let threat = exploit_maturity(m.value("E", "X"))
        * remediation(m.value("RL", "X"))
        * confidence(m.value("RC", "X"));
    let temporal = round_up(base * threat);

    let m_scope_changed = modified(m, "S", "MS") == "C";
    let miss = (1.0
        - (1.0 - requirement(m.value("CR", "X")) * cia(modified(m, "C", "MC")))
            * (1.0 - requirement(m.value("IR", "X")) * cia(modified(m, "I", "MI")))
            * (1.0 - requirement(m.value("AR", "X")) * cia(modified(m, "A", "MA"))))
    .min(0.915);
    let m_impact = if !m_scope_changed {
        6.42 * miss
    } else if version == Version::V3_0 {
        7.52 * (miss - 0.029) - 3.25 * pow_n(miss - 0.02, 15)
    } else {
        7.52 * (miss - 0.029) - 3.25 * pow_n(miss * 0.9731 - 0.02, 13)
    };
    let m_exploitability = 8.22
        * attack_vector(modified(m, "AV", "MAV"))
        * attack_complexity(modified(m, "AC", "MAC"))
        * privileges(modified(m, "PR", "MPR"), m_scope_changed)
        * user_interaction(modified(m, "UI", "MUI"));
    let environmental = if m_impact <= 0.0 {
        0.0
    } else if m_scope_changed {
        round_up(round_up((1.08 * (m_impact + m_exploitability)).min(10.0)) * threat)
    } else {
        round_up(round_up((m_impact + m_exploitability).min(10.0)) * threat)
    };

    Scores {
        base,
        temporal: m.any_defined(TEMPORAL, "X").then_some(temporal),
        environmental: m.any_defined(ENVIRONMENTAL, "X").then_some(environmental),
    }
}
