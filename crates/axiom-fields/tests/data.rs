//! Normalisation, compatibility and path helpers (S04).

use axiom_fields::*;
use serde_json::{Value, json};

fn fields() -> Vec<Field> {
    fields_from_json(
        &json!([
            {"id": "title", "type": "string", "label": "", "default": "New"},
            {"id": "count", "type": "number", "label": "", "default": 3},
            {"id": "flag", "type": "boolean", "label": ""},
            {"id": "tags", "type": "list", "label": "", "items": {"id": "", "type": "string", "label": ""}},
            {"id": "preset", "type": "list", "label": "", "default": ["a"], "items": {"id": "", "type": "string", "label": ""}},
            {"id": "box", "type": "object", "label": "", "properties": [
                {"id": "x", "type": "string", "label": "", "default": "dx"},
                {"id": "inner", "type": "object", "label": "", "properties": [
                    {"id": "y", "type": "number", "label": "", "default": 1}
                ]},
                {"id": "rows", "type": "list", "label": "", "items": {"id": "", "type": "object", "label": "", "properties": [
                    {"id": "k", "type": "string", "label": "", "default": "dk"}
                ]}}
            ]}
        ]),
        "",
    )
    .unwrap()
}

#[test]
fn normalisation_table() {
    let defaults = NormalizeOptions::defaults();
    let empty = NormalizeOptions::empty();
    let cases: Vec<(&str, Value, NormalizeOptions, Value)> = vec![
        (
            "missing keys, default mode",
            json!({}),
            defaults,
            json!({"title": "New", "count": 3, "flag": null, "tags": [], "preset": ["a"],
                   "box": {"x": "dx", "inner": {"y": 1}, "rows": []}}),
        ),
        (
            "missing keys, empty mode",
            json!({}),
            empty,
            json!({"title": null, "count": null, "flag": null, "tags": [], "preset": [],
                   "box": {"x": null, "inner": {"y": null}, "rows": []}}),
        ),
        (
            "present keys kept, nested normalised, unknown removed",
            json!({"title": "T", "count": 0, "flag": false, "tags": ["a"], "preset": [],
                   "box": {"x": "", "rows": [{"k": "v", "junk": 1}, {}], "junk": 2}, "junk": 3}),
            defaults,
            json!({"title": "T", "count": 0, "flag": false, "tags": ["a"], "preset": [],
                   "box": {"x": "", "inner": {"y": 1}, "rows": [{"k": "v"}, {"k": "dk"}]}}),
        ),
        (
            "nulls for containers",
            json!({"tags": null, "box": null, "title": null}),
            defaults,
            json!({"title": null, "count": 3, "flag": null, "tags": [], "preset": ["a"],
                   "box": {"x": "dx", "inner": {"y": 1}, "rows": []}}),
        ),
        (
            "keep unknown keys at every level",
            json!({"box": {"rows": [{"old": 1}], "gone": true}, "removed_field": "data"}),
            empty.keep_unknown(),
            json!({"title": null, "count": null, "flag": null, "tags": [], "preset": [],
                   "box": {"x": null, "inner": {"y": null}, "rows": [{"k": null, "old": 1}], "gone": true},
                   "removed_field": "data"}),
        ),
        (
            "wrong shapes are kept for validation to report",
            json!({"count": "seven", "tags": "a,b", "box": 5}),
            empty,
            json!({"title": null, "count": "seven", "flag": null, "tags": "a,b", "preset": [], "box": 5}),
        ),
        (
            "data that is not an object",
            json!("nonsense"),
            empty,
            json!({"title": null, "count": null, "flag": null, "tags": [], "preset": [],
                   "box": {"x": null, "inner": {"y": null}, "rows": []}}),
        ),
    ];
    let defs = fields();
    for (name, data, opts, want) in cases {
        let got = Value::Object(normalize(&defs, &data, opts));
        assert_eq!(got, want, "{name}");
        // One key per field, in definition order, followed by kept unknown keys.
        let keys: Vec<&String> = got.as_object().unwrap().keys().take(defs.len()).collect();
        let ids: Vec<&String> = defs.iter().map(|f| &f.id).collect();
        assert_eq!(keys, ids, "{name}: key order");
    }
}

