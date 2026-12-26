// Every design in tests/parity/corpus and designs/ renders without error messages (S01 acceptance).
// Optionally (AXIOM_TEST_SIDECAR=1) the results are also laid out by the WeasyPrint sidecar.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, describe, test } from 'node:test';
import { globalAssetsDir, launchBrowser, render, repoDir } from './harness.mjs';
import { buildReportData } from './report-data.mjs';

const corpusDir = join(repoDir, 'tests/parity/corpus');
const designsDir = join(repoDir, 'designs');
const SIDECAR = process.env.AXIOM_TEST_SIDECAR ? process.env.PDF_SIDECAR_URL || 'http://127.0.0.1:8090' : null;
const PDF_OUT = process.env.AXIOM_TEST_PDF_DIR || null;

let browser;
let workDir;

function filesUnder(dir, prefix) {
  const out = {};
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) out[`${prefix}/${name}`] = readFileSync(join(dir, name));
  return out;
}

/** Render cases: {name, design, source, resources} from the corpus archives and designs/. */
function collectCases() {
  const cases = [];
  for (const archive of readdirSync(corpusDir).filter((f) => f.endsWith('.tar.gz'))) {
    const dir = join(workDir, archive.replace(/\.tar\.gz$/, ''));
    mkdirSync(dir, { recursive: true });
    execFileSync('tar', ['-xzf', join(corpusDir, archive), '-C', dir]);
    for (const file of readdirSync(dir).filter((f) => f.endsWith('.json'))) {
      const doc = JSON.parse(readFileSync(join(dir, file), 'utf8'));
      const format = String(doc.format ?? '');
      if (format.startsWith('projecttypes/')) {
        cases.push({
          name: `${archive}: design ${doc.name}`,
          design: doc,
          source: doc.report_preview_data ?? {},
          resources: filesUnder(join(dir, `${doc.id}-assets`), '/assets/name'),
        });
      } else if (format.startsWith('projects/')) {
        const design = doc.project_type;
        cases.push({
          name: `${archive}: project ${doc.name}`,
          design,
          source: { report: doc.report_data, findings: doc.findings, pentesters: doc.members ?? doc.pentesters },
          resources: {
            ...filesUnder(join(dir, `${design.id}-assets`), '/assets/name'),
            ...filesUnder(join(dir, `${doc.id}-images`), '/images/name'),
            ...filesUnder(join(dir, `${doc.id}-files`), '/files/name'),
          },
          language: doc.language,
        });
      }
    }
  }
  for (const name of readdirSync(designsDir)) {
    const dir = join(designsDir, name);
    if (!existsSync(join(dir, 'design.json'))) continue;
    const design = JSON.parse(readFileSync(join(dir, 'design.json'), 'utf8'));
    design.report_template = readFileSync(join(dir, 'template.html'), 'utf8');
    design.report_styles = readFileSync(join(dir, 'styles.css'), 'utf8');
    cases.push({
      name: `designs/${name}`,
      design,
      source: design.report_preview_data ?? {},
      resources: filesUnder(join(dir, 'assets'), '/assets/name'),
    });
  }
  return cases;
}

before(async () => {
  browser = await launchBrowser();
  workDir = mkdtempSync(join(tmpdir(), 'axiom-render-corpus-'));
});
after(async () => {
  await browser?.close();
  if (workDir) rmSync(workDir, { recursive: true, force: true });
});

async function toPdf(result, resources) {
  const all = {};
  for (const [path, buf] of Object.entries(resources)) all[path] = buf.toString('base64');
  for (const name of readdirSync(globalAssetsDir)) {
    if (name.endsWith('.css')) all[`/assets/global/${name}`] = readFileSync(join(globalAssetsDir, name)).toString('base64');
  }
  const response = await fetch(`${SIDECAR.replace(/\/$/, '')}/render`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ html: result.html, resources: all, html_meta: result.meta }),
  });
  assert.equal(response.status, 200);
  return response.json();
}

describe('design templates render without errors', () => {
  test('corpus and designs/', async (t) => {
    const cases = collectCases();
    assert.ok(cases.length >= 5, `found ${cases.length} cases`);
    for (const c of cases) {
      await t.test(c.name, async () => {
        const data = buildReportData(c.design, c.source, { language: c.language });
        const result = await render(
          browser,
          { template: c.design.report_template ?? '', styles: c.design.report_styles ?? '', data },
          { resources: c.resources },
        );
        const errs = result.messages.filter((m) => m.level === 'error');
        assert.deepEqual(errs, [], `${c.name}: ${JSON.stringify(errs, null, 2)}`);
        assert.equal(result.status, 'ok');
        assert.ok(/<body[^>]*>[\s\S]*\S[\s\S]*<\/body>/.test(result.html), 'body has content');
        const warns = result.messages.filter((m) => m.level === 'warning');
        if (warns.length) t.diagnostic(`${c.name} warnings: ${JSON.stringify(warns)}`);
        if (SIDECAR) {
          const pdf = await toPdf(result, c.resources);
          assert.ok(pdf.pdf, `${c.name}: sidecar returned a PDF`);
          const pdfErrors = (pdf.messages ?? []).filter((m) => m.level === 'error');
          assert.deepEqual(pdfErrors, []);
          if (pdf.messages?.length) t.diagnostic(`${c.name} sidecar messages: ${JSON.stringify(pdf.messages)}`);
          if (PDF_OUT) {
            mkdirSync(PDF_OUT, { recursive: true });
            const file = c.name.replace(/[^a-z0-9]+/gi, '_');
            writeFileSync(join(PDF_OUT, `${file}.pdf`), Buffer.from(pdf.pdf, 'base64'));
            writeFileSync(join(PDF_OUT, `${file}.html`), result.html);
          }
        }
      });
    }
  });
});
