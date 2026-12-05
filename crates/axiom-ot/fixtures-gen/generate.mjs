// Generates ../tests/fixtures.json by running the real @codemirror/state library.
//
// Usage: npm install && node generate.mjs [cases] [seed] [output path]
//
// Every case records inputs (documents, change sets as ChangeSet.toJSON()) and the results the
// library produces, so the Rust crate can replay them and compare exactly.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { ChangeSet, EditorSelection, MapMode, Text } from '@codemirror/state';

const CASES = Number(process.argv[2] ?? 600);
let seed = Number(process.argv[3] ?? 20261202) >>> 0;

// mulberry32: small deterministic PRNG so the fixture file is reproducible.
function rand() {
  seed = (seed + 0x6d2b79f5) >>> 0;
  let t = seed;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const int = (n) => Math.floor(rand() * n);
const pick = (xs) => xs[int(xs.length)];

// Units are whole code points, so every generated position is a code point boundary.
const UNITS = ['a', 'b', 'c', 'x', 'y', 'z', ' ', '\n', 'é', 'ż', '中', '😀', '🎉', '𝄞', '\t'];

function randText(max) {
  let s = '';
  const n = int(max + 1);
  for (let i = 0; i < n; i++) s += pick(UNITS);
  return s;
}

// UTF-16 offsets of every code point boundary in s (including 0 and s.length).
function boundaries(s) {
  const out = [0];
  let i = 0;
  for (const ch of s) {
    i += ch.length;
    out.push(i);
  }
  return out;
}

// A random change spec list against `doc`, positions on code point boundaries.
// Small documents and clustered positions make adjacent/overlapping specs common.
function randSpecs(doc, maxSpecs = 4) {
  const bs = boundaries(doc);
  const n = int(maxSpecs + 1);
  const specs = [];
  let anchor = pick(bs);
  for (let i = 0; i < n; i++) {
    const near = rand() < 0.5;
    const from = near ? bs[Math.max(0, Math.min(bs.length - 1, bs.indexOf(anchor) + int(3) - 1))] : pick(bs);
    const kind = rand();
    let to = from;
    if (kind < 0.55) {
      const later = bs.filter((b) => b >= from);
      to = later[Math.min(later.length - 1, int(4))];
    }
    const insert = kind < 0.25 ? '' : randText(3);
    specs.push(to === from ? { from, insert } : { from, to, insert });
    anchor = rand() < 0.5 ? from : to;
  }
  return specs;
}

const json = (cs) => cs.toJSON();
const str = (text) => text.toString();
const asText = (s) => Text.of(s.split('\n'));
const apply = (cs, s) => str(cs.apply(asText(s)));

function mapPositions(cs) {
  const out = [];
  for (let pos = 0; pos <= cs.length; pos++) {
    for (const assoc of [-1, 1]) {
      out.push([
        pos,
        assoc,
        cs.mapPos(pos, assoc, MapMode.Simple),
        cs.mapPos(pos, assoc, MapMode.TrackDel),
        cs.mapPos(pos, assoc, MapMode.TrackBefore),
        cs.mapPos(pos, assoc, MapMode.TrackAfter),
      ]);
    }
  }
  return out;
}

function randSelection(doc) {
  const bs = boundaries(doc);
  const n = 1 + int(3);
  const ranges = [];
  for (let i = 0; i < n; i++) {
    const anchor = pick(bs);
    const head = rand() < 0.4 ? anchor : pick(bs);
    ranges.push({ anchor, head });
  }
  return { ranges, main: int(n) };
}

function selectionCase(sel, cs) {
  const ranges = sel.ranges.map((r) => EditorSelection.range(r.anchor, r.head));
  const created = EditorSelection.create(ranges, sel.main);
  return {
    input: sel,
    created: created.toJSON(),
    mapped_neg: created.map(cs, -1).toJSON(),
    mapped_pos: created.map(cs, 1).toJSON(),
  };
}

function randomCase(id) {
  // Mostly small documents (so changes collide often), sometimes larger ones with more changes.
  const big = int(5) === 0;
  const doc = randText(big ? 40 : int(4) === 0 ? 2 : 14);
  const maxSpecs = big ? 8 : 4;
  const specsA = randSpecs(doc, maxSpecs);
  const specsB = randSpecs(doc, maxSpecs);
  const a = ChangeSet.of(specsA, doc.length);
  const b = ChangeSet.of(specsB, doc.length);
  const docA = apply(a, doc);
  const docB = apply(b, doc);
  // c starts in the document produced by a.
  const specsC = randSpecs(docA, maxSpecs);
  const c = ChangeSet.of(specsC, docA.length);
  const ac = a.compose(c);
  const aAfter = a.map(b); // a rebased over b, b first
  const aBefore = a.map(b, true);
  const bAfter = b.map(a);
  const bBefore = b.map(a, true);
  // Convergence as used by a collaboration server: the earlier change (a) keeps priority.
  const left = apply(bAfter, docA);
  const right = apply(aBefore, docB);
  if (left !== right) throw new Error(`no convergence in case ${id}`);
  const composedLeft = a.compose(bAfter);
  const composedRight = b.compose(aBefore);
  if (apply(composedLeft, doc) !== left || apply(composedRight, doc) !== left) {
    throw new Error(`compose mismatch in case ${id}`);
  }
  return {
    id,
    doc,
    specs_a: specsA,
    specs_b: specsB,
    specs_c: specsC,
    a: json(a),
    b: json(b),
    c: json(c),
    a_desc: a.desc.toJSON(),
    a_len: [a.length, a.newLength, a.empty],
    doc_a: docA,
    doc_b: docB,
    compose_ac: json(ac),
    compose_ac_desc: a.desc.composeDesc(c.desc).toJSON(),
    doc_ac: apply(ac, doc),
    map_a_b_after: json(aAfter),
    map_a_b_before: json(aBefore),
    map_b_a_after: json(bAfter),
    map_b_a_before: json(bBefore),
    map_a_b_after_desc: a.desc.mapDesc(b.desc).toJSON(),
    map_a_b_before_desc: a.desc.mapDesc(b.desc, true).toJSON(),
    compose_a_bmapped: json(composedLeft),
    compose_b_amapped: json(composedRight),
    converged: left,
    invert_a: json(a.invert(asText(doc))),
    map_pos_a: mapPositions(a),
    map_pos_ac: mapPositions(ac),
    selection: selectionCase(randSelection(doc), a),
  };
}

// Several clients each make a change against the same base; the server applies them in
// arrival order, rebasing each over everything accepted before it. Clients receive the
// accepted (rebased) changes and must end up with the server document.
function sequenceCase(id) {
  const doc = randText(12);
  const clients = 2 + int(3);
  const steps = [];
  let serverDoc = doc;
  let accepted = []; // changes in server order (as ChangeSet)
  const base = []; // per step: number of accepted changes the client had seen
  for (let i = 0; i < clients; i++) {
    const seen = int(accepted.length + 1);
    // The client's document is the server document after `seen` accepted changes.
    let clientDoc = doc;
    for (let k = 0; k < seen; k++) clientDoc = apply(accepted[k], clientDoc);
    const specs = randSpecs(clientDoc, 3);
    const change = ChangeSet.of(specs, clientDoc.length);
    let rebased = change;
    for (let k = seen; k < accepted.length; k++) rebased = rebased.map(accepted[k]);
    serverDoc = apply(rebased, serverDoc);
    accepted.push(rebased);
    base.push(seen);
    steps.push({ seen, change: json(change), rebased: json(rebased), doc_after: serverDoc });
  }
  let total = ChangeSet.empty(doc.length);
  for (const c of accepted) total = total.compose(c);
  if (apply(total, doc) !== serverDoc) throw new Error(`sequence compose mismatch ${id}`);
  return { id, doc, steps, composed: json(total), final: serverDoc };
}

// Hand-written edge cases: unnormalized JSON, empty changes, shortcuts, surrogate pairs.
const EDGE_JSON = [
  [],
  [0],
  [3],
  [2, 0, 2],
  [[0]],
  [[0, '']],
  [1, [0], 3],
  [1, 0, [0], 3],
  [[0, 'a'], [0, 'b']],
  [2, 3],
  [2, [1, 'x'], [1, 'y'], 1],
  [2, [1], [0, 'q'], 1],
  [2, [0, 'q'], [1], 1],
  [[0, 'a', 'b', '']],
  [[4, '😀', '']],
  [1, [2, '🎉'], 1],
  [[1], [0, 'p'], [1], [0, 'q'], [2]],
  [1, [0, ''], [2, 'u'], [0, ''], 1],
];

// Runs f; null when the library throws or the result splits a surrogate pair (edge inputs
// combine arbitrary positions, and such JSON cannot be read back as Rust strings).
function attempt(f) {
  try {
    const out = f();
    const wellFormed = JSON.stringify(out) === JSON.stringify(JSON.parse(JSON.stringify(out)))
      && out.every((p) => typeof p === 'number' || p.slice(1).every((l) => l.isWellFormed()));
    return wellFormed ? out : null;
  } catch {
    return null;
  }
}

// True for JSON in the canonical form the library itself produces (no empty sections, no
// adjacent unchanged sections, pure insertions or pure deletions). Operations on other inputs
// are only recorded when a shortcut applies (one side is empty), because the library's results
// for unnormalised inputs are not meaningful (for example it can duplicate inserted text).
function canonical(j) {
  let prev = null;
  for (const p of j) {
    const kind = typeof p === 'number' ? 'keep' : p.length === 1 ? 'del' : p[0] === 0 ? 'ins' : 'repl';
    const size = typeof p === 'number' ? p : p[0] + p.slice(1).join('\n').length;
    if (size === 0) return false;
    if (prev && prev === kind && kind !== 'repl') return false;
    prev = kind;
  }
  return true;
}

function edgeCases() {
  const out = [];
  for (const j of EDGE_JSON) {
    const cs = ChangeSet.fromJSON(j);
    const doc = 'vwxyz'.slice(0, cs.length);
    const usable = (k) => (canonical(j) && canonical(k)) || cs.empty || ChangeSet.fromJSON(k).empty;
    const others = EDGE_JSON.filter(usable).map((k) => ChangeSet.fromJSON(k)).filter((o) => o.length === cs.length);
    const followers = EDGE_JSON.filter(usable).map((k) => ChangeSet.fromJSON(k)).filter((o) => o.length === cs.newLength);
    out.push({
      json: j,
      emitted: json(cs),
      lengths: [cs.length, cs.newLength, cs.empty],
      doc,
      applied: apply(cs, doc),
      map_pos: mapPositions(cs),
      // null marks combinations the library itself rejects (unnormalized zero-length input).
      map: others.map((o) => [json(o), attempt(() => json(cs.map(o))), attempt(() => json(cs.map(o, true)))]),
      compose: followers.map((o) => [json(o), attempt(() => json(cs.compose(o)))]),
      invert: json(cs.invert(asText(doc))),
    });
  }
  return out;
}

const INVALID_JSON = [{}, 'x', [[]], ['x'], [[1, 2]], [[0, 'a', 3]], [null], [[0, null]], [true]];
for (const j of INVALID_JSON) {
  let ok = true;
  try {
    ChangeSet.fromJSON(j);
  } catch {
    ok = false;
  }
  if (ok) throw new Error(`expected invalid: ${JSON.stringify(j)}`);
}

const fixtures = {
  generator: 'crates/axiom-ot/fixtures-gen/generate.mjs',
  library: '@codemirror/state@' + JSON.parse(readFileSync(new URL('./node_modules/@codemirror/state/package.json', import.meta.url))).version,
  random: Array.from({ length: CASES }, (_, i) => randomCase(i)),
  sequences: Array.from({ length: Math.ceil(CASES / 4) }, (_, i) => sequenceCase(i)),
  edge: edgeCases(),
  invalid_json: INVALID_JSON,
};

const outPath = process.argv[4] ?? join(dirname(fileURLToPath(import.meta.url)), '..', 'tests', 'fixtures.json');
writeFileSync(outPath, JSON.stringify(fixtures) + '\n');
console.log(`wrote ${fixtures.random.length} random, ${fixtures.sequences.length} sequence and ${fixtures.edge.length} edge cases to ${outPath}`);