#[test]
fn normalisation_is_idempotent() {
    let defs = fields();
    let data = json!({"box": {"rows": [{}]}, "x": 1});
    for opts in [
        NormalizeOptions::defaults(),
        NormalizeOptions::empty().keep_unknown(),
    ] {
        let once = Value::Object(normalize(&defs, &data, opts));
        let twice = Value::Object(normalize(&defs, &once, opts));
        assert_eq!(once, twice);
    }
}

fn design(fields: Value) -> DesignFields {
    DesignFields::from_design_json(&json!({
        "report_sections": [{"id": "s", "label": "S", "fields": [{"id": "title", "type": "string", "label": "T"}]}],
        "finding_fields": fields,
        "finding_ordering": []
    }))
    .unwrap()
}

#[test]
fn compatibility_table() {
    let a = design(json!([
        {"id": "title", "type": "string", "label": ""},
        {"id": "sev", "type": "enum", "label": "", "choices": [{"value": "low", "label": ""}, {"value": "high", "label": ""}]},
        {"id": "num", "type": "number", "label": ""},
        {"id": "obj", "type": "object", "label": "", "properties": [
            {"id": "p", "type": "string", "label": ""},
            {"id": "q", "type": "boolean", "label": ""}
        ]},
        {"id": "rows", "type": "list", "label": "", "items": {"id": "", "type": "object", "label": "", "properties": [
            {"id": "r", "type": "date", "label": ""}
        ]}},
        {"id": "only_in_a", "type": "string", "label": ""}
    ]));
    type Case = (&'static str, Value, Vec<&'static str>);
    let cases: Vec<Case> = vec![
        ("identical", a.to_json()["finding_fields"].clone(), vec![]),
        (
            "fields missing in target are fine",
            json!([{"id": "title", "type": "string", "label": ""}]),
            vec![],
        ),
        (
            "extra fields in target are fine",
            json!([
                {"id": "title", "type": "string", "label": ""},
                {"id": "new", "type": "number", "label": ""}
            ]),
            vec![],
        ),
        (
            "type change",
            json!([{"id": "num", "type": "string", "label": ""}]),
            vec!["num"],
        ),
        (
            "enum superset is fine",
            json!([{"id": "sev", "type": "enum", "label": "", "choices": [
            {"value": "low", "label": ""}, {"value": "mid", "label": ""}, {"value": "high", "label": ""}]}]),
            vec![],
        ),
        (
            "enum value missing",
            json!([{"id": "sev", "type": "enum", "label": "", "choices": [{"value": "low", "label": ""}]}]),
            vec!["sev"],
        ),
        (
            "object property type change",
            json!([{"id": "obj", "type": "object", "label": "", "properties": [
            {"id": "p", "type": "number", "label": ""}]}]),
            vec!["obj.p"],
        ),
        (
            "list item property type change",
            json!([{"id": "rows", "type": "list", "label": "", "items": {"id": "", "type": "object", "label": "", "properties": [
            {"id": "r", "type": "string", "label": ""}]}}]),
            vec!["rows[].r"],
        ),
        (
            "list item type change",
            json!([{"id": "rows", "type": "list", "label": "", "items": {"id": "", "type": "string", "label": ""}}]),
            vec!["rows[]"],
        ),
        (
            "several at once",
            json!([
                {"id": "title", "type": "markdown", "label": ""},
                {"id": "num", "type": "boolean", "label": ""}
            ]),
            vec!["title", "num"],
        ),
    ];
    for (name, target_fields, want) in cases {
        let b = design(target_fields);
        let got = a.compatibility_with(&b);
        let paths: Vec<&str> = got.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, want, "{name}: {got:?}");
        assert!(
            got.iter()
                .all(|i| i.scope == Some(Scope::Finding) && !i.reason.is_empty())
        );
    }
}

