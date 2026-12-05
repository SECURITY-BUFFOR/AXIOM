//! Every design in `tests/parity/corpus/*.tar.gz` (standalone designs and the designs embedded
//! in project exports) parses, validates and is written back unchanged apart from recomputed
//! origins. Field data of projects and templates fits the definitions.

use std::io::Read;
use std::path::PathBuf;

use axiom_fields::*;
use serde_json::{Map, Value, json};

fn corpus_dir() -> PathBuf {
    // The crate directory may be reached through a symlink; resolve it first.
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    crate_dir.join("../../tests/parity/corpus")
}

/// `(archive name, entry name, JSON)` for every top-level JSON file of every archive.
fn corpus_json() -> Vec<(String, String, Value)> {
    let mut out = Vec::new();
    let mut archives: Vec<PathBuf> = std::fs::read_dir(corpus_dir())
        .expect("corpus directory")
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".tar.gz"))
        .collect();
    archives.sort();
    assert!(!archives.is_empty(), "no corpus archives found");
    for path in archives {
        let file = std::fs::File::open(&path).unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            if !entry.header().entry_type().is_file()
                || !name.ends_with(".json")
                || name.contains('/')
            {
                continue;
            }
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            out.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                name,
                v,
            ));
        }
    }
    out
}

/// Design objects in the corpus with a label for messages.
fn corpus_designs() -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for (archive, name, v) in corpus_json() {
        let format = v["format"].as_str().unwrap_or_default().to_string();
        if format.starts_with("projecttypes/") {
            out.push((format!("{archive}/{name}"), v));
        } else if format.starts_with("projects/") && v["project_type"].is_object() {
            out.push((
                format!("{archive}/{name}#project_type"),
                v["project_type"].clone(),
            ));
        }
    }
    out
}

/// True when every key and value of `part` is also in `whole` (recursively for objects).
fn contains(whole: &Value, part: &Value) -> bool {
    match (whole, part) {
        (Value::Object(w), Value::Object(p)) => p
            .iter()
            .all(|(k, pv)| w.get(k).is_some_and(|wv| contains(wv, pv))),
        (Value::Array(w), Value::Array(p)) => {
            w.len() == p.len() && w.iter().zip(p).all(|(a, b)| contains(a, b))
        }
        _ => whole == part,
    }
}

fn strip_origins(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.remove("origin");
            m.values_mut().for_each(strip_origins);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_origins),
        _ => {}
    }
}

#[test]
fn corpus_designs_round_trip() {
    let designs = corpus_designs();
    let v1_count = designs
        .iter()
        .filter(|(_, d)| d["format"] == "projecttypes/v1")
        .count();
    let v2_count = designs.len() - v1_count;
    assert!(
        v1_count >= 1 && v2_count >= 2,
        "expected v1 and v2 designs in the corpus"
    );

    for (label, original) in designs {
        let parsed = parse_and_validate(&original).unwrap_or_else(|e| panic!("{label}: {e}"));
        let mut written: Map<String, Value> = original.as_object().unwrap().clone();
        parsed.write_into(&mut written);
        let written = Value::Object(written);

        // Re-import of the export gives the same model, and exporting again changes nothing.
        let reparsed = parse_and_validate(&written).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(reparsed, parsed, "{label}");
        let mut again = written.as_object().unwrap().clone();
        reparsed.write_into(&mut again);
        assert_eq!(
            Value::Object(again),
            written,
            "{label}: second export differs"
        );

        if original["format"] == "projecttypes/v1" {
            assert_eq!(written["format"], json!("projecttypes/v2"), "{label}");
            assert!(written.get("report_fields").is_none(), "{label}");
            assert!(written["finding_fields"].is_array(), "{label}");
            continue;
        }

        // v2: identical apart from origins.
        let (mut a, mut b) = (original.clone(), written.clone());
        strip_origins(&mut a);
        strip_origins(&mut b);
        assert_eq!(a, b, "{label}: export differs from the original");
    }
}

