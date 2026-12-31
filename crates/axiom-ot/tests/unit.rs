//! Hand-written checks of the documented behaviour (values confirmed with @codemirror/state).

use axiom_ot::{ChangeDesc, ChangeSet, ChangeSpec, MapMode, OtError, Selection, SelectionRange};
use serde_json::json;

fn cs(v: serde_json::Value) -> ChangeSet {
    ChangeSet::from_json(&v).unwrap()
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn json_form_and_apply() {
    let c = cs(json!([5, [0, " world"]]));
    assert_eq!(c.len(), 5);
    assert_eq!(c.new_len(), 11);
    assert_eq!(c.apply_str("hello").unwrap(), "hello world");
    // Multi-line insertions are stored as lines.
    let c = ChangeSet::of(
        &[ChangeSpec {
            from: 2,
            to: None,
            insert: "a\r\nb\n".into(),
        }],
        5,
    )
    .unwrap();
    assert_eq!(c.to_json().unwrap(), json!([2, [0, "a", "b", ""], 3]));
    assert_eq!(c.apply_str("12345").unwrap(), "12a\nb\n345");
    // Deletion and empty set.
    assert_eq!(
        cs(json!([1, [2], 2])).apply_str("abcde").unwrap(),
        "ade".to_owned()
    );
    assert!(ChangeSet::empty(3).is_empty());
    assert_eq!(ChangeSet::empty(3).to_json().unwrap(), json!([3]));
}

#[test]
fn lengths_are_utf16_code_units() {
    // "😀" is two UTF-16 code units.
    let doc = "a😀b";
    let c = cs(json!([1, [2, "x"], 1]));
    assert_eq!(c.apply_str(doc).unwrap(), "axb");
    let c = cs(json!([3, [0, "🎉"], 1]));
    assert_eq!(c.new_len(), 6);
    assert_eq!(c.apply_str(doc).unwrap(), "a😀🎉b");
    // Splitting a surrogate pair works on UTF-16 but cannot become a String.
    let split = cs(json!([2, [0, "x"], 2]));
    let out = split.apply_utf16(&units(doc)).unwrap();
    assert_eq!(out.len(), 5);
    assert_eq!(split.apply_str(doc), Err(OtError::InvalidUtf16));
}

#[test]
fn length_mismatch_is_an_error() {
    let c = cs(json!([5, [0, "x"]]));
    assert_eq!(
        c.apply_str("abc"),
        Err(OtError::LengthMismatch {
            expected: 5,
            actual: 3
        })
    );
    assert!(c.compose(&ChangeSet::empty(5)).is_err());
    assert!(c.map(&ChangeSet::empty(4), false).is_err());
    assert!(matches!(
        c.map_pos(6, 1),
        Err(OtError::PositionOutOfRange { pos: 6, len: 5 })
    ));
}

#[test]
fn invalid_json() {
    for v in [
        json!({}),
        json!([-1]),
        json!([1.5]),
        json!([[]]),
        json!([["x"]]),
        json!([[1, 2]]),
    ] {
        assert!(matches!(
            ChangeSet::from_json(&v),
            Err(OtError::InvalidJson(_))
        ));
    }
    assert!(ChangeDesc::from_json(&json!([1])).is_err());
}

#[test]
fn rebase_bias() {
    let a = cs(json!([2, [0, "a"], 2]));
    let b = cs(json!([2, [0, "b"], 2]));
    assert_eq!(
        a.map(&b, false).unwrap().to_json().unwrap(),
        json!([3, [0, "a"], 2])
    );
    assert_eq!(
        a.map(&b, true).unwrap().to_json().unwrap(),
        json!([2, [0, "a"], 3])
    );
    // Replacements of the same range: the remaining insertion is ordered by the bias.
    let a = cs(json!([1, [2, "a"], 1]));
    let b = cs(json!([1, [2, "b"], 1]));
    assert_eq!(
        a.map(&b, false).unwrap().to_json().unwrap(),
        json!([2, [0, "a"], 1])
    );
    assert_eq!(
        a.map(&b, true).unwrap().to_json().unwrap(),
        json!([1, [0, "a"], 2])
    );
}

#[test]
fn compose_keeps_adjacent_changes_apart() {
    let a = cs(json!([2, [1, "r"], 2]));
    let b = cs(json!([3, [0, "y"], 2]));
    assert_eq!(
        a.compose(&b).unwrap().to_json().unwrap(),
        json!([2, [1, "r"], [0, "y"], 2])
    );
    let b = cs(json!([3, [3, "Z"], 1]));
    let a = cs(json!([2, [0, "abc"], 2]));
    assert_eq!(
        a.compose(&b).unwrap().to_json().unwrap(),
        json!([2, [1, "aZ"], 1])
    );
}

#[test]
fn position_mapping_modes() {
    let c = cs(json!([2, [0, "a"], [2], [1, "xy"], 1]));
    assert_eq!(c.map_pos(2, -1).unwrap(), 2);
    assert_eq!(c.map_pos(2, 1).unwrap(), 3);
    assert_eq!(c.map_pos_mode(3, 1, MapMode::Simple).unwrap(), Some(3));
    assert_eq!(c.map_pos_mode(3, 1, MapMode::TrackDel).unwrap(), None);
    assert_eq!(c.map_pos_mode(4, 1, MapMode::TrackDel).unwrap(), Some(3));
    assert_eq!(c.map_pos_mode(4, 1, MapMode::TrackBefore).unwrap(), None);
    assert_eq!(c.map_pos_mode(5, 1, MapMode::TrackAfter).unwrap(), Some(5));
    assert_eq!(c.map_pos_mode(2, 1, MapMode::TrackAfter).unwrap(), None);
    assert_eq!(c.map_pos_mode(2, -1, MapMode::TrackAfter).unwrap(), Some(2));
}

#[test]
fn selections() {
    let sel = Selection::new(
        vec![SelectionRange::new(1, 3), SelectionRange::new(2, 5)],
        1,
    )
    .unwrap();
    assert_eq!(
        sel.to_json(),
        json!({"ranges": [{"anchor": 1, "head": 5}], "main": 0})
    );
    let c = cs(json!([2, [0, "a"], [2], [1, "xy"], 1]));
    let mapped = Selection::new(vec![SelectionRange::new(2, 5)], 0)
        .unwrap()
        .map(&c, -1)
        .unwrap();
    assert_eq!(mapped.main_range(), SelectionRange::new(3, 5));
    assert_eq!(
        Selection::cursor(2).map(&c, 1).unwrap().main_range(),
        SelectionRange::cursor(3)
    );
    assert!(Selection::new(vec![], 0).is_err());
}

#[test]
fn diff_touches_only_the_middle() {
    let c = ChangeSet::diff("hello 😀 world", "hello 🎉 world");
    assert_eq!(c.to_json().unwrap(), json!([6, [2, "🎉"], 6]));
    let c = ChangeSet::diff("aaa", "aaaa");
    assert_eq!(c.apply_str("aaa").unwrap(), "aaaa");
    assert_eq!(c.to_json().unwrap(), json!([3, [0, "a"]]));
    assert!(ChangeSet::diff("same", "same").is_empty());
}

#[test]
fn serde_round_trip() {
    let c = cs(json!([1, [2, "a", "b"], 1]));
    let s = serde_json::to_string(&c).unwrap();
    assert_eq!(s, r#"[1,[2,"a","b"],1]"#);
    let back: ChangeSet = serde_json::from_str(&s).unwrap();
    assert_eq!(back, c);
    assert_eq!(c.changes().unwrap(), vec![(1, 3, "a\nb".to_owned())]);
    let d = c.desc();
    assert_eq!(d.to_json(), json!([1, -1, 2, 3, 1, -1]));
    assert_eq!(d.inverted().to_json(), json!([1, -1, 3, 2, 1, -1]));
}

/// No document is that long, and adding such lengths up goes wrong.
#[test]
fn lengths_beyond_every_document_are_refused() {
    let huge = 1_u64 << 61;
    for changes in [
        json!([huge, [huge.wrapping_neg() + 5]]),
        json!([1_u64 << 63, 1_u64 << 63, 5]),
        json!([u64::from(u32::MAX), 1]),
    ] {
        let parsed = std::panic::catch_unwind(|| ChangeSet::from_json(&changes).map(|c| c.len()));
        let parsed = parsed.expect("no panic");
        assert!(matches!(parsed, Err(OtError::InvalidJson(_))), "{changes}");
    }
    for changes in [
        json!([huge, huge, huge, -1]),
        json!([1, u64::from(u32::MAX), 1, 1]),
    ] {
        let parsed = ChangeDesc::from_json(&changes);
        assert!(matches!(parsed, Err(OtError::InvalidJson(_))), "{changes}");
    }
}