#[test]
fn report_fields_compared_across_sections() {
    let a = default_design();
    let mut b = a.clone();
    // Move the customer field to another section and change its type.
    let mut customer = b.report_sections[0].fields.remove(1);
    customer.field_type = FieldType::Markdown;
    b.report_sections[2].fields.push(customer);
    let got = a.compatibility_with(&b);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].scope, got[0].path.as_str()),
        (Some(Scope::Report), "customer")
    );
    assert!(got[0].to_string().contains("report field customer"));
}

#[test]
fn path_parsing() {
    let ok = [
        ("a", vec![PathSegment::Key("a".into())]),
        (
            "a.b[3].c",
            vec![
                PathSegment::Key("a".into()),
                PathSegment::Key("b".into()),
                PathSegment::Index(3),
                PathSegment::Key("c".into()),
            ],
        ),
        (
            "a[0][1]",
            vec![
                PathSegment::Key("a".into()),
                PathSegment::Index(0),
                PathSegment::Index(1),
            ],
        ),
        ("", vec![]),
    ];
    for (text, segs) in ok {
        let p = FieldPath::parse(text).unwrap();
        assert_eq!(p.segments(), segs.as_slice(), "{text}");
        assert_eq!(p.to_string(), text);
    }
    for bad in [
        "a.", ".a", "a..b", "a[", "a[]", "a[x]", "a]b", "[0]", "a[1]b", "a[-1]",
    ] {
        assert!(FieldPath::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(
        FieldPath::root().key("a").index(2).key("b").to_string(),
        "a[2].b"
    );
}

#[test]
fn path_get_and_set() {
    let mut data = json!({"a": {"b": [{"c": 1}, {"c": 2}]}, "n": null});
    assert_eq!(get_value(&data, "a.b[1].c").unwrap(), Some(&json!(2)));
    assert_eq!(get_value(&data, "a.b[5].c").unwrap(), None);
    assert_eq!(get_value(&data, "a.x").unwrap(), None);
    assert_eq!(get_value(&data, "a.b.c").unwrap(), None);
    assert_eq!(get_value(&data, "").unwrap(), Some(&data.clone()));
    assert!(get_value(&data, "a..b").is_err());

    // Replace, insert, append.
    assert_eq!(
        set_value(&mut data, "a.b[1].c", json!(20)).unwrap(),
        Some(json!(2))
    );
    assert_eq!(
        set_value(&mut data, "a.b[0].d", json!("new")).unwrap(),
        None
    );
    assert_eq!(
        set_value(&mut data, "a.b[2]", json!({"c": 3})).unwrap(),
        None
    );
    assert_eq!(
        data["a"]["b"],
        json!([{"c": 1, "d": "new"}, {"c": 20}, {"c": 3}])
    );
    // A null on the way becomes a container.
    set_value(&mut data, "n.list[0]", json!("x")).unwrap();
    assert_eq!(data["n"], json!({"list": ["x"]}));
    // Missing keys on the way are created; gaps in lists and scalars on the way are errors.
    set_value(&mut data, "fresh.deep[0]", json!(true)).unwrap();
    assert_eq!(data["fresh"], json!({"deep": [true]}));
    for bad in ["a.b[9]", "a.b[7].c", "a.b[0].c.d"] {
        assert!(
            matches!(
                set_value(&mut data, bad, json!(1)),
                Err(PathError::NotFound(_))
            ),
            "{bad}"
        );
    }
    *get_value_mut(&mut data, "a.b[0].c").unwrap().unwrap() = json!(100);
    assert_eq!(data["a"]["b"][0]["c"], json!(100));
}

#[test]
fn field_lookup_by_path() {
    let defs = fields();
    let cases = [
        ("title", Some(FieldType::String)),
        ("box.inner.y", Some(FieldType::Number)),
        ("box.rows[4].k", Some(FieldType::String)),
        ("box.rows[0]", Some(FieldType::Object)),
        ("tags[2]", Some(FieldType::String)),
        ("box.missing", None),
        ("title.x", None),
        ("nope", None),
    ];
    for (p, want) in cases {
        assert_eq!(
            field_at(&defs, p).unwrap().map(|f| f.field_type),
            want,
            "{p}"
        );
    }
}
