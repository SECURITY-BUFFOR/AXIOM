//! Checks every vector of the shared list (also used by web/app/src/util/cvss.check.mjs).

use axiom_cvss::{Level, assess, vector_is_valid};
use serde_json::Value;

fn data() -> Value {
    serde_json::from_str(include_str!("vectors.json")).expect("vectors.json parses")
}

fn opt(v: &Value) -> Option<f64> {
    v.as_f64()
}

#[test]
fn shared_vectors() {
    let data = data();
    let vectors = data["vectors"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in vectors {
        let vector = case["vector"].as_str().unwrap();
        let r = assess(vector);
        let got = (
            r.version.map(|v| v.as_str().to_string()),
            r.base,
            r.temporal,
            r.environmental,
            r.final_score,
            r.score,
            r.level.as_str(),
        );
        let want = (
            case["version"].as_str().map(str::to_string),
            opt(&case["base"]),
            opt(&case["temporal"]),
            opt(&case["environmental"]),
            opt(&case["final"]),
            opt(&case["final"]),
            case["level"].as_str().unwrap(),
        );
        if got != want {
            failures.push(format!("{vector}\n  got  {got:?}\n  want {want:?}"));
        }
        assert_eq!(r.level_number, r.level.number());
        assert!(vector_is_valid(vector), "{vector} should be valid");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn at_least_thirty_vectors_per_version() {
    let data = data();
    for version in ["CVSS:2.0", "CVSS:3.0", "CVSS:3.1", "CVSS:4.0"] {
        let n = data["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["version"] == version)
            .count();
        assert!(n >= 30, "{version}: only {n} vectors");
    }
}

#[test]
fn required_example() {
    let r = assess("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H");
    assert_eq!(r.final_score, Some(9.9));
    assert_eq!(r.level, Level::Critical);
}

#[test]
fn invalid_and_empty_vectors() {
    let data = data();
    for key in ["invalid", "no_score"] {
        for v in data[key].as_array().unwrap() {
            let v = v.as_str().unwrap();
            let r = assess(v);
            assert!(!vector_is_valid(v), "{v:?} should be invalid");
            assert_eq!(r.version, None, "{v:?}");
            assert_eq!(r.final_score, None, "{v:?}");
            assert_eq!(r.level, Level::Info, "{v:?}");
            assert_eq!(r.level_number, 1, "{v:?}");
        }
    }
}
