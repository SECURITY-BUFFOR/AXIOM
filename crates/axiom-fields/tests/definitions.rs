//! Definition model, JSON format, origins, default design and definition validation (S04).

use axiom_fields::catalogue::{
    DEFAULT_FINDING_FIELDS, RETEST_STATES, SEVERITY_LEVELS, WSTG_CATEGORIES, catalogue_field,
    catalogue_fields, catalogue_json,
};
use axiom_fields::*;
use serde_json::{Value, json};

fn field_json(extra: Value) -> Value {
    let mut base = json!({"id": "f", "type": "string", "label": "F"});
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

/// A small valid v2 design.
fn design() -> Value {
    json!({
        "format": "projecttypes/v2",
        "name": "Test",
        "report_sections": [
            {"id": "main", "label": "Main", "fields": [
                {"id": "title", "type": "string", "label": "Title"},
                {"id": "notes", "type": "markdown", "label": "Notes"}
            ]},
            {"id": "other", "label": "Other", "fields": [
                {"id": "is_retest", "type": "boolean", "label": "Re-test"}
            ]}
        ],
        "finding_fields": [
            {"id": "title", "type": "string", "label": "Title"},
            {"id": "cvss", "type": "cvss", "label": "CVSS", "default": "n/a"},
            {"id": "severity", "type": "enum", "label": "Severity",
             "choices": [{"value": "low", "label": "Low"}, {"value": "high", "label": "High"}]},
            {"id": "references", "type": "list", "label": "Refs",
             "items": {"id": "", "type": "string", "label": "Ref"}},
            {"id": "box", "type": "object", "label": "Box", "properties": [
                {"id": "a", "type": "number", "label": "A", "minimum": 0, "maximum": 10}
            ]}
        ],
        "finding_ordering": [{"field": "cvss", "order": "desc"}],
        "finding_grouping": null
    })
}

fn errors_of(v: &Value) -> Vec<DefinitionError> {
    match parse_and_validate(v) {
        Ok(_) => Vec::new(),
        Err(e) => e.0,
    }
}

#[test]
fn base_design_is_valid() {
    assert_eq!(errors_of(&design()), vec![]);
}

#[test]
fn invalid_definitions_are_rejected_with_path() {
    type Mutate = fn(&mut Value);
    let cases: Vec<(&str, Mutate, &str)> = vec![
        (
            "missing id",
            |d| {
                d["finding_fields"][2]["id"] = json!("");
            },
            "finding_fields[2].id",
        ),
        (
            "absent id",
            |d| {
                d["finding_fields"][2].as_object_mut().unwrap().remove("id");
            },
            "finding_fields[2].id",
        ),
        (
            "malformed id",
            |d| {
                d["finding_fields"][2]["id"] = json!("2bad");
            },
            "finding_fields[2].id",
        ),
        (
            "id with dash",
            |d| {
                d["finding_fields"][2]["id"] = json!("a-b");
            },
            "finding_fields[2].id",
        ),
        (
            "duplicate finding id",
            |d| {
                d["finding_fields"][2]["id"] = json!("cvss");
            },
            "finding_fields[2].id",
        ),
        (
            "duplicate report id across sections",
            |d| {
                d["report_sections"][1]["fields"][0]["id"] = json!("notes");
            },
            "report_sections[1].fields[0].id",
        ),
        (
            "duplicate property id",
            |d| {
                let p = d["finding_fields"][4]["properties"][0].clone();
                d["finding_fields"][4]["properties"]
                    .as_array_mut()
                    .unwrap()
                    .push(p);
            },
            "finding_fields[4].properties[1].id",
        ),
        (
            "malformed property id",
            |d| {
                d["finding_fields"][4]["properties"][0]["id"] = json!("a b");
            },
            "finding_fields[4].properties[0].id",
        ),
        (
            "duplicate section id",
            |d| {
                d["report_sections"][1]["id"] = json!("main");
            },
            "report_sections[1].id",
        ),
        (
            "missing section id",
            |d| {
                d["report_sections"][1]["id"] = json!("");
            },
            "report_sections[1].id",
        ),
        (
            "unknown type",
            |d| {
                d["finding_fields"][2]["type"] = json!("colour");
            },
            "finding_fields[2].type",
        ),
        (
            "missing type",
            |d| {
                d["finding_fields"][2]
                    .as_object_mut()
                    .unwrap()
                    .remove("type");
            },
            "finding_fields[2].type",
        ),
        (
            "core report field missing",
            |d| {
                d["report_sections"][0]["fields"]
                    .as_array_mut()
                    .unwrap()
                    .remove(0);
            },
            "report_sections",
        ),
        (
            "core finding field missing",
            |d| {
                d["finding_fields"].as_array_mut().unwrap().remove(0);
            },
            "finding_fields",
        ),
        (
            "core field with another type",
            |d| {
                d["finding_fields"][0]["type"] = json!("markdown");
            },
            "finding_fields[0].type",
        ),
        (
            "core report field with another type",
            |d| {
                d["report_sections"][0]["fields"][0]["type"] = json!("number");
            },
            "report_sections[0].fields[0].type",
        ),
        (
            "predefined with another type",
            |d| {
                d["finding_fields"][1]["type"] = json!("string");
            },
            "finding_fields[1].type",
        ),
        (
            "predefined report field with another type",
            |d| {
                d["report_sections"][1]["fields"][0]["type"] = json!("string");
            },
            "report_sections[1].fields[0].type",
        ),
        (
            "predefined list items with another type",
            |d| {
                d["finding_fields"][3]["items"]["type"] = json!("number");
            },
            "finding_fields[3].items.type",
        ),
        (
            "enum without choices key",
            |d| {
                d["finding_fields"][2]
                    .as_object_mut()
                    .unwrap()
                    .remove("choices");
            },
            "finding_fields[2].choices",
        ),
        (
            "enum with empty choices",
            |d| {
                d["finding_fields"][2]["choices"] = json!([]);
            },
            "finding_fields[2].choices",
        ),
        (
            "enum with empty value",
            |d| {
                d["finding_fields"][2]["choices"][1]["value"] = json!("");
            },
            "finding_fields[2].choices[1].value",
        ),
        (
            "enum with duplicate value",
            |d| {
                d["finding_fields"][2]["choices"][1]["value"] = json!("low");
            },
            "finding_fields[2].choices[1].value",
        ),
        (
            "list without items",
            |d| {
                d["finding_fields"][3]
                    .as_object_mut()
                    .unwrap()
                    .remove("items");
            },
            "finding_fields[3].items",
        ),
        (
            "object without properties",
            |d| {
                d["finding_fields"][4]
                    .as_object_mut()
                    .unwrap()
                    .remove("properties");
            },
            "finding_fields[4].properties",
        ),
        (
            "object with empty properties",
            |d| {
                d["finding_fields"][4]["properties"] = json!([]);
            },
            "finding_fields[4].properties",
        ),
        (
            "string default for number",
            |d| {
                d["finding_fields"][4]["properties"][0]["default"] = json!("3");
            },
            "finding_fields[4].properties[0].default",
        ),
        (
            "default out of bounds",
            |d| {
                d["finding_fields"][4]["properties"][0]["default"] = json!(11);
            },
            "finding_fields[4].properties[0].default",
        ),
        (
            "enum default not a choice",
            |d| {
                d["finding_fields"][2]["default"] = json!("medium");
            },
            "finding_fields[2].default",
        ),
        (
            "boolean default as text",
            |d| {
                d["report_sections"][1]["fields"][0]["default"] = json!("yes");
            },
            "report_sections[1].fields[0].default",
        ),
        (
            "cvss default invalid",
            |d| {
                d["finding_fields"][1]["default"] = json!("CVSS:3.1/AV:N");
            },
            "finding_fields[1].default",
        ),
        (
            "list default not a list",
            |d| {
                d["finding_fields"][3]["default"] = json!("x");
            },
            "finding_fields[3].default",
        ),
        (
            "list default with wrong items",
            |d| {
                d["finding_fields"][3]["default"] = json!([1]);
            },
            "finding_fields[3].default",
        ),
        (
            "invalid pattern",
            |d| {
                d["report_sections"][0]["fields"][1]["pattern"] = json!("([");
            },
            "report_sections[0].fields[1].pattern",
        ),
        (
            "unknown cvss version",
            |d| {
                d["finding_fields"][1]["cvss_version"] = json!("CVSS:2.0");
            },
            "finding_fields[1].cvss_version",
        ),
        (
            "minimum above maximum",
            |d| {
                d["finding_fields"][4]["properties"][0]["minimum"] = json!(20);
            },
            "finding_fields[4].properties[0].minimum",
        ),
        (
            "invalid json schema",
            |d| {
                d["finding_fields"].as_array_mut().unwrap().push(
                    json!({"id": "raw", "type": "json", "label": "Raw", "schema": {"type": 5}}),
                );
            },
            "finding_fields[5].schema",
        ),
        (
            "ordering on unknown field",
            |d| {
                d["finding_ordering"][0]["field"] = json!("nope");
            },
            "finding_ordering[0].field",
        ),
        (
            "grouping on unknown field",
            |d| {
                d["finding_grouping"] = json!([{"field": "nope", "order": "asc"}]);
            },
            "finding_grouping[0].field",
        ),
        (
            "bad sort order",
            |d| {
                d["finding_ordering"][0]["order"] = json!("up");
            },
            "finding_ordering[0].order",
        ),
        (
            "label not text",
            |d| {
                d["finding_fields"][2]["label"] = json!(3);
            },
            "finding_fields[2].label",
        ),
        (
            "required not boolean",
            |d| {
                d["finding_fields"][2]["required"] = json!("yes");
            },
            "finding_fields[2].required",
        ),
    ];
    for (name, mutate, path) in cases {
        let mut d = design();
        mutate(&mut d);
        let errs = errors_of(&d);
        assert!(
            errs.iter().any(|e| e.path == path),
            "{name}: expected an error at {path}, got {errs:?}"
        );
    }
}

#[test]
fn valid_variations_are_accepted() {
    type Mutate = fn(&mut Value);
    let cases: Vec<(&str, Mutate)> = vec![
        ("predefined field omitted", |d| {
            d["finding_fields"].as_array_mut().unwrap().remove(1);
            d["finding_ordering"] = json!([]);
        }),
        ("predefined enum with fewer choices", |d| {
            d["finding_fields"][2]["choices"] = json!([{"value": "x", "label": "X"}]);
        }),
        ("same custom id in finding and report", |d| {
            d["finding_fields"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "notes", "type": "number", "label": "N"}));
        }),
        ("item id empty", |d| {
            d["finding_fields"][3]["items"]["id"] = json!("");
        }),
        ("item id absent", |d| {
            d["finding_fields"][3]["items"]
                .as_object_mut()
                .unwrap()
                .remove("id");
        }),
        ("valid pattern", |d| {
            d["report_sections"][0]["fields"][1]["type"] = json!("string");
            d["report_sections"][0]["fields"][1]["pattern"] = json!("^[A-Z]+$");
        }),
        ("pattern with look-around and backreference", |d| {
            d["report_sections"][0]["fields"][1]["type"] = json!("string");
            d["report_sections"][0]["fields"][1]["pattern"] =
                json!("(?=.*[A-Z])(?<!x)(\\w)\\1\\w*");
        }),
        ("cvss versions", |d| {
            d["finding_fields"][1]["cvss_version"] = json!("CVSS:4.0");
        }),
        ("null cvss version", |d| {
            d["finding_fields"][1]["cvss_version"] = json!(null);
        }),
        ("null default", |d| {
            d["finding_fields"][2]["default"] = json!(null);
        }),
        ("enum default is a choice", |d| {
            d["finding_fields"][2]["default"] = json!("high");
        }),
        ("list default", |d| {
            d["finding_fields"][3]["default"] = json!(["a", "b"]);
        }),
        ("object default", |d| {
            d["finding_fields"][4]["default"] = json!({"a": 5});
        }),
        ("date default", |d| {
            d["finding_fields"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "d", "type": "date", "label": "D", "default": "2024-02-29"}));
        }),
        ("json default of any shape", |d| {
            d["finding_fields"].as_array_mut().unwrap().push(json!({"id": "j", "type": "json", "label": "J", "default": {"a": 1}, "schema": {"type": "object"}}));
        }),
        ("no grouping key", |d| {
            d.as_object_mut().unwrap().remove("finding_grouping");
        }),
        ("grouping on existing field", |d| {
            d["finding_grouping"] = json!([{"field": "severity", "order": "asc"}]);
        }),
        ("unknown keys everywhere", |d| {
            d["finding_fields"][2]["x_ui"] = json!({"width": 3});
            d["finding_fields"][2]["choices"][0]["color"] = json!("red");
            d["report_sections"][0]["icon"] = json!("mdi");
            d["finding_ordering"][0]["nulls"] = json!("last");
        }),
    ];
    for (name, mutate) in cases {
        let mut d = design();
        mutate(&mut d);
        assert_eq!(errors_of(&d), vec![], "{name}");
    }
}

