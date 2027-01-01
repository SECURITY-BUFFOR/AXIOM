//! CVSS v2.0 equations (CVSS v2 guide, section 3.2, formula version 2.10).

use crate::Scores;
use crate::parse::Metrics;

/// round_to_1_decimal, half up. The input is first fixed to five decimals so that binary
/// floating point noise (4.4999999… for 4.45) does not change the result.
pub(crate) fn round1(x: f64) -> f64 {
    let scaled = (x * 100_000.0).round() as i64;
    (scaled + 5_000).div_euclid(10_000) as f64 / 10.0
}

fn access_vector(v: &str) -> f64 {
    match v {
        "L" => 0.395,
        "A" => 0.646,
        _ => 1.0,
    }
}

fn access_complexity(v: &str) -> f64 {
    match v {
        "H" => 0.35,
        "M" => 0.61,
        _ => 0.71,
    }
}

fn authentication(v: &str) -> f64 {
    match v {
        "M" => 0.45,
        "S" => 0.56,
        _ => 0.704,
    }
}

fn impact_value(v: &str) -> f64 {
    match v {
        "P" => 0.275,
        "C" => 0.660,
        _ => 0.0,
    }
}

fn exploitability_factor(v: &str) -> f64 {
    match v {
        "U" => 0.85,
        "POC" => 0.9,
        "F" => 0.95,
        _ => 1.0,
    }
}

fn remediation(v: &str) -> f64 {
    match v {
        "OF" => 0.87,
        "TF" => 0.90,
        "W" => 0.95,
        _ => 1.0,
    }
}

fn confidence(v: &str) -> f64 {
    match v {
        "UC" => 0.90,
        "UR" => 0.95,
        _ => 1.0,
    }
}

fn collateral_damage(v: &str) -> f64 {
    match v {
        "L" => 0.1,
        "LM" => 0.3,
        "MH" => 0.4,
        "H" => 0.5,
        _ => 0.0,
    }
}

fn target_distribution(v: &str) -> f64 {
    match v {
        "N" => 0.0,
        "L" => 0.25,
        "M" => 0.75,
        _ => 1.0,
    }
}

fn requirement(v: &str) -> f64 {
    match v {
        "L" => 0.5,
        "H" => 1.51,
        _ => 1.0,
    }
}

const TEMPORAL: &[&str] = &["E", "RL", "RC"];
const ENVIRONMENTAL: &[&str] = &["CDP", "TD", "CR", "IR", "AR"];

/// The base equation for a given impact sub-score.
fn base_equation(impact: f64, exploitability: f64) -> f64 {
    let f = if impact == 0.0 { 0.0 } else { 1.176 };
    // Little impact that is hard to reach would be less than nothing.
    round1(((0.6 * impact) + (0.4 * exploitability) - 1.5) * f).max(0.0)
}

pub(crate) fn score(m: &Metrics) -> Scores {
    let c = impact_value(m.value("C", "N"));
    let i = impact_value(m.value("I", "N"));
    let a = impact_value(m.value("A", "N"));
    let exploitability = 20.0
        * access_vector(m.value("AV", "N"))
        * access_complexity(m.value("AC", "L"))
        * authentication(m.value("Au", "N"));
    let impact = 10.41 * (1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a));
    let base = base_equation(impact, exploitability);

    let temporal_factor = exploitability_factor(m.value("E", "ND"))
        * remediation(m.value("RL", "ND"))
        * confidence(m.value("RC", "ND"));
    let temporal = round1(base * temporal_factor);

    let adjusted_impact = (10.41
        * (1.0
            - (1.0 - c * requirement(m.value("CR", "ND")))
                * (1.0 - i * requirement(m.value("IR", "ND")))
                * (1.0 - a * requirement(m.value("AR", "ND")))))
    .min(10.0);
    let adjusted_base = base_equation(adjusted_impact, exploitability);
    let adjusted_temporal = round1(adjusted_base * temporal_factor);
    let environmental = round1(
        (adjusted_temporal + (10.0 - adjusted_temporal) * collateral_damage(m.value("CDP", "ND")))
            * target_distribution(m.value("TD", "ND")),
    );

    Scores {
        base,
        temporal: m.any_defined(TEMPORAL, "ND").then_some(temporal),
        environmental: m.any_defined(ENVIRONMENTAL, "ND").then_some(environmental),
    }
}