#[test]
fn corpus_v2_origins_are_already_correct() {
    // The v2 corpus was exported with correct origins, so recomputing changes nothing there.
    for (label, original) in corpus_designs() {
        if original["format"] != "projecttypes/v2" {
            continue;
        }
        let parsed = DesignFields::from_design_json(&original).unwrap();
        let mut written = original.as_object().unwrap().clone();
        parsed.write_into(&mut written);
        assert_eq!(Value::Object(written), original, "{label}");
    }
}

#[test]
fn corpus_v1_design_converts_as_expected() {
    let (_, v1) = corpus_designs()
        .into_iter()
        .find(|(_, d)| d["format"] == "projecttypes/v1")
        .unwrap();
    let d = parse_and_validate(&v1).unwrap();
    let report: Vec<&str> = d.report_fields().map(|f| f.id.as_str()).collect();
    assert_eq!(report, ["title", "summary"]);
    let finding: Vec<&str> = d.finding_fields.iter().map(|f| f.id.as_str()).collect();
    let order: Vec<&str> = v1["finding_field_order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(finding, order);
    // `cvss` was "core" in the old file; the catalogue makes it predefined.
    assert_eq!(v1["finding_fields"]["cvss"]["origin"], json!("core"));
    assert_eq!(d.finding_field("cvss").unwrap().origin, Origin::Predefined);
    // Field keys come through unchanged.
    let ports = d.finding_field("ports").unwrap();
    assert_eq!(ports.items.as_ref().unwrap().field_type, FieldType::Number);
    assert_eq!(
        d.report_field("title").unwrap().default,
        Some(json!("Report"))
    );
}

#[test]
fn corpus_data_fits_the_definitions() {
    let all = corpus_json();
    let design_v2 = all
        .iter()
        .find(|(_, _, v)| v["format"] == "projecttypes/v2")
        .map(|(_, _, v)| DesignFields::from_design_json(v).unwrap())
        .unwrap();

    for (archive, name, v) in &all {
        let label = format!("{archive}/{name}");
        match v["format"].as_str().unwrap_or_default() {
            "projects/v2" => {
                let design = DesignFields::from_design_json(&v["project_type"]).unwrap();
                let members: Vec<String> = v["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|m| m["id"].as_str().map(String::from))
                    .collect();
                let is_member = |id: &str| members.iter().any(|m| m == id);
                let strict = ValueChecker::strict().with_users(&is_member);
                for (i, finding) in v["findings"].as_array().unwrap().iter().enumerate() {
                    let data = &finding["data"];
                    let base = format!("findings[{i}]");
                    assert_eq!(
                        ValueChecker::lenient().check_data(&design.finding_fields, data, &base),
                        vec![],
                        "{label}"
                    );
                    assert_eq!(
                        strict.check_data(&design.finding_fields, data, &base),
                        vec![],
                        "{label}"
                    );
                    // Normalising keeps every present value and adds the missing keys.
                    let norm = normalize(
                        &design.finding_fields,
                        data,
                        NormalizeOptions::empty().keep_unknown(),
                    );
                    assert!(contains(&Value::Object(norm.clone()), data), "{label}");
                    assert!(
                        design
                            .finding_fields
                            .iter()
                            .all(|f| norm.contains_key(&f.id))
                    );
                }
                for section in v["sections"].as_array().unwrap() {
                    let Some(data) = section.get("data") else {
                        continue;
                    };
                    let fields: Vec<Field> = design
                        .report_sections
                        .iter()
                        .find(|s| s.id == section["id"].as_str().unwrap())
                        .map(|s| s.fields.clone())
                        .unwrap_or_default();
                    assert_eq!(
                        ValueChecker::lenient().check_data(&fields, data, ""),
                        vec![],
                        "{label}"
                    );
                }
            }
            "templates/v2" => {
                for t in v["translations"].as_array().unwrap() {
                    let issues = ValueChecker::strict().check_data(
                        &design_v2.finding_fields,
                        &t["data"],
                        "",
                    );
                    assert_eq!(issues, vec![], "{label}");
                }
            }
            _ => {}
        }
    }
}