#[test]
fn every_field_type_parses_and_round_trips() {
    for t in FieldType::ALL {
        assert_eq!(FieldType::from_name(t.as_str()), Some(t));
        let v = field_json(json!({"type": t.as_str()}));
        let f = Field::from_json(&v, "").unwrap();
        assert_eq!(f.field_type, t);
        assert_eq!(f.to_json()["type"], json!(t.as_str()));
    }
    assert_eq!(FieldType::from_name("text"), None);
}

#[test]
fn unknown_keys_and_explicit_nulls_survive_round_trip() {
    let v = json!({
        "id": "f", "type": "enum", "label": "F", "origin": "custom",
        "default": null, "required": false, "help_text": null, "pattern": null,
        "choices": [{"value": "a", "label": "A", "hint": 1}],
        "extra_info": {"anything": [1, 2]},
        "x_custom": {"nested": true}, "x_null": null,
        "items": null, "properties": null, "schema": null, "minimum": null
    });
    let f = Field::from_json(&v, "").unwrap();
    assert_eq!(f.unknown.get("x_custom"), Some(&json!({"nested": true})));
    assert_eq!(f.to_json(), v);
    // Through serde as well.
    let again: Field = serde_json::from_value(serde_json::to_value(&f).unwrap()).unwrap();
    assert_eq!(again, f);
}

