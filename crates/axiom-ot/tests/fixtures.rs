//! Replays `tests/fixtures.json`, recorded by running `@codemirror/state` itself
//! (`fixtures-gen/generate.mjs`), and requires identical results.

use std::sync::OnceLock;

use axiom_ot::{ChangeDesc, ChangeSet, ChangeSpec, MapMode, Selection};
use serde_json::{Value, json};

fn fixtures() -> &'static Value {
    static FIXTURES: OnceLock<Value> = OnceLock::new();
    FIXTURES.get_or_init(|| {
        // AXIOM_OT_FIXTURES may point to a larger generated file for a stress run.
        let raw = match std::env::var("AXIOM_OT_FIXTURES") {
            Ok(path) if !path.is_empty() => {
                std::fs::read_to_string(path).expect("read AXIOM_OT_FIXTURES")
            }
            _ => include_str!("fixtures.json").to_owned(),
        };
        serde_json::from_str(&raw).expect("fixtures parse")
    })
}

fn cs(v: &Value) -> ChangeSet {
    ChangeSet::from_json(v).unwrap_or_else(|e| panic!("parse {v}: {e}"))
}

fn js(c: &ChangeSet) -> Value {
    c.to_json().expect("serialises")
}

fn opt(v: Option<usize>) -> Value {
    v.map_or(Value::Null, Value::from)
}

fn check_map_pos(c: &ChangeSet, expected: &Value, ctx: &str) {
    for row in expected.as_array().unwrap() {
        let pos = row[0].as_u64().unwrap() as usize;
        let assoc = row[1].as_i64().unwrap() as i32;
        let got = json!([
            pos,
            assoc,
            opt(c.map_pos_mode(pos, assoc, MapMode::Simple).unwrap()),
            opt(c.map_pos_mode(pos, assoc, MapMode::TrackDel).unwrap()),
            opt(c.map_pos_mode(pos, assoc, MapMode::TrackBefore).unwrap()),
            opt(c.map_pos_mode(pos, assoc, MapMode::TrackAfter).unwrap()),
        ]);
        assert_eq!(&got, row, "{ctx}: map_pos of {}", js(c));
        // The description maps positions the same way.
        assert_eq!(
            c.desc().map_pos(pos, assoc).unwrap(),
            row[2].as_u64().unwrap() as usize
        );
    }
}

#[test]
fn random_cases_match_codemirror() {
    let cases = fixtures()["random"].as_array().unwrap();
    assert!(cases.len() >= 400, "need at least 400 recorded cases");
    for case in cases {
        let id = &case["id"];
        let ctx = format!("case {id}");
        let doc = case["doc"].as_str().unwrap();
        let (a, b, c) = (cs(&case["a"]), cs(&case["b"]), cs(&case["c"]));

        // JSON round trip and lengths.
        assert_eq!(js(&a), case["a"], "{ctx}");
        let lens = &case["a_len"];
        assert_eq!(a.len() as u64, lens[0].as_u64().unwrap(), "{ctx}");
        assert_eq!(a.new_len() as u64, lens[1].as_u64().unwrap(), "{ctx}");
        assert_eq!(a.is_empty(), lens[2].as_bool().unwrap(), "{ctx}");
        assert_eq!(a.desc().to_json(), case["a_desc"], "{ctx}");
        assert_eq!(ChangeDesc::from_json(&case["a_desc"]).unwrap(), a.desc());

        // Building from specs like ChangeSet.of.
        for (specs, expected) in [("specs_a", "a"), ("specs_b", "b")] {
            let specs: Vec<ChangeSpec> = serde_json::from_value(case[specs].clone()).unwrap();
            let built = ChangeSet::of(&specs, doc.encode_utf16().count()).unwrap();
            assert_eq!(js(&built), case[expected], "{ctx}: of({specs:?})");
        }
        let doc_a = case["doc_a"].as_str().unwrap();
        let specs_c: Vec<ChangeSpec> = serde_json::from_value(case["specs_c"].clone()).unwrap();
        let built_c = ChangeSet::of(&specs_c, doc_a.encode_utf16().count()).unwrap();
        assert_eq!(js(&built_c), case["c"], "{ctx}: of(specs_c)");

        // Apply.
        assert_eq!(a.apply_str(doc).unwrap(), doc_a, "{ctx}");
        assert_eq!(b.apply_str(doc).unwrap(), case["doc_b"], "{ctx}");

        // Compose.
        let ac = a.compose(&c).unwrap();
        assert_eq!(
            js(&ac),
            case["compose_ac"],
            "{ctx}: compose {} {}",
            case["a"],
            case["c"]
        );
        assert_eq!(ac.apply_str(doc).unwrap(), case["doc_ac"], "{ctx}");
        assert_eq!(
            a.desc().compose(&c.desc()).unwrap().to_json(),
            case["compose_ac_desc"],
            "{ctx}"
        );

        // Map (rebase), both biases, both directions.
        for (x, y, name, before) in [
            (&a, &b, "map_a_b_after", false),
            (&a, &b, "map_a_b_before", true),
            (&b, &a, "map_b_a_after", false),
            (&b, &a, "map_b_a_before", true),
        ] {
            let got = x.map(y, before).unwrap();
            assert_eq!(
                js(&got),
                case[name],
                "{ctx}: {name} {} over {}",
                js(x),
                js(y)
            );
        }
        assert_eq!(
            a.desc().map(&b.desc(), false).unwrap().to_json(),
            case["map_a_b_after_desc"],
            "{ctx}"
        );
        assert_eq!(
            a.desc().map(&b.desc(), true).unwrap().to_json(),
            case["map_a_b_before_desc"],
            "{ctx}"
        );

        // Convergence: a then rebased b equals b then rebased a.
        let b_mapped = b.map(&a, false).unwrap();
        let a_mapped = a.map(&b, true).unwrap();
        let left = b_mapped.apply_str(doc_a).unwrap();
        let right = a_mapped.apply_str(case["doc_b"].as_str().unwrap()).unwrap();
        assert_eq!(left, case["converged"], "{ctx}");
        assert_eq!(right, case["converged"], "{ctx}");
        assert_eq!(
            js(&a.compose(&b_mapped).unwrap()),
            case["compose_a_bmapped"],
            "{ctx}"
        );
        assert_eq!(
            js(&b.compose(&a_mapped).unwrap()),
            case["compose_b_amapped"],
            "{ctx}"
        );

        // Invert.
        let inv = a.invert(doc).unwrap();
        assert_eq!(js(&inv), case["invert_a"], "{ctx}");
        assert_eq!(inv.apply_str(doc_a).unwrap(), doc, "{ctx}");

        // Position mapping.
        check_map_pos(&a, &case["map_pos_a"], &ctx);
        check_map_pos(&ac, &case["map_pos_ac"], &ctx);

        // Selections.
        let sel = &case["selection"];
        let input = Selection::from_json(&sel["input"]).unwrap();
        assert_eq!(input.to_json(), sel["input"], "{ctx}");
        let created = Selection::new(input.ranges, input.main).unwrap();
        assert_eq!(
            created.to_json(),
            sel["created"],
            "{ctx}: create {}",
            sel["input"]
        );
        assert_eq!(
            created.map(&a, -1).unwrap().to_json(),
            sel["mapped_neg"],
            "{ctx}"
        );
        assert_eq!(
            created.map(&a, 1).unwrap().to_json(),
            sel["mapped_pos"],
            "{ctx}"
        );
    }
}

