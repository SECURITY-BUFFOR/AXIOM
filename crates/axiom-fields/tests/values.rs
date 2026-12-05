//! Lenient and strict value validation, CVSS syntax and the CWE catalogue (S04).

use axiom_fields::cvss_syntax::{CvssVersion, detect_version, is_valid_vector};
use axiom_fields::*;
use serde_json::{Value, json};

fn f(v: Value) -> Field {
    Field::from_json(&v, "").unwrap()
}

fn kinds(checker: &ValueChecker, field: &Field, value: Value) -> Vec<IssueKind> {
    checker
        .check_value(field, &value, "x")
        .into_iter()
        .map(|i| i.kind)
        .collect()
}

#[test]
fn per_type_rules() {
    use IssueKind::*;
    let string = f(json!({"id": "s", "type": "string", "label": "", "pattern": "[A-Z]{2}-\\d+"}));
    let bad_pattern = f(json!({"id": "s", "type": "string", "label": "", "pattern": "(["}));
    let lookahead =
        f(json!({"id": "s", "type": "string", "label": "", "pattern": "(?=.*\\d)[A-Za-z\\d]{8,}"}));
    let negative_lookahead =
        f(json!({"id": "s", "type": "string", "label": "", "pattern": "(?!admin)[a-z]+"}));
    let lookbehind =
        f(json!({"id": "s", "type": "string", "label": "", "pattern": "\\w+(?<!_tmp)"}));
    let backreference =
        f(json!({"id": "s", "type": "string", "label": "", "pattern": "(\\w)\\1-(['\"]).*\\2"}));
    let markdown = f(json!({"id": "m", "type": "markdown", "label": ""}));
    let cvss_any = f(json!({"id": "c", "type": "cvss", "label": "", "cvss_version": null}));
    let cvss31 = f(json!({"id": "c", "type": "cvss", "label": "", "cvss_version": "CVSS:3.1"}));
    let cvss40 = f(json!({"id": "c", "type": "cvss", "label": "", "cvss_version": "CVSS:4.0"}));
    let cwe = f(json!({"id": "w", "type": "cwe", "label": ""}));
    let date = f(json!({"id": "d", "type": "date", "label": ""}));
    let number = f(json!({"id": "n", "type": "number", "label": "", "minimum": 1, "maximum": 10}));
    let boolean = f(json!({"id": "b", "type": "boolean", "label": ""}));
    let enumf = f(
        json!({"id": "e", "type": "enum", "label": "", "choices": [{"value": "a", "label": "A"}]}),
    );
    let combo = f(json!({"id": "c", "type": "combobox", "label": "", "suggestions": ["x"]}));
    let user = f(json!({"id": "u", "type": "user", "label": ""}));
    let json_plain = f(json!({"id": "j", "type": "json", "label": ""}));
    let json_schema = f(
        json!({"id": "j", "type": "json", "label": "", "schema": {"type": "object", "required": ["a"]}}),
    );
    let json_bad_schema = f(json!({"id": "j", "type": "json", "label": "", "schema": {"type": 3}}));

    let v31 = "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H";
    let v40 = "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N";

    // (field, value, lenient result, strict result)
    let cases: Vec<(&Field, Value, Vec<IssueKind>, Vec<IssueKind>)> = vec![
        (&string, json!("AB-12"), vec![], vec![]),
        (&string, json!("ab-12"), vec![], vec![PatternMismatch]),
        (&string, json!("xAB-12x"), vec![], vec![PatternMismatch]),
        (&string, json!(""), vec![], vec![]),
        (&string, json!(null), vec![], vec![]),
        (&string, json!(12), vec![WrongType], vec![WrongType]),
        (&bad_pattern, json!("x"), vec![], vec![InvalidPattern]),
        // Look-around and backreferences, matched against the whole value.
        (&lookahead, json!("abcdefg1"), vec![], vec![]),
        (&lookahead, json!("abcdefgh"), vec![], vec![PatternMismatch]),
        (&lookahead, json!("abc1"), vec![], vec![PatternMismatch]),
        (
            &lookahead,
            json!("abcdefg1 trailing"),
            vec![],
            vec![PatternMismatch],
        ),
        (&negative_lookahead, json!("root"), vec![], vec![]),
        (
            &negative_lookahead,
            json!("admin"),
            vec![],
            vec![PatternMismatch],
        ),
        (
            &negative_lookahead,
            json!("administrator"),
            vec![],
            vec![PatternMismatch],
        ),
        (&lookbehind, json!("data"), vec![], vec![]),
        (
            &lookbehind,
            json!("data_tmp"),
            vec![],
            vec![PatternMismatch],
        ),
        (&backreference, json!("aa-'x'"), vec![], vec![]),
        (
            &backreference,
            json!("ab-'x'"),
            vec![],
            vec![PatternMismatch],
        ),
        (
            &backreference,
            json!("aa-'x\""),
            vec![],
            vec![PatternMismatch],
        ),
        (&markdown, json!("**x**"), vec![], vec![]),
        (&markdown, json!(["x"]), vec![WrongType], vec![WrongType]),
        (&cvss_any, json!("n/a"), vec![], vec![]),
        (&cvss_any, json!(""), vec![], vec![]),
        (&cvss_any, json!(v31), vec![], vec![]),
        (&cvss_any, json!(v40), vec![], vec![]),
        (
            &cvss_any,
            json!("AV:N/AC:L/Au:N/C:P/I:P/A:P"),
            vec![],
            vec![],
        ),
        (&cvss_any, json!("CVSS:3.1/AV:N"), vec![], vec![InvalidCvss]),
        (&cvss_any, json!("garbage"), vec![], vec![InvalidCvss]),
        (&cvss_any, json!(9.8), vec![WrongType], vec![WrongType]),
        (&cvss31, json!(v31), vec![], vec![]),
        (&cvss31, json!(v40), vec![], vec![CvssVersionMismatch]),
        (
            &cvss31,
            json!("CVSS:3.0/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H"),
            vec![],
            vec![CvssVersionMismatch],
        ),
        (&cvss31, json!("n/a"), vec![], vec![]),
        (&cvss40, json!(v40), vec![], vec![]),
        (&cvss40, json!(v31), vec![], vec![CvssVersionMismatch]),
        (&cwe, json!("CWE-79"), vec![], vec![]),
        (&cwe, json!("CWE-16"), vec![], vec![]),
        (&cwe, json!("CWE-310"), vec![], vec![]),
        (&cwe, json!("CWE-377"), vec![], vec![UnknownCwe]),
        (&cwe, json!("CWE-999999"), vec![], vec![UnknownCwe]),
        (&cwe, json!("79"), vec![], vec![UnknownCwe]),
        (&cwe, json!("CWE-079"), vec![], vec![UnknownCwe]),
        (&cwe, json!(null), vec![], vec![]),
        (&cwe, json!(79), vec![WrongType], vec![WrongType]),
        (&date, json!("2025-03-02"), vec![], vec![]),
        (&date, json!("2024-02-29"), vec![], vec![]),
        (&date, json!("2023-02-29"), vec![], vec![InvalidDate]),
        (&date, json!("2025-3-2"), vec![], vec![InvalidDate]),
        (&date, json!("02.03.2025"), vec![], vec![InvalidDate]),
        (
            &date,
            json!("2025-03-02T10:00:00Z"),
            vec![],
            vec![InvalidDate],
        ),
        (&date, json!(null), vec![], vec![]),
        (&number, json!(5), vec![], vec![]),
        (&number, json!(1), vec![], vec![]),
        (&number, json!(10.0), vec![], vec![]),
        (&number, json!(0.5), vec![], vec![OutOfRange]),
        (&number, json!(11), vec![], vec![OutOfRange]),
        (&number, json!("5"), vec![WrongType], vec![WrongType]),
        (&number, json!(null), vec![], vec![]),
        (&boolean, json!(true), vec![], vec![]),
        (&boolean, json!("true"), vec![WrongType], vec![WrongType]),
        (&boolean, json!(0), vec![WrongType], vec![WrongType]),
        (&enumf, json!("a"), vec![], vec![]),
        (&enumf, json!("b"), vec![], vec![UnknownChoice]),
        (&enumf, json!(null), vec![], vec![]),
        (&enumf, json!(1), vec![WrongType], vec![WrongType]),
        (&combo, json!("anything"), vec![], vec![]),
        (&combo, json!(true), vec![WrongType], vec![WrongType]),
        (&user, json!("u1"), vec![], vec![]),
        (&user, json!(null), vec![], vec![]),
        (&user, json!({"id": "u1"}), vec![WrongType], vec![WrongType]),
        (&json_plain, json!("{\"a\": 1}"), vec![], vec![]),
        (&json_plain, json!("{not json"), vec![], vec![InvalidJson]),
        (&json_plain, json!({"already": "parsed"}), vec![], vec![]),
        (&json_schema, json!("{\"a\": 1}"), vec![], vec![]),
        (
            &json_schema,
            json!("{\"b\": 1}"),
            vec![],
            vec![SchemaMismatch],
        ),
        (&json_schema, json!("[1]"), vec![], vec![SchemaMismatch]),
        (&json_schema, json!({"a": 2}), vec![], vec![]),
        (&json_schema, json!({"b": 2}), vec![], vec![SchemaMismatch]),
        (&json_schema, json!(""), vec![], vec![]),
        (&json_bad_schema, json!("{}"), vec![], vec![InvalidSchema]),
    ];
    let lenient = ValueChecker::lenient();
    let strict = ValueChecker::strict();
    for (i, (field, value, want_lenient, want_strict)) in cases.into_iter().enumerate() {
        assert_eq!(
            kinds(&lenient, field, value.clone()),
            want_lenient,
            "case {i} lenient: {value}"
        );
        assert_eq!(
            kinds(&strict, field, value.clone()),
            want_strict,
            "case {i} strict: {value}"
        );
    }
}