#[test]
fn absent_optional_keys_stay_absent() {
    let v = json!({"id": "n", "type": "number", "label": "N", "origin": "custom", "minimum": 1, "maximum": 2.5});
    let f = Field::from_json(&v, "").unwrap();
    assert_eq!(f.to_json(), v);
    assert_eq!(f.minimum_f64(), Some(1.0));
    assert_eq!(f.maximum_f64(), Some(2.5));
}

#[test]
fn parse_errors_carry_the_path() {
    let cases = [
        (
            json!({"id": "x", "type": "list", "label": "X", "items": {"id": "", "type": "nope"}}),
            "p.items.type",
        ),
        (
            json!({"id": "x", "type": "object", "label": "X", "properties": [{"id": "a", "type": "string", "label": 1}]}),
            "p.properties[0].label",
        ),
        (
            json!({"id": "x", "type": "enum", "label": "X", "choices": [{"value": 1}]}),
            "p.choices[0].value",
        ),
        (
            json!({"id": "x", "type": "combobox", "label": "X", "suggestions": [1]}),
            "p.suggestions[0]",
        ),
        (
            json!({"id": "x", "type": "number", "label": "X", "minimum": "1"}),
            "p.minimum",
        ),
        (json!({"id": 5, "type": "number", "label": "X"}), "p.id"),
        (json!("not an object"), "p"),
    ];
    for (v, path) in cases {
        let e = Field::from_json(&v, "p").unwrap_err();
        assert_eq!(e.path, path, "{v}");
    }
}

