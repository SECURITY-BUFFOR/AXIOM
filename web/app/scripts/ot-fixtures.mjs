// Generates reference results from @codemirror/state for the Rust OT crate (crates/axiom-ot).
// Run: node web/app/scripts/ot-fixtures.mjs > crates/axiom-ot/tests/fixtures/codemirror.json
import { ChangeSet, EditorSelection, Text } from '@codemirror/state';
const apply = (cs, doc) => cs.apply(Text.of(doc.split('\n'))).toString();

let seed = 0x5eed;
const rand = () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff);
const int = (n) => Math.floor(rand() * n);
const alphabet = ['a', 'b', 'c', '\n', 'x', 'é', '😀'];
const randText = (max) => Array.from({ length: int(max) }, () => alphabet[int(alphabet.length)]).join('');

// Editors never place a position inside a surrogate pair; neither do the fixtures.
const snap = (doc, pos) => (pos > 0 && pos < doc.length && /[\ud800-\udbff]/.test(doc[pos - 1]) ? pos - 1 : pos);

function randChanges(doc) {
  const len = doc.length;
  const specs = [];
  let pos = 0;
  const n = int(4);
  for (let i = 0; i < n && pos <= len; i++) {
    const from = snap(doc, pos + int(Math.max(1, len - pos + 1)));
    if (from > len || from < pos) break;
    const to = snap(doc, from + int(Math.min(4, len - from) + 1));
    specs.push({ from, to, insert: rand() < 0.7 ? randText(4) : '' });
    pos = to + 1;
  }
  return ChangeSet.of(specs, len);
}

function randSelection(doc) {
  const len = doc.length;
  const ranges = Array.from({ length: 1 + int(2) }, () => EditorSelection.range(snap(doc, int(len + 1)), snap(doc, int(len + 1))));
  return EditorSelection.create(ranges, int(ranges.length));
}

const cases = [];
for (let i = 0; i < 400; i++) {
  const doc = randText(12);
  const a = randChanges(doc);
  const b = randChanges(doc);
  const c = randChanges(apply(a, doc));
  const positions = Array.from({ length: 4 }, () => snap(doc, int(doc.length + 1)));
  const sel = randSelection(doc);
  cases.push({
    doc,
    a: a.toJSON(),
    b: b.toJSON(),
    c: c.toJSON(),
    applied_a: apply(a, doc),
    compose_ac: a.compose(c).toJSON(),
    map_ab: a.map(b).toJSON(),
    map_ab_before: a.map(b, true).toJSON(),
    positions,
    map_pos_neg: positions.map((p) => a.mapPos(p, -1)),
    map_pos_pos: positions.map((p) => a.mapPos(p, 1)),
    selection: sel.toJSON(),
    selection_mapped: sel.map(a).toJSON(),
  });
}
process.stdout.write(JSON.stringify(cases));