#[test]
fn users_are_checked_against_members_in_strict_mode() {
    let user = f(json!({"id": "u", "type": "user", "label": ""}));
    let members = ["alice", "bob"];
    let is_member = |id: &str| members.contains(&id);
    let strict = ValueChecker::strict().with_users(&is_member);
    assert!(strict.check_value(&user, &json!("alice"), "u").is_empty());
    assert_eq!(
        strict.check_value(&user, &json!("mallory"), "u")[0].kind,
        IssueKind::UnknownUser
    );
    // Lenient mode does not look at membership.
    let lenient = ValueChecker::lenient().with_users(&is_member);
    assert!(
        lenient
            .check_value(&user, &json!("mallory"), "u")
            .is_empty()
    );
}

#[test]
fn custom_cvss_check_replaces_syntax_check() {
    let cvss = f(json!({"id": "c", "type": "cvss", "label": "", "cvss_version": "CVSS:3.1"}));
    let never = |_: &str| false;
    let checker = ValueChecker::strict().with_cvss(&never);
    let v = json!("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H");
    assert_eq!(
        checker.check_value(&cvss, &v, "c")[0].kind,
        IssueKind::InvalidCvss
    );
    assert!(checker.check_value(&cvss, &json!("n/a"), "c").is_empty());
}