#[test]
fn origins_are_recomputed() {
    let mut d = design();
    // Wrong origins on input are ignored.
    d["finding_fields"][0]["origin"] = json!("custom");
    d["finding_fields"][2]["origin"] = json!("core");
    d["finding_fields"][4]["origin"] = json!("predefined");
    d["finding_fields"][4]["properties"][0]["origin"] = json!("core");
    d["report_sections"][0]["fields"][1]["origin"] = json!("predefined");
    let parsed = DesignFields::from_design_json(&d).unwrap();
    let origin = |f: &Field| f.origin;
    let cases = [
        (origin(parsed.report_field("title").unwrap()), Origin::Core),
        (
            origin(parsed.report_field("notes").unwrap()),
            Origin::Custom,
        ),
        (
            origin(parsed.report_field("is_retest").unwrap()),
            Origin::Predefined,
        ),
        (origin(parsed.finding_field("title").unwrap()), Origin::Core),
        (
            origin(parsed.finding_field("cvss").unwrap()),
            Origin::Predefined,
        ),
        (
            origin(parsed.finding_field("severity").unwrap()),
            Origin::Predefined,
        ),
        (
            origin(parsed.finding_field("references").unwrap()),
            Origin::Predefined,
        ),
        (
            origin(
                parsed
                    .finding_field("references")
                    .unwrap()
                    .items
                    .as_ref()
                    .unwrap(),
            ),
            Origin::Predefined,
        ),
        (origin(parsed.finding_field("box").unwrap()), Origin::Custom),
        (
            origin(&parsed.finding_field("box").unwrap().property_list()[0]),
            Origin::Custom,
        ),
    ];
    for (i, (got, want)) in cases.into_iter().enumerate() {
        assert_eq!(got, want, "case {i}");
    }
}

