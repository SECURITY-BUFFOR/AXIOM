//! Checks every vector of the shared list (also used by web/app/src/util/cvss.check.mjs).

use axiom_cvss::{Level, Version, assess, vector_is_valid, vector_version};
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

#[test]
fn metrics_may_have_any_order_but_must_be_complete() {
    for (vector, version) in [
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H",
            Some(Version::V3_1),
        ),
        (
            "CVSS:3.1/C:H/I:H/A:H/AV:N/AC:L/PR:L/UI:N/S:C",
            Some(Version::V3_1),
        ),
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/E:F/RL:O/RC:C/CR:H/MAV:L/MS:X",
            Some(Version::V3_1),
        ),
        (
            "CVSS:3.0/AV:P/AC:H/PR:H/UI:R/S:U/C:N/I:N/A:N",
            Some(Version::V3_0),
        ),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H", None),
        ("CVSS:3.1/AV:N/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H", None),
        ("CVSS:3.1/AV:X/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H", None),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/", None),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/XX:1", None),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
            Some(Version::V4_0),
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:A/MSI:S/U:Amber",
            Some(Version::V4_0),
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N",
            None,
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:R/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
            None,
        ),
        ("AV:N/AC:L/Au:N/C:P/I:P/A:P", Some(Version::V2)),
        (
            "AV:N/AC:L/Au:N/C:P/I:P/A:P/E:POC/RL:OF/RC:C/CDP:LM/TD:H/CR:M/IR:M/AR:ND",
            Some(Version::V2),
        ),
        ("AV:N/AC:L/Au:N/C:P/I:P", None),
        ("CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P", None),
        ("n/a", None),
        ("", None),
    ] {
        assert_eq!(vector_version(vector), version, "{vector}");
    }
}
