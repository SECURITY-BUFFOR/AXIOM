//! Property tests: concurrent edits converge, composition and inversion are consistent.

use axiom_ot::{ChangeSet, ChangeSpec, MapPos, Selection, SelectionRange};
use proptest::prelude::*;

const UNITS: &[&str] = &["a", "b", "z", " ", "\n", "é", "中", "😀", "🎉", "𝄞"];

fn text(max: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(UNITS), 0..=max).prop_map(|v| v.concat())
}

/// UTF-16 offsets of the code point boundaries of `s`.
fn boundaries(s: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut pos = 0;
    for c in s.chars() {
        pos += c.len_utf16();
        out.push(pos);
    }
    out
}

/// Raw material for one change set: (from index, extra length, insert) triples that are turned
/// into code-point-aligned specs once the document is known.
type RawSpecs = Vec<(usize, usize, String)>;

fn raw_specs() -> impl Strategy<Value = RawSpecs> {
    prop::collection::vec((0usize..64, 0usize..4, text(3)), 0..5)
}

fn build(doc: &str, raw: &RawSpecs) -> ChangeSet {
    let bs = boundaries(doc);
    let specs: Vec<ChangeSpec> = raw
        .iter()
        .map(|(from, extra, insert)| {
            let i = from % bs.len();
            let j = (i + extra).min(bs.len() - 1);
            ChangeSpec {
                from: bs[i],
                to: Some(bs[j]),
                insert: insert.clone(),
            }
        })
        .collect();
    ChangeSet::of(&specs, doc.encode_utf16().count()).expect("valid specs")
}

fn roundtrip(c: &ChangeSet) -> ChangeSet {
    ChangeSet::from_json(&c.to_json().unwrap()).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Two clients edit the same document; applying either change first and the other one
    /// rebased over it gives the same document, and the composed sets agree.
    #[test]
    fn two_concurrent_changes_converge(doc in text(16), ra in raw_specs(), rb in raw_specs()) {
        let a = build(&doc, &ra);
        let b = build(&doc, &rb);
        let doc_a = a.apply_str(&doc).unwrap();
        let doc_b = b.apply_str(&doc).unwrap();
        let b_over_a = b.map(&a, false).unwrap();
        let a_over_b = a.map(&b, true).unwrap();
        let left = b_over_a.apply_str(&doc_a).unwrap();
        let right = a_over_b.apply_str(&doc_b).unwrap();
        prop_assert_eq!(&left, &right);
        prop_assert_eq!(a.compose(&b_over_a).unwrap().apply_str(&doc).unwrap(), left.clone());
        prop_assert_eq!(b.compose(&a_over_b).unwrap().apply_str(&doc).unwrap(), left);
    }

    /// A server accepts three changes made against the same base in arrival order, rebasing
    /// each over the earlier ones. The client that sent the last one rebases the incoming
    /// changes over its own unconfirmed change and ends with the server's document.
    #[test]
    fn server_and_client_views_converge(
        doc in text(16), ra in raw_specs(), rb in raw_specs(), rc in raw_specs()
    ) {
        let (a, b, c) = (build(&doc, &ra), build(&doc, &rb), build(&doc, &rc));
        // Server: a, then b rebased over a, then c rebased over both.
        let b1 = b.map(&a, false).unwrap();
        let c1 = c.map(&a, false).unwrap().map(&b1, false).unwrap();
        let server = c1.apply_str(&b1.apply_str(&a.apply_str(&doc).unwrap()).unwrap()).unwrap();
        // Client of c: applied c locally, then receives a and b1.
        let mut local = c.apply_str(&doc).unwrap();
        let mut pending = c.clone();
        for incoming in [&a, &b1] {
            let visible = incoming.map(&pending, true).unwrap();
            local = visible.apply_str(&local).unwrap();
            pending = pending.map(incoming, false).unwrap();
        }
        prop_assert_eq!(&pending, &c1);
        prop_assert_eq!(local, server);
    }

    /// Composition equals sequential application; inversion undoes; JSON round-trips.
    #[test]
    fn compose_invert_and_json(doc in text(16), ra in raw_specs(), rc in raw_specs()) {
        let a = build(&doc, &ra);
        let doc_a = a.apply_str(&doc).unwrap();
        let c = build(&doc_a, &rc);
        let doc_ac = c.apply_str(&doc_a).unwrap();
        let ac = a.compose(&c).unwrap();
        prop_assert_eq!(ac.apply_str(&doc).unwrap(), doc_ac.clone());
        prop_assert_eq!(ac.len(), doc.encode_utf16().count());
        prop_assert_eq!(ac.new_len(), doc_ac.encode_utf16().count());
        prop_assert_eq!(a.invert(&doc).unwrap().apply_str(&doc_a).unwrap(), doc.clone());
        prop_assert_eq!(roundtrip(&a), a.clone());
        prop_assert_eq!(roundtrip(&ac), ac.clone());
        prop_assert_eq!(a.desc().compose(&c.desc()).unwrap(), ac.desc());
        // ChangeSet::diff produces the same document.
        prop_assert_eq!(ChangeSet::diff(&doc, &doc_ac).apply_str(&doc).unwrap(), doc_ac);
    }

    /// Mapped positions and selections stay inside the new document, and mapping is
    /// monotonic. (Mapping through a composed set can differ from mapping step by step for
    /// positions inside changed ranges, in the library as well; the fixtures compare that
    /// exactly against @codemirror/state.)
    #[test]
    fn position_mapping_stays_in_bounds(
        doc in text(16), ra in raw_specs(), rc in raw_specs(), assoc in prop::bool::ANY
    ) {
        let a = build(&doc, &ra);
        let doc_a = a.apply_str(&doc).unwrap();
        let c = build(&doc_a, &rc);
        let ac = a.compose(&c).unwrap();
        let assoc = if assoc { 1 } else { -1 };
        let mut last = 0;
        for pos in 0..=ac.len() {
            let mapped = MapPos::map_pos(&ac, pos, assoc).unwrap();
            prop_assert!(mapped <= ac.new_len());
            prop_assert!(mapped >= last);
            last = mapped;
            let sel = Selection::new(vec![SelectionRange::new(pos, 0), SelectionRange::cursor(pos)], 1)
                .unwrap();
            for r in sel.map(&ac, assoc).unwrap().ranges {
                prop_assert!(r.to() <= ac.new_len());
            }
        }
    }
}