#[test]
fn origin_depends_on_scope_and_nesting() {
    // A finding field id used in the report, and catalogue ids nested in custom fields, are custom.
    let mut report = vec![Field::new("cvss", FieldType::Cvss, "CVSS")];
    recompute_origins(Scope::Report, &mut report);
    assert_eq!(report[0].origin, Origin::Custom);

    let mut nested = vec![Field::object(
        "wrapper",
        "W",
        vec![Field::new("title", FieldType::String, "T")],
    )];
    recompute_origins(Scope::Finding, &mut nested);
    assert_eq!(nested[0].property_list()[0].origin, Origin::Custom);

    let mut retest = vec![Field::new("is_retest", FieldType::Boolean, "R")];
    recompute_origins(Scope::Report, &mut retest);
    assert_eq!(retest[0].origin, Origin::Predefined);
    recompute_origins(Scope::Finding, &mut retest);
    assert_eq!(retest[0].origin, Origin::Custom);
}

#[test]
fn catalogue_matches_specification() {
    let expected: [(&str, FieldType, Origin); 14] = [
        ("title", FieldType::String, Origin::Core),
        ("cvss", FieldType::Cvss, Origin::Predefined),
        ("summary", FieldType::Markdown, Origin::Predefined),
        ("description", FieldType::Markdown, Origin::Predefined),
        ("precondition", FieldType::Markdown, Origin::Predefined),
        ("impact", FieldType::Markdown, Origin::Predefined),
        ("recommendation", FieldType::Markdown, Origin::Predefined),
        (
            "short_recommendation",
            FieldType::String,
            Origin::Predefined,
        ),
        ("references", FieldType::List, Origin::Predefined),
        ("affected_components", FieldType::List, Origin::Predefined),
        ("wstg_category", FieldType::Enum, Origin::Predefined),
        ("severity", FieldType::Enum, Origin::Predefined),
        ("retest_notes", FieldType::Markdown, Origin::Predefined),
        ("retest_status", FieldType::Enum, Origin::Predefined),
    ];
    assert_eq!(catalogue_fields(Scope::Finding).len(), expected.len());
    for (id, t, o) in expected {
        let f = catalogue_field(Scope::Finding, id).unwrap_or_else(|| panic!("{id}"));
        assert_eq!((f.field_type, f.origin), (t, o), "{id}");
        assert!(
            !f.label.is_empty() && f.help_text.is_some(),
            "{id} needs label and help"
        );
    }
    for id in ["references", "affected_components"] {
        let items = catalogue_field(Scope::Finding, id)
            .unwrap()
            .items
            .as_ref()
            .unwrap();
        assert_eq!(items.field_type, FieldType::String);
    }
    let values = |id: &str| -> Vec<String> {
        catalogue_field(Scope::Finding, id)
            .unwrap()
            .choice_values()
            .map(String::from)
            .collect()
    };
    assert_eq!(
        values("severity"),
        ["info", "low", "medium", "high", "critical"]
    );
    assert_eq!(
        values("retest_status"),
        ["open", "resolved", "partial", "changed", "accepted", "new"]
    );
    assert_eq!(
        values("wstg_category"),
        [
            "WSTG-INFO",
            "WSTG-CONF",
            "WSTG-IDNT",
            "WSTG-ATHN",
            "WSTG-ATHZ",
            "WSTG-SESS",
            "WSTG-INPV",
            "WSTG-ERRH",
            "WSTG-CRYP",
            "WSTG-BUSL",
            "WSTG-CLNT",
            "WSTG-APIT"
        ]
    );
    assert_eq!(
        SEVERITY_LEVELS.len() + RETEST_STATES.len() + WSTG_CATEGORIES.len(),
        23
    );

    let report: Vec<(&str, FieldType, Origin)> = catalogue_fields(Scope::Report)
        .iter()
        .map(|f| (f.id.as_str(), f.field_type, f.origin))
        .collect();
    assert_eq!(
        report,
        [
            ("title", FieldType::String, Origin::Core),
            ("is_retest", FieldType::Boolean, Origin::Predefined)
        ]
    );

    // The catalogue itself is a valid set of definitions.
    let cat = catalogue_json();
    assert_eq!(cat["finding"].as_array().unwrap().len(), 14);
    validate_field_list(catalogue_fields(Scope::Finding), "finding").unwrap();
    validate_field_list(catalogue_fields(Scope::Report), "report").unwrap();
}