#[test]
fn nested_values_report_full_paths() {
    let fields = fields_from_json(
        &json!([
            {"id": "hosts", "type": "list", "label": "", "items": {"id": "", "type": "object", "label": "", "properties": [
                {"id": "port", "type": "number", "label": "", "maximum": 65535},
                {"id": "tags", "type": "list", "label": "", "items": {"id": "", "type": "enum", "label": "", "choices": [{"value": "web", "label": "Web"}]}}
            ]}},
            {"id": "when", "type": "date", "label": ""}
        ]),
        "",
    )
    .unwrap();
    let data = json!({
        "hosts": [
            {"port": 80, "tags": ["web"]},
            {"port": 70000, "tags": ["web", "db"]},
            {"port": "x", "tags": "web"}
        ],
        "when": "tomorrow",
        "unknown_key": 5
    });
    let strict: Vec<(String, IssueKind)> = ValueChecker::strict()
        .check_data(&fields, &data, "section")
        .into_iter()
        .map(|i| (i.path, i.kind))
        .collect();
    assert_eq!(
        strict,
        vec![
            ("section.hosts[1].port".to_string(), IssueKind::OutOfRange),
            (
                "section.hosts[1].tags[1]".to_string(),
                IssueKind::UnknownChoice
            ),
            ("section.hosts[2].port".to_string(), IssueKind::WrongType),
            ("section.hosts[2].tags".to_string(), IssueKind::WrongType),
            ("section.when".to_string(), IssueKind::InvalidDate),
        ]
    );
    let lenient: Vec<String> = ValueChecker::lenient()
        .check_data(&fields, &data, "")
        .into_iter()
        .map(|i| i.path)
        .collect();
    assert_eq!(lenient, ["hosts[2].port", "hosts[2].tags"]);

    // An object field holding something else, and data that is not an object.
    let obj = vec![Field::object(
        "o",
        "",
        vec![Field::new("a", FieldType::String, "")],
    )];
    let issues = ValueChecker::lenient().check_data(&obj, &json!({"o": [1]}), "");
    assert_eq!(issues[0].path, "o");
    let issues = ValueChecker::lenient().check_data(&obj, &json!([1]), "root");
    assert_eq!(
        (issues[0].path.as_str(), issues[0].kind),
        ("root", IssueKind::WrongType)
    );
    assert!(
        ValueChecker::strict()
            .check_data(&obj, &Value::Null, "")
            .is_empty()
    );
}

