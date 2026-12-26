// Checks web/app/src/util/findingOrder.ts against the cases shared with the Rust module
// (crates/axiom-fields/tests/finding_order_cases.json).
//
// Run from the repository root (Node 22.18+ / 23.6+, which load .ts files directly):
//   node web/app/src/util/findingOrder.check.mjs
import { readFileSync } from 'node:fs';

import { groupFindings } from './findingOrder.ts';

const data = JSON.parse(readFileSync(new URL('../../../../crates/axiom-fields/tests/finding_order_cases.json', import.meta.url), 'utf8'));

let failures = 0;
for (const c of data.cases) {
  const design = { finding_fields: data.finding_fields, finding_ordering: [], finding_grouping: null, ...c.design };
  const users = c.users ?? {};
  const groups = groupFindings(c.findings, design, !!c.manual, (id) => users[id]);
  const got = groups.map((g) => [g.label, g.findings.map((f) => f.id)]);
  if (JSON.stringify(got) !== JSON.stringify(c.expect)) {
    failures += 1;
    console.error(`FAIL ${c.name}\n  got  ${JSON.stringify(got)}\n  want ${JSON.stringify(c.expect)}`);
  }
}

if (failures) {
  console.error(`${failures} case(s) failed`);
  process.exit(1);
}
console.log(`findingOrder.ts: ${data.cases.length} cases ok`);