#[test]
fn default_design_is_complete_and_valid() {
    let d = default_design();
    d.validate().unwrap();
    assert_eq!(d.report_field("title").unwrap().origin, Origin::Core);
    let ids: Vec<&str> = d.finding_fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids[0], "title");
    assert_eq!(&ids[1..], DEFAULT_FINDING_FIELDS);
    for f in &d.finding_fields[1..] {
        assert_eq!(f.origin, Origin::Predefined, "{}", f.id);
    }
    let ordering: Vec<(&str, SortOrder)> = d
        .finding_ordering
        .iter()
        .map(|k| (k.field.as_str(), k.order))
        .collect();
    assert_eq!(
        ordering,
        [("cvss", SortOrder::Desc), ("title", SortOrder::Asc)]
    );
    assert!(d.finding_grouping.is_none());
    // Its JSON reads back to the same model.
    let back = DesignFields::from_design_json(&d.to_json()).unwrap();
    assert_eq!(back, d);
}

#[test]
fn v1_design_is_converted() {
    let v1 = json!({
        "format": "projecttypes/v1",
        "report_fields": {
            "summary": {"type": "markdown", "label": "Summary", "origin": "custom"},
            "title": {"type": "string", "label": "Title", "origin": "core"},
            "orphan": {"type": "string", "label": "Not in a section"}
        },
        "report_sections": [{"id": "main", "label": "Main", "fields": ["title", "summary"]}],
        "finding_fields": {
            "zeta": {"type": "string", "label": "Z"},
            "title": {"type": "string", "label": "T", "origin": "core"},
            "cvss": {"type": "cvss", "label": "C", "origin": "core"},
            "info": {"type": "object", "label": "I", "properties": {"a": {"type": "number", "label": "A"}}},
            "ports": {"type": "list", "label": "P", "items": {"type": "number", "label": "Port"}}
        },
        "finding_field_order": ["title", "cvss", "info", "ports"],
        "finding_ordering": [{"field": "title", "order": "asc"}]
    });
    let d = parse_and_validate(&v1).unwrap();
    let main: Vec<&str> = d.report_sections[0]
        .fields
        .iter()
        .map(|f| f.id.as_str())
        .collect();
    assert_eq!(main, ["title", "summary"]);
    assert_eq!(d.report_sections[1].fields[0].id, "orphan");
    let order: Vec<&str> = d.finding_fields.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(order, ["title", "cvss", "info", "ports", "zeta"]);
    assert_eq!(d.finding_field("cvss").unwrap().origin, Origin::Predefined);
    assert_eq!(d.finding_field("info").unwrap().property_list()[0].id, "a");
    assert_eq!(
        d.finding_field("ports").unwrap().items.as_ref().unwrap().id,
        ""
    );
    assert!(d.finding_grouping.is_none());

    // Export writes v2 and drops the v1 keys.
    let mut obj = v1.as_object().unwrap().clone();
    d.write_into(&mut obj);
    assert!(!obj.contains_key("report_fields") && !obj.contains_key("finding_field_order"));
    assert!(obj["finding_fields"].is_array());
    obj.insert("format".into(), json!("projecttypes/v2"));
    let again = parse_and_validate(&Value::Object(obj)).unwrap();
    assert_eq!(again, d);
}

