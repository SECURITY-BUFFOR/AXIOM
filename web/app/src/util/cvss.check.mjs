// Checks web/app/src/util/cvss.ts against the vectors shared with the Rust crate
// (crates/axiom-cvss/tests/vectors.json).
//
// Run from the repository root (Node 22.18+ / 23.6+, which load .ts files directly):
//   node web/app/src/util/cvss.check.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import { LEVELS, LEVEL_NUMBERS, finalScoreOf, vectorVersion, assessVector, findingRisk, vectorIsValid, vectorFitsField, ratingForScore } from './cvss.ts';

const data = JSON.parse(readFileSync(new URL('../../../../crates/axiom-cvss/tests/vectors.json', import.meta.url), 'utf8'));

let failures = 0;
const fail = (msg) => {
  failures += 1;
  console.error(`FAIL ${msg}`);
};

for (const c of data.vectors) {
  const r = assessVector(c.vector);
  const got = [r.version, r.base, r.temporal, r.environmental, r.final, r.score, r.level];
  const want = [c.version, c.base, c.temporal, c.environmental, c.final, c.final, c.level];
  if (JSON.stringify(got) !== JSON.stringify(want)) fail(`${c.vector}\n  got  ${JSON.stringify(got)}\n  want ${JSON.stringify(want)}`);
  if (r.level_number !== LEVEL_NUMBERS[r.level]) fail(`${c.vector}: level_number ${r.level_number}`);
  if (!vectorIsValid(c.vector)) fail(`${c.vector} should be valid`);
}

for (const v of [...data.invalid, ...data.no_score]) {
  const r = assessVector(v);
  if (vectorIsValid(v) || r.version !== null || r.final !== null || r.level !== 'info' || r.level_number !== 1) fail(`${JSON.stringify(v)} should give no score`);
}

const counts = {};
for (const c of data.vectors) counts[c.version] = (counts[c.version] ?? 0) + 1;
for (const v of ['CVSS:2.0', 'CVSS:3.0', 'CVSS:3.1', 'CVSS:4.0']) assert.ok(counts[v] >= 30, `${v}: only ${counts[v]} vectors`);

// Required example and helpers used by the app.
assert.equal(finalScoreOf('CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H'), 9.9);
assert.equal(finalScoreOf('n/a'), null);
assert.equal(vectorVersion('(AV:N/AC:L/Au:N/C:P/I:P/A:P)'), 'CVSS:2.0');
assert.equal(vectorFitsField('n/a', 'CVSS:4.0'), true);
assert.equal(vectorFitsField('CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H', 'CVSS:4.0'), false);
assert.deepEqual(LEVELS, ['critical', 'high', 'medium', 'low', 'info']);
assert.deepEqual([9, 8.9, 7, 6.9, 4, 3.9, 0.1, 0, null].map(ratingForScore), ['critical', 'high', 'high', 'medium', 'medium', 'low', 'low', 'info', 'info']);
assert.deepEqual(findingRisk({ cvss: 'CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H' }), { score: 9.9, level: 'critical' });
assert.deepEqual(findingRisk({ cvss: 'CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H', severity: 'low' }), { score: 9.9, level: 'low' });
assert.deepEqual(findingRisk({ cvss: 'n/a', severity: null }), { score: null, level: 'info' });
assert.deepEqual(findingRisk({}), { score: null, level: 'info' });

if (failures) {
  console.error(`${failures} failure(s)`);
  process.exit(1);
}
console.log(`cvss.ts: ${data.vectors.length} vectors and ${data.invalid.length + data.no_score.length} invalid/empty inputs OK (${JSON.stringify(counts)})`);