#[test]
fn empty_values() {
    let obj = Field::object(
        "o",
        "",
        vec![
            Field::new("a", FieldType::String, ""),
            Field::list("l", "", Field::new("", FieldType::String, "")),
        ],
    );
    let cases = [
        (json!(null), true),
        (json!(""), true),
        (json!("  \n"), true),
        (json!([]), true),
        (json!({"a": "", "l": []}), true),
        (json!({}), true),
        (json!({"a": "x", "l": []}), false),
        (json!({"a": null, "l": ["x"]}), false),
        (json!(0), false),
        (json!(false), false),
    ];
    for (v, want) in cases {
        assert_eq!(is_empty_value(&obj, &v), want, "{v}");
    }
}

#[test]
fn cvss_vector_syntax() {
    let cases = [
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H",
            Some(CvssVersion::V3_1),
            true,
        ),
        (
            "CVSS:3.1/C:H/I:H/A:H/AV:N/AC:L/PR:L/UI:N/S:C",
            Some(CvssVersion::V3_1),
            true,
        ),
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/E:F/RL:O/RC:C/CR:H/MAV:L/MS:X",
            Some(CvssVersion::V3_1),
            true,
        ),
        (
            "CVSS:3.0/AV:P/AC:H/PR:H/UI:R/S:U/C:N/I:N/A:N",
            Some(CvssVersion::V3_0),
            true,
        ),
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H",
            Some(CvssVersion::V3_1),
            false,
        ),
        (
            "CVSS:3.1/AV:N/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H",
            Some(CvssVersion::V3_1),
            false,
        ),
        (
            "CVSS:3.1/AV:X/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H",
            Some(CvssVersion::V3_1),
            false,
        ),
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/",
            Some(CvssVersion::V3_1),
            false,
        ),
        (
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H/XX:1",
            Some(CvssVersion::V3_1),
            false,
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
            Some(CvssVersion::V4_0),
            true,
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:A/MSI:S/U:Amber",
            Some(CvssVersion::V4_0),
            true,
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N",
            Some(CvssVersion::V4_0),
            false,
        ),
        (
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:R/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
            Some(CvssVersion::V4_0),
            false,
        ),
        ("AV:N/AC:L/Au:N/C:P/I:P/A:P", Some(CvssVersion::V2), true),
        (
            "AV:N/AC:L/Au:N/C:P/I:P/A:P/E:POC/RL:OF/RC:C/CDP:LM/TD:H/CR:M/IR:M/AR:ND",
            Some(CvssVersion::V2),
            true,
        ),
        ("AV:N/AC:L/Au:N/C:P/I:P", None, false),
        ("CVSS:2.0/AV:N/AC:L/Au:N/C:P/I:P/A:P", None, false),
        ("n/a", None, false),
        ("", None, false),
    ];
    for (v, version, valid) in cases {
        assert_eq!(detect_version(v), version, "{v}");
        assert_eq!(is_valid_vector(v), valid, "{v}");
    }
}