#[test]
fn v1_section_referencing_unknown_field_is_an_error() {
    let v1 = json!({
        "format": "projecttypes/v1",
        "report_fields": {"title": {"type": "string", "label": "T"}},
        "report_sections": [{"id": "main", "label": "Main", "fields": ["title", "ghost"]}],
        "finding_fields": {"title": {"type": "string", "label": "T"}}
    });
    let e = DesignFields::from_design_json(&v1).unwrap_err();
    assert_eq!(e.0[0].path, "report_sections[0].fields[1]");
}

#[test]
fn field_list_validation_for_settings() {
    let ok = vec![
        Field::new("A_SETTING", FieldType::Boolean, "A").with_default(json!(true)),
        Field::list("B", "B", Field::new("", FieldType::String, "")),
    ];
    validate_field_list(&ok, "settings").unwrap();
    let bad = vec![
        Field::new("A", FieldType::Boolean, "A"),
        Field::new("A", FieldType::Number, "A2").with_default(json!("x")),
    ];
    let errs = validate_field_list(&bad, "settings").unwrap_err().0;
    let paths: Vec<&str> = errs.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["settings[1].id", "settings[1].default"]);
}

#[test]
fn id_rule() {
    for (id, ok) in [
        ("a", true),
        ("_x1", true),
        ("A_B", true),
        ("1a", false),
        ("", false),
        ("a.b", false),
        ("ä", false),
        ("a b", false),
    ] {
        assert_eq!(is_valid_id(id), ok, "{id}");
    }
}

/// Checking a value with such a schema would never end.
#[test]
fn json_schemas_that_lead_back_to_themselves_are_refused() {
    let schema_errors = |schema: &Value| {
        let mut d = design();
        let field = json!({"id": "raw", "type": "json", "label": "Raw", "schema": schema});
        d["finding_fields"].as_array_mut().unwrap().push(field);
        let errors = errors_of(&d).into_iter();
        errors.map(|e| e.path).collect::<Vec<_>>()
    };
    for schema in [
        json!({"$ref": "#/$defs/a", "$defs": {"a": {"$ref": "#/$defs/b"}, "b": {"$ref": "#/$defs/a"}}}),
        json!({"allOf": [{"$ref": "#"}]}),
        json!({"properties": {"x": {"anyOf": [{"type": "string"}, {"$ref": "#/properties/x"}]}}}),
        json!({"if": {"$ref": "#"}}),
        json!({"$id": "https://example.com/s", "not": {"$ref": "https://example.com/s"}}),
        json!({"$anchor": "top", "oneOf": [{"$ref": "#top"}]}),
        json!({"$dynamicAnchor": "top", "oneOf": [{"$dynamicRef": "#top"}]}),
    ] {
        assert_eq!(
            schema_errors(&schema),
            ["finding_fields[5].schema"],
            "{schema}"
        );
        // It can be in a design from before.
        let field = field_json(json!({"type": "json", "schema": schema}));
        let field: Field = serde_json::from_value(field).unwrap();
        let issues = ValueChecker::strict().check_value(&field, &json!({"x": 1}), "f");
        assert_eq!(issues[0].kind, IssueKind::InvalidSchema, "{schema}");
    }
    // A tree is described by a schema that refers to itself for the parts of a value.
    for schema in [
        json!({"type": "object", "properties": {"children": {"type": "array", "items": {"$ref": "#"}}}}),
        json!({"$defs": {"a": {"type": "string"}}, "allOf": [{"$ref": "#/$defs/a"}, {"$ref": "#/$defs/a"}]}),
        json!(true),
    ] {
        assert!(schema_errors(&schema).is_empty(), "{schema}");
    }
}