#[test]
fn server_sequences_match_codemirror() {
    for case in fixtures()["sequences"].as_array().unwrap() {
        let ctx = format!("sequence {}", case["id"]);
        let doc = case["doc"].as_str().unwrap().to_owned();
        let mut accepted: Vec<ChangeSet> = Vec::new();
        let mut server = doc.clone();
        for step in case["steps"].as_array().unwrap() {
            let seen = step["seen"].as_u64().unwrap() as usize;
            let mut rebased = cs(&step["change"]);
            for other in &accepted[seen..] {
                rebased = rebased.map(other, false).unwrap();
            }
            assert_eq!(js(&rebased), step["rebased"], "{ctx}");
            server = rebased.apply_str(&server).unwrap();
            assert_eq!(server, step["doc_after"], "{ctx}");
            accepted.push(rebased);
        }
        let mut total = ChangeSet::empty(doc.encode_utf16().count());
        for c in &accepted {
            total = total.compose(c).unwrap();
        }
        assert_eq!(js(&total), case["composed"], "{ctx}");
        assert_eq!(total.apply_str(&doc).unwrap(), case["final"], "{ctx}");
    }
}

#[test]
fn edge_cases_match_codemirror() {
    for case in fixtures()["edge"].as_array().unwrap() {
        let c = cs(&case["json"]);
        let ctx = format!("edge {}", case["json"]);
        assert_eq!(js(&c), case["emitted"], "{ctx}");
        let lens = &case["lengths"];
        assert_eq!(c.len() as u64, lens[0].as_u64().unwrap(), "{ctx}");
        assert_eq!(c.new_len() as u64, lens[1].as_u64().unwrap(), "{ctx}");
        assert_eq!(c.is_empty(), lens[2].as_bool().unwrap(), "{ctx}");
        let doc = case["doc"].as_str().unwrap();
        assert_eq!(c.apply_str(doc).unwrap(), case["applied"], "{ctx}");
        assert_eq!(js(&c.invert(doc).unwrap()), case["invert"], "{ctx}");
        check_map_pos(&c, &case["map_pos"], &ctx);
        for row in case["map"].as_array().unwrap() {
            let other = cs(&row[0]);
            for (expected, before) in [(&row[1], false), (&row[2], true)] {
                if expected.is_null() {
                    continue; // the library itself rejects this combination
                }
                assert_eq!(
                    &js(&c.map(&other, before).unwrap()),
                    expected,
                    "{ctx} over {} before={before}",
                    row[0]
                );
            }
        }
        for row in case["compose"].as_array().unwrap() {
            if row[1].is_null() {
                continue;
            }
            assert_eq!(
                js(&c.compose(&cs(&row[0])).unwrap()),
                row[1],
                "{ctx} then {}",
                row[0]
            );
        }
    }
}

#[test]
fn invalid_json_is_rejected() {
    for v in fixtures()["invalid_json"].as_array().unwrap() {
        assert!(ChangeSet::from_json(v).is_err(), "{v} must be rejected");
    }
}