#[test]
fn cwe_catalogue() {
    let (version, date) = cwe::catalogue_version();
    assert_eq!((version, date), ("5.0", "2026-10-28"));
    // Every weakness and category that is not deprecated (CWE 5.0: 956 + 396).
    let count = |k: cwe::CweKind| cwe::all().iter().filter(|e| e.kind == k).count();
    assert_eq!(count(cwe::CweKind::Weakness), 956);
    assert_eq!(count(cwe::CweKind::Category), 396);
    assert!(
        cwe::all()
            .iter()
            .all(|e| e.status != "Deprecated" && !e.name.is_empty())
    );
    let config = cwe::lookup(16).unwrap();
    assert_eq!(
        (config.kind, config.name.as_str(), config.status.as_str()),
        (cwe::CweKind::Category, "Configuration", "Obsolete")
    );
    assert!(!config.description.is_empty());
    assert_eq!(
        cwe::lookup_reference("CWE-310").map(|e| e.kind),
        Some(cwe::CweKind::Category)
    );
    // Deprecated entries are left out.
    assert!(cwe::lookup(377).is_none());
    let xss = cwe::lookup(79).unwrap();
    assert_eq!(xss.kind, cwe::CweKind::Weakness);
    assert!(xss.name.contains("Web Page Generation"));
    assert!(!xss.description.is_empty());
    assert_eq!(xss.parent, Some(74));
    assert_eq!(xss.reference(), "CWE-79");
    assert_eq!(cwe::lookup_reference("CWE-89").map(|e| e.id), Some(89));
    for bad in [
        "CWE-",
        "CWE-0",
        "CWE-079",
        "cwe-79",
        "CWE-79a",
        "79",
        "CWE-99999999999",
    ] {
        assert_eq!(cwe::parse_reference(bad), None, "{bad}");
    }
    // Pillars have no parent; everything else reaches a pillar.
    let pillars: Vec<u32> = cwe::all()
        .iter()
        .filter(|e| e.kind == cwe::CweKind::Weakness && e.parent.is_none())
        .map(|e| e.id)
        .collect();
    assert!(pillars.contains(&707) && pillars.contains(&284));
    let chain: Vec<u32> = cwe::ancestors(79).iter().map(|e| e.id).collect();
    assert_eq!(chain.last(), Some(&707));
    assert!(cwe::children(74).any(|e| e.id == 79));
    assert!(cwe::search("sql command").iter().any(|e| e.id == 89));
    assert!(cwe::search("  ").is_empty());
    // Ids are sorted and unique; every parent exists.
    let ids: Vec<u32> = cwe::all().iter().map(|e| e.id).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
    for e in cwe::all() {
        if let Some(p) = e.parent {
            assert!(cwe::lookup(p).is_some(), "parent of {} missing", e.id);
        }
    }
}
