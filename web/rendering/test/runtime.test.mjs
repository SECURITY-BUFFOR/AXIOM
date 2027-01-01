// Behaviour of the template runtime (S01), rendered in Chromium through the test host.
import assert from 'node:assert/strict';
import { after, before, describe, test } from 'node:test';
import { errors, launchBrowser, render, renderJob, warnings } from './harness.mjs';

let browser;
before(async () => {
  browser = await launchBrowser();
});
after(async () => {
  await browser?.close();
});

const BASE = '@import "/assets/global/base.css";';

const DATA = {
  report: { title: 'Acme Test', language: 'en', customer: 'acme corp', md: 'Customer **{{ report.customer }}**' },
  finding_groups: [
    {
      label: 'Web',
      findings: [
        { id: 'f-b', title: 'Second', order: 2, cvss: { level: 'medium', score: 5 } },
        { id: 'f-a', title: 'First', order: 1, cvss: { level: 'critical', score: 9.8 } },
      ],
    },
    {
      label: 'Network',
      findings: [
        { id: 'f-c', title: 'Third', order: 3, cvss: { level: 'info', score: null }, severity: { value: 'high', label: 'High' } },
        { id: 'f-d', title: 'Fourth', order: 4, cvss: { level: 'low', score: 2 } },
      ],
    },
  ],
  pentesters: [{ id: 'u1', name: 'Ann Lead', username: 'ann', roles: ['lead'] }],
};

/** Renders and returns the result with the live page for DOM queries (closed by the caller). */
async function renderLive(template, { data = DATA, styles = BASE, language, resources } = {}) {
  return renderJob(browser, { template, styles, data, language }, { resources });
}

async function dom(result, fn, arg) {
  return result.page.evaluate(fn, arg);
}

function text(result) {
  const m = /<body[^>]*>([\s\S]*)<\/body>/.exec(result.html);
  return (m ? m[1] : '').replace(/<[^>]+>/g, '').replace(/\s+/g, ' ').trim();
}

describe('template scope', () => {
  test('findings, groups, levels, stats, pentesters, data', async () => {
    const r = await render(browser, {
      template: `<p id="a">{{ findings.map(f => f.title).join(',') }}</p>
<p id="b">{{ finding_groups.map(g => g.label + ':' + g.findings.length).join(',') }}</p>
<p id="c">{{ findings_critical.length }}/{{ findings_high.map(f => f.id).join() }}/{{ findings_medium.length }}/{{ findings_low.length }}/{{ findings_info.length }}</p>
<p id="d">{{ JSON.stringify(finding_stats) }}</p>
<p id="e">{{ pentesters[0].name }} {{ data.report.title }} {{ report.findings.length }}</p>`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.deepEqual(warnings(r), []);
    assert.match(r.html, /<p id="a">First,Second,Third,Fourth<\/p>/);
    assert.match(r.html, /<p id="b">Web:2,Network:2<\/p>/);
    assert.match(r.html, /<p id="c">1\/f-c\/1\/1\/0<\/p>/);
    assert.ok(
      r.html.includes(
        JSON.stringify({ count_total: 4, count_critical: 1, count_high: 1, count_medium: 1, count_low: 1, count_info: 0 }).replace(
          /"/g,
          '&quot;',
        ),
      ) ||
        r.html.includes(
          JSON.stringify({ count_total: 4, count_critical: 1, count_high: 1, count_medium: 1, count_low: 1, count_info: 0 }),
        ),
    );
    assert.match(r.html, /<p id="e">Ann Lead Acme Test 4<\/p>/);
  });

  test('without finding_groups: one group with an empty label built from findings', async () => {
    const r = await render(browser, {
      template: `<p>{{ finding_groups.length }}|{{ finding_groups[0].label }}|{{ finding_groups[0].findings.map(f => f.title).join() }}</p>`,
      data: { report: {}, findings: [{ title: 'Y', order: 2 }, { title: 'X', order: 1 }] },
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<p>1\|\|X,Y<\/p>/);
  });

  test('helpers: lodash, computed, capitalize, formatDate', async () => {
    const r = await render(browser, {
      template: `<p id="l">{{ lodash([3, 1, 2]).sortBy().join('-') }} {{ lodash.uniq([1, 1, 2]).length }}</p>
<p id="c">{{ computed(() => report.title + '!').value }}</p>
<p id="cap">{{ capitalize('hello world') }}|{{ capitalize('') }}|{{ capitalize(null) }}</p>
<p id="d1">{{ formatDate('2024-03-05') }}</p>
<p id="d2">{{ formatDate('2024-03-05', 'iso') }}|{{ formatDate('2024-03-05T23:30:00Z', 'iso') }}</p>
<p id="d3">{{ formatDate('2024-03-05', 'short', 'de') }}</p>
<p id="d4">{{ formatDate('2024-03-05', { year: 'numeric', month: 'long' }) }}</p>
<p id="d5">{{ formatDate('not a date') }}|{{ formatDate('2024-02-31') }}|{{ formatDate(42) }}</p>
<p id="d6">{{ formatDate('2024-03-05', 'full') }}</p>`,
      data: { report: { title: 'T' } },
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<p id="l">1-2-3 2<\/p>/);
    assert.match(r.html, /<p id="c">T!<\/p>/);
    assert.match(r.html, /<p id="cap">Hello world\|\|<\/p>/);
    assert.match(r.html, /<p id="d1">March 5, 2024<\/p>/);
    assert.match(r.html, /<p id="d2">2024-03-05\|2024-03-05<\/p>/);
    assert.match(r.html, /<p id="d3">05\.03\.24<\/p>/);
    assert.match(r.html, /<p id="d4">March 2024<\/p>/);
    assert.match(r.html, /<p id="d5">not a date\|2024-02-31\|42<\/p>/);
    assert.match(r.html, /<p id="d6">Tuesday, March 5, 2024<\/p>/);
  });

  test('formatDate defaults to the report language', async () => {
    const r = await render(browser, {
      template: `<p>{{ formatDate('2024-03-05') }}</p>`,
      data: { report: { language: 'de' } },
    });
    assert.match(r.html, /<html lang="de"/);
    assert.match(r.html, /<p>5\. März 2024<\/p>/);
  });

  test('cssvar reads custom properties after styles apply and warns for undefined ones', async () => {
    const r = await render(browser, {
      template: `<p id="v">{{ cssvar('--accent') }}|{{ cssvar('accent') }}|{{ cssvar('--missing-var') }}</p>`,
      styles: `${BASE}\n:root { --accent: #123456; }`,
      data: { report: {} },
    });
    assert.match(r.html, /<p id="v">#123456\|#123456\|<\/p>/);
    const w = warnings(r);
    assert.equal(w.length, 1);
    assert.equal(w[0].message, 'Undefined CSS variable');
    assert.match(w[0].details, /--missing-var/);
  });

  test('cssvar sees variables from the imported base styles (language dependent prefixes)', async () => {
    const r = await render(browser, {
      template: `<p>{{ cssvar('--prefix-figure') }}</p>`,
      styles: BASE,
      data: { report: {} },
      language: 'de',
    });
    assert.match(r.html, /<p>"Abbildung "<\/p>/);
    assert.deepEqual(warnings(r), []);
  });
});

describe('template language', () => {
  test('directives, slots, teleport to head; script and style raw text', async () => {
    const r = await render(browser, {
      template: `<teleport to="head"><meta name="axiom-filename" :content="report.title + '.pdf'"><meta name="title" content="Doc"></teleport>
<ul><li v-for="(f, i) in findings" :key="f.id" :class="'n' + i">{{ f.title }}</li></ul>
<template v-if="findings.length > 10">many</template><p v-else-if="findings.length">some</p><p v-else>none</p>
<style>.x { content: "{{ not interpolated }}"; }</style>
<script>window.__templateScript = "{{ raw }}";</script>
<pre>  keep
    indentation {{ report.title }}</pre>`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<li class="n0">First<\/li><li class="n1">Second<\/li>/);
    assert.match(r.html, /<p>some<\/p>/);
    assert.ok(r.html.includes('<style>.x { content: "{{ not interpolated }}"; }</style>'));
    assert.ok(!/<script/i.test(r.html), 'all scripts are removed');
    assert.match(r.html, /<pre>  keep\n    indentation Acme Test<\/pre>/);
    assert.match(r.html, /<head>[\s\S]*<meta name="axiom-filename" content="Acme Test.pdf">[\s\S]*<\/head>/);
    assert.deepEqual(r.meta, { 'axiom-filename': 'Acme Test.pdf', title: 'Doc' });
  });

  test('unknown tags stay plain elements without warnings', async () => {
    const r = await render(browser, {
      template: `<p>Text<footnote>Note {{ report.title }}</footnote><custom-thing a="1">x</custom-thing></p>`,
      data: DATA,
    });
    assert.deepEqual(r.messages, []);
    assert.match(r.html, /<footnote>Note Acme Test<\/footnote><custom-thing a="1">x<\/custom-thing>/);
  });

  test('compile error: error message with a code frame, no output', async () => {
    const r = await render(browser, {
      template: `<h1>Title</h1>\n<p v-if="report.(">broken</p>\n<div>`,
      data: DATA,
    });
    assert.equal(r.status, 'failed');
    const e = errors(r);
    assert.ok(e.length >= 1);
    assert.ok(e.every((m) => m.message === 'Template compilation error'));
    const expr = e.find((m) => m.details.includes('JavaScript expression'));
    assert.ok(expr, JSON.stringify(e));
    assert.match(expr.details, /\n2 {2}\| {2}<p v-if="report\.\(">broken<\/p>\n {3}\| {11}\^{8}/, 'code frame marks the expression');
    assert.equal(expr.location.path, 'report_template');
    assert.equal(expr.location.line, 2);
    assert.equal(expr.location.column, 10);
    assert.equal(e[0], expr, 'errors are sorted by position');
    assert.match(r.html, /<body><\/body>/);
  });

  test('unclosed element is a compile error', async () => {
    const r = await render(browser, { template: `<div><span>never closed</div>`, data: DATA });
    assert.equal(r.status, 'failed');
    assert.equal(errors(r)[0].message, 'Template compilation error');
    assert.match(errors(r)[0].details, /never closed/);
  });

  test('runtime errors become error messages, undefined names warnings with trace', async () => {
    const r = await render(browser, {
      template: `<p>{{ report.nothing.deeper }}</p>`,
      data: DATA,
    });
    const e = errors(r);
    assert.equal(e.length, 1);
    assert.equal(e[0].message, 'Template error');
    assert.match(e[0].details, /deeper/);
    assert.deepEqual(e[0].location, { type: 'design', path: 'report_template' });

    const r2 = await render(browser, { template: `<p>{{ notDefinedAnywhere }}</p>`, data: DATA });
    assert.deepEqual(errors(r2), []);
    const w = warnings(r2);
    assert.equal(w.length, 1);
    assert.match(w[0].message, /notDefinedAnywhere/);
    assert.match(w[0].details, /ReportTemplate/);
  });

  test('images that fail to load are warnings with their URL; served images are fine', async () => {
    const png = Buffer.from(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
      'base64',
    );
    const r = await renderJob(
      browser,
      {
        template: `<img src="/assets/name/logo.png"><img src="/images/name/missing.png"><markdown text="![x](/images/name/also-missing.png)" />`,
        data: DATA,
        styles: BASE,
      },
      { resources: { '/assets/name/logo.png': png } },
    );
    await r.context.close();
    const w = warnings(r).filter((m) => m.message === 'Image could not be loaded');
    assert.deepEqual(w.map((m) => m.details).sort(), ['/images/name/also-missing.png', '/images/name/missing.png']);
    assert.deepEqual(errors(r), []);
  });

  test('an image that failed is a warning, also when the browser says so late', async () => {
    const r = await renderJob(
      browser,
      {
        // The image has failed long before the diagram is drawn.
        template: `<img src="/images/name/missing.png"><img><mermaid-diagram>graph TD; A-->B</mermaid-diagram>`,
        data: DATA,
        styles: BASE,
      },
      {
        before: () => {
          const late = new WeakSet();
          window.addEventListener('error', (event) => {
            const image = event.target;
            if (!(image instanceof HTMLImageElement) || late.has(event)) return;
            event.stopImmediatePropagation();
            const again = new Event('error');
            late.add(again);
            setTimeout(() => image.dispatchEvent(again), 10_000);
          }, true);
        },
      },
    );
    await r.context.close();
    const w = warnings(r).filter((m) => m.message === 'Image could not be loaded');
    assert.deepEqual(w.map((m) => m.details), ['/images/name/missing.png']);
  });

  test('time limit: the render finishes with a timeout error naming what it waited for', async () => {
    const started = Date.now();
    const r = await renderJob(
      browser,
      { template: `<p>before</p><img src="/images/name/stuck.png">`, data: DATA, styles: BASE, timeoutMs: 1500 },
      { hang: ['/images/name/stuck.png'], timeoutMs: 1500 },
    );
    await r.context.close();
    assert.ok(Date.now() - started < 6000);
    assert.equal(r.status, 'timeout');
    const e = errors(r);
    assert.equal(e.length, 1);
    assert.equal(e[0].message, 'Rendering timed out');
    assert.match(e[0].details, /stuck\.png/);
    assert.match(r.html, /<p>before<\/p>/);
  });

  test('second render in the same page is refused', async () => {
    const r = await renderLive(`<p>x</p>`);
    try {
      const outcome = await dom(r, () =>
        window.AxiomRender.render({ template: '<p/>', data: {} }).then(
          () => 'resolved',
          (e) => String(e.message),
        ),
      );
      assert.match(outcome, /already/);
      assert.equal(await dom(r, () => window.AxiomRender.state), 'done');
      assert.equal(await dom(r, () => window.AxiomRender.result.status), 'ok');
      assert.equal(await dom(r, () => window.AxiomRender.protocol), 1);
    } finally {
      await r.context.close();
    }
  });
});

describe('markdown', () => {
  test('prop form: template expressions inside markdown are evaluated, code stays literal', async () => {
    const r = await render(browser, {
      template: `<markdown :text="report.md" /><markdown :text="code" />`.replace(
        ':text="code"',
        `text="Inline \`{{7*7}}\` and {{ 7*7 }}\n\n\`\`\`\n{{7*7}}\n\`\`\`"`,
      ),
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<div class="markdown"><p>Customer <strong>acme corp<\/strong><\/p>/);
    assert.ok(r.html.includes('<code>{{7*7}}</code>'), 'inline code literal');
    assert.ok(r.html.includes('and 49'), 'plain expression evaluated');
    assert.match(r.html, /<pre[^>]*><code[^>]*>\{\{7\*7\}\}\n?<\/code><\/pre>/, 'code block literal');
    assert.ok(!r.html.includes('v-pre'), 'no template attributes left in the output');
  });

  test('body form removes the common indentation and sees v-for variables', async () => {
    const r = await render(browser, {
      template: `<section v-for="(f, idx) in findings.slice(0, 2)" :key="f.id">
    <markdown>
        ## {{ f.title }} ({{ idx }})

            indented code {{ f.title }}

        * item
    </markdown>
  </section>`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.deepEqual(warnings(r), []);
    assert.match(r.html, /<h2>First \(0\)<\/h2>/);
    assert.match(r.html, /<h2>Second \(1\)<\/h2>/);
    assert.match(r.html, /<pre[^>]*><code[^>]*>indented code \{\{ f\.title \}\}/);
    assert.match(r.html, /<ul>\s*<li>item<\/li>\s*<\/ul>/);
  });

  test('slot variables reach markdown; inline prop wraps in span.markdown-inline', async () => {
    const r = await render(browser, {
      template: `<table-of-contents v-slot="{ items }"><markdown inline :text="'Entries: {{ items.length }}'" /></table-of-contents><h1 class="in-toc">A</h1>`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<span class="markdown-inline"><p>Entries: 1<\/p><\/span>/);
  });

  test('mermaid, math, links to #id and footnotes from markdown', async () => {
    const md = ['See [](#sec) and [here](#sec).', '', '```mermaid', 'graph LR', '  A --> B', '```', '', '$$', 'a^2+b^2', '$$', '', 'Note[^1]', '', '[^1]: The note.'].join('\n');
    const r = await renderLive(`<h2 id="sec" class="numbered">Section</h2><markdown :text="report.md" />`, {
      data: { report: { md } },
    });
    try {
      assert.deepEqual(errors(r), []);
      const info = await dom(r, () => ({
        refs: Array.from(document.querySelectorAll('a.ref')).map((a) => [a.className, a.textContent]),
        mermaidSvg: !!document.querySelector('.mermaid-diagram svg'),
        foreign: document.querySelectorAll('foreignObject').length,
        math: !!document.querySelector('.math-display .katex-display'),
        footnote: document.querySelector('footnote')?.textContent,
      }));
      assert.deepEqual(info.refs, [
        ['ref ref-heading ref-heading-level2', 'Section'],
        ['ref ref-heading ref-heading-level2 ref-custom', 'here'],
      ]);
      assert.ok(info.mermaidSvg);
      assert.equal(info.foreign, 0);
      assert.ok(info.math);
      assert.equal(info.footnote?.trim(), 'The note.');
    } finally {
      await r.context.close();
    }
  });

  test('blocks in a paragraph are still there when the HTML is parsed again', async () => {
    const note = ['Claim[^1] goes on.', '', '[^1]: First.', '', '    Second.', '', '    ```', '    a = 1', '    b = 2', '    ```', '', '    * item'].join('\n');
    const r = await renderLive(
      `<markdown :text="report.note" />
<p id="scope">Scope: <markdown inline text="all **hosts**" /> only.</p>
<p id="two">See <b><markdown :text="report.two" /></b> and <markdown inline text="three" />.</p>
<table><tr><td><p id="cell">Cell <markdown inline text="text" /></p></td></tr></table>`,
      { data: { report: { note, two: 'One\n\nTwo' } } },
    );
    try {
      assert.deepEqual(r.messages, []);
      // This is what the layout engine of the PDF does.
      const read = await dom(
        r,
        (html) => {
          const doc = new DOMParser().parseFromString(html, 'text/html');
          const footnote = doc.querySelector('footnote');
          const words = (el) => el.textContent.replace(/\s+/g, ' ').trim();
          return {
            footnote: words(footnote),
            code: footnote.querySelector('pre')?.textContent,
            around: words(footnote.closest('.markdown > p')),
            ids: ['scope', 'two', 'cell'].map((id) => words(doc.getElementById(id))),
            paragraphs: doc.querySelectorAll('p').length,
            live: document.querySelectorAll('p').length,
            shown: document.querySelector('footnote pre').getClientRects().length,
          };
        },
        r.html,
      );
      assert.equal(read.footnote, 'First.Second.a = 1 b = 2item');
      assert.equal(read.code, 'a = 1\nb = 2');
      assert.match(read.around, /^Claim.* goes on\.$/);
      assert.deepEqual(read.ids, ['Scope: all hosts only.', 'See One Two and three.', 'Cell text']);
      assert.equal(read.paragraphs, read.live);
      assert.equal(read.shown, 1, 'the page itself, which Chromium can print, still shows the blocks');
    } finally {
      await r.context.close();
    }
  });

  test('an expression that fails: the text is shown as it is and the message names the finding', async () => {
    const data = {
      report: { summary: 'Ours: {{ self.__init__ }}{{ nothing.here }}', list: ['fine', 'Use List<String> there'] },
      finding_groups: [
        {
          label: '',
          findings: [
            { id: 'f-1', title: 'Fine', order: 1, description: 'In `{{config.items()}}` it is code' },
            { id: 'f-2', title: 'Injection', order: 2, description: 'First.\n\nShows {{config.items()}} to **all**.\n\nLast.' },
            { id: 'f-3', title: 'Parts', order: 3, steps: [{ text: 'a' }, { text: '{{ a.b.c }}' }], hint: '{{ q.r.s }}' },
          ],
        },
      ],
    };
    const r = await render(browser, {
      template: `<section v-for="f in findings" :key="f.id"><markdown :text="f.description" /><markdown v-for="s in f.steps" :text="s.text" /></section>
<markdown :text="report.summary" /><markdown :text="report.list[1]" /><markdown :text="'Hint: ' + findings[2].hint" />
<markdown text="{{ x.y.z }}" /><p>end</p>`,
      data,
    });
    assert.match(r.html, /<p>First\.<\/p>\s*<p>Shows \{\{config\.items\(\)\}\} to <strong>all<\/strong>\.<\/p>\s*<p>Last\.<\/p>/);
    assert.match(r.html, /Ours: \{\{ self\.__init__ \}\}/);
    assert.match(r.html, /<p>end<\/p>/);
    const e = errors(r);
    assert.deepEqual(
      e.map((m) => [m.message, m.location]),
      [
        ['Template expression in a text failed', { type: 'finding', id: 'f-2', name: 'Injection', path: 'description' }],
        ['Template expression in a text failed', { type: 'finding', id: 'f-3', name: 'Parts', path: 'steps[1].text' }],
        ['Template expression in a text failed', { type: 'report', path: 'summary' }],
        ['Markdown compilation error', { type: 'report', path: 'list[1]' }],
        ['Template expression in a text failed', { type: 'finding', id: 'f-3', name: 'Parts', path: 'hint' }],
        ['Template expression in a text failed', { type: 'design', path: 'report_template' }],
      ],
    );
    assert.match(e[0].details, /\{\{config\.items\(\)\}\}/);
    assert.match(e[0].details, /backticks/);
    assert.match(e[3].details, /List<String>/);
    const undefinedName = warnings(r).find((m) => m.message.includes('"config"'));
    assert.deepEqual(undefinedName?.location, { type: 'finding', id: 'f-2', name: 'Injection', path: 'description' });
  });

  test('a note is named by its title, and a failing component inside a text by its text', async () => {
    const r = await render(browser, {
      template: `<markdown v-for="(part, index) in data.document.parts" :key="index" :text="part.text" />`,
      data: {
        document: { parts: [{ title: 'Ideas', text: 'ok' }, { title: 'Payloads', text: 'See <comma-and-join><template #a>{{ a.b.c }}</template></comma-and-join>' }, { title: 'Tags', text: 'The <b :title="a.b.c">word</b>' }] },
      },
    });
    assert.match(errors(r)[1].details, /In the text: The <b :title/);
    assert.deepEqual(
      errors(r).map((m) => m.location),
      [
        { type: 'note', name: 'Payloads', path: 'text' },
        { type: 'note', name: 'Tags', path: 'text' },
      ],
    );
    assert.ok(r.html.includes('{{ a.b.c }}'));
  });

  test('invalid template syntax inside markdown: error, raw HTML shown', async () => {
    const r = await render(browser, { template: `<markdown text="Value {{ report.( }}" />`, data: DATA });
    const e = errors(r);
    assert.equal(e.length, 1);
    assert.equal(e[0].message, 'Markdown compilation error');
    assert.match(e[0].details, /report\.\(/);
    assert.match(r.html, /<div class="markdown"><p>Value \{\{ report\.\( \}\}<\/p>/);
  });
});

describe('components', () => {
  test('pagebreak', async () => {
    const r = await render(browser, { template: `<p>a</p><pagebreak /><p>b</p>`, data: DATA });
    assert.match(r.html, /<div class="pagebreak" style="break-after: page;"><\/div>/);
  });

  test('table of contents: in-toc headings, generated ids, data-toc-title, own headings skipped', async () => {
    const r = await renderLive(`<table-of-contents v-slot="items">
  <h1 class="in-toc">Contents</h1>
  <ol id="toc"><li v-for="item in items" :data-level="item.level" :data-number="item.number"><a :href="item.href">{{ item.title }}</a>|{{ item.id }}|{{ item.attrs.class }}</li></ol>
  <p id="count">{{ items.items.length }}</p>
</table-of-contents>
<h1 class="in-toc numbered">Intro<footnote>fn text</footnote></h1>
<h2 class="in-toc numbered" id="custom-id">Scope</h2>
<h2>Not listed</h2>
<h3 class="in-toc" data-toc-title="Short title">A very long heading</h3>
<h1 class="in-toc numbered">Findings</h1>
<h2 v-for="f in findings.slice(0, 2)" class="in-toc numbered" :data-toc-title="f.order + '. ' + f.title">{{ f.title }}</h2>
<div class="appendix"><h1 class="in-toc numbered">Tools</h1></div>`);
    try {
      assert.deepEqual(errors(r), []);
      const items = await dom(r, () =>
        Array.from(document.querySelectorAll('#toc li')).map((li) => ({
          text: li.textContent,
          level: li.dataset.level,
          number: li.dataset.number,
          href: li.querySelector('a').getAttribute('href'),
        })),
      );
      assert.deepEqual(
        items.map((i) => i.text),
        [
          'Intro|toc-1|in-toc numbered',
          'Scope|custom-id|in-toc numbered',
          'Short title|toc-2|in-toc',
          'Findings|toc-3|in-toc numbered',
          '1. First|toc-4|in-toc numbered',
          '2. Second|toc-5|in-toc numbered',
          'Tools|toc-6|in-toc numbered',
        ],
      );
      assert.deepEqual(
        items.map((i) => i.level),
        ['1', '2', '3', '1', '2', '2', '1'],
      );
      assert.deepEqual(
        items.map((i) => i.number),
        ['1', '1.1', undefined, '2', '2.1', '2.2', 'A'],
      );
      assert.equal(items[0].href, '#toc-1');
      const ids = await dom(r, () => Array.from(document.querySelectorAll('h1, h2, h3')).map((h) => h.id));
      assert.deepEqual(ids, ['', 'toc-1', 'custom-id', '', 'toc-2', 'toc-3', 'toc-4', 'toc-5', 'toc-6']);
      assert.equal(await dom(r, () => document.getElementById('count').textContent), '7');
    } finally {
      await r.context.close();
    }
  });

  test('attributes on a list component stay on a wrapper element; its own headings are skipped', async () => {
    const r = await renderLive(`<table-of-contents id="toc" class="contents" v-slot="items">
  <h1 class="in-toc">Contents</h1>
  <ul><li v-for="item in items">{{ item.title }}</li></ul>
</table-of-contents>
<h1 class="in-toc">Intro</h1>
<list-of-figures v-slot="figs"><p id="figs">{{ figs.length }}</p></list-of-figures>`);
    try {
      assert.deepEqual(errors(r), []);
      const toc = await dom(r, () => {
        const el = document.getElementById('toc');
        return {
          tag: el.tagName,
          cls: el.className,
          items: Array.from(el.querySelectorAll('li')).map((li) => li.textContent),
          heading: !!el.querySelector('h1'),
        };
      });
      assert.deepEqual(toc, { tag: 'DIV', cls: 'contents', items: ['Intro'], heading: true });
      // Without attributes no wrapper is added.
      assert.equal(await dom(r, () => document.getElementById('figs').parentElement.tagName), 'BODY');
    } finally {
      await r.context.close();
    }
  });

  test('a heading that is an appendix itself counts as the base styles count it', async () => {
    const r = await renderLive(`<table-of-contents v-slot="items"><p id="n">{{ items.map(i => i.number).join(' ') }}</p></table-of-contents>
<h1 class="in-toc numbered">One</h1>
<h1 id="own" class="in-toc numbered appendix">Two</h1>
<div class="appendix"><h1 class="in-toc numbered">Tools</h1></div>
<ref to="own" />`);
    try {
      assert.equal(await dom(r, () => document.getElementById('n').textContent), '1 2 A');
      assert.equal(await dom(r, () => document.querySelector('a.ref').className), 'ref ref-heading ref-heading-level1');
    } finally {
      await r.context.close();
    }
  });

  test('a reference to a larger element prints its heading or the id, not all of its text', async () => {
    const long = 'Many words of a finding. '.repeat(20);
    const r = await renderLive(`<section id="finding"><div><h2>SQL injection</h2></div><p>${long}</p></section><div id="block">${long}</div>
<p id="refs"><ref to="finding" /><ref to="block" /></p>`);
    try {
      const refs = await dom(r, () => Array.from(document.querySelectorAll('#refs a'), (a) => a.textContent));
      assert.deepEqual(refs, ['SQL injection', 'block']);
      assert.equal(warnings(r).length, 2);
    } finally {
      await r.context.close();
    }
  });

  test('list of figures and list of tables', async () => {
    const r = await renderLive(`<list-of-figures v-slot="figs"><ul id="lof"><li v-for="f in figs">{{ f.number }}:{{ f.title }}:{{ f.href }}:{{ f.level }}</li></ul></list-of-figures>
<list-of-tables v-slot="{ items }"><ul id="lot"><li v-for="t in items">{{ t.number }}:{{ t.title }}:{{ t.href }}</li></ul>
  <table><caption>Inside the list</caption><tr><td>skip</td></tr></table></list-of-tables>
<figure><img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"><figcaption>First <b>figure</b></figcaption></figure>
<figure><img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"></figure>
<markdown text="![Diagram from markdown](data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7)" />
<figure id="fig-x" data-toc-title="Custom"><figcaption>Ignored caption</figcaption></figure>
<table id="tab-a"><caption>Results</caption><tr><td>1</td></tr></table>
<table><tr><td>no caption</td></tr></table>
<markdown :text="'| a |\\n|---|\\n| 1 |\\n\\nTable: From markdown'" />`);
    try {
      assert.deepEqual(errors(r), []);
      const lists = await dom(r, () => ({
        lof: Array.from(document.querySelectorAll('#lof li')).map((li) => li.textContent),
        lot: Array.from(document.querySelectorAll('#lot li')).map((li) => li.textContent),
      }));
      assert.deepEqual(lists.lof, ['1:First figure:#figure-1:1', '2:Diagram from markdown:#figure-2:1', '3:Custom:#fig-x:1']);
      assert.deepEqual(lists.lot, ['2:Results:#tab-a', '3:From markdown:#table-1']);
      assert.deepEqual(r.messages, []);
    } finally {
      await r.context.close();
    }
  });

  test('ref: classes per target type, titles, custom body, invalid references', async () => {
    const r = await renderLive(`<h1 id="h-plain">Plain heading</h1>
<h2 id="h-num" class="numbered" data-toc-title="Short">Numbered heading</h2>
<div class="appendix"><h3 id="h-app" class="numbered">Appendix heading</h3><h2 id="h-app-plain">Appendix plain</h2></div>
<figure id="fig"><img id="figimg" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"><figcaption id="figcap">Network <i>map</i></figcaption></figure>
<table id="tab"><caption id="tabcap">Hosts</caption><tr><td>x</td></tr></table>
<p id="para">Paragraph</p>
<div id="refs">
<ref to="h-plain" /><ref to="h-num" /><ref to="h-app" /><ref to="h-app-plain" />
<ref to="fig" /><ref to="figcap" /><ref to="figimg" /><ref to="tab" /><ref to="tabcap" />
<ref to="fig">see this</ref><ref to="para">custom body</ref>
<ref to="para" /><ref to="does-not-exist" />
</div>`);
    try {
      const refs = await dom(r, () =>
        Array.from(document.querySelectorAll('#refs a')).map((a) => [a.getAttribute('href'), a.className, a.innerHTML]),
      );
      assert.deepEqual(refs, [
        ['#h-plain', 'ref ref-heading', '<span class="ref-title">Plain heading</span>'],
        ['#h-num', 'ref ref-heading ref-heading-level2', '<span class="ref-title">Short</span>'],
        ['#h-app', 'ref ref-heading ref-appendix ref-appendix-level3', '<span class="ref-title">Appendix heading</span>'],
        ['#h-app-plain', 'ref ref-heading ref-appendix', '<span class="ref-title">Appendix plain</span>'],
        ['#fig', 'ref ref-figure', '<span class="ref-title">Network map</span>'],
        ['#figcap', 'ref ref-figure', '<span class="ref-title">Network map</span>'],
        ['#figimg', 'ref ref-figure', '<span class="ref-title">Network map</span>'],
        ['#tab', 'ref ref-table', '<span class="ref-title">Hosts</span>'],
        ['#tabcap', 'ref ref-table', '<span class="ref-title">Hosts</span>'],
        ['#fig', 'ref ref-figure ref-custom', '<span class="ref-title">see this</span>'],
        ['#para', 'ref ref-custom', '<span class="ref-title">custom body</span>'],
        ['#para', 'ref', '<span class="ref-title">Paragraph</span>'],
        ['#does-not-exist', 'ref', '<span class="ref-title"></span>'],
      ]);
      const w = warnings(r);
      assert.equal(w.length, 2);
      assert.ok(w.every((m) => m.message === 'Invalid reference'));
      assert.match(w[0].details, /para/);
      assert.match(w[1].details, /does-not-exist/);
    } finally {
      await r.context.close();
    }
  });

  test('comma-and-join', async () => {
    const r = await render(browser, {
      template: `<p id="none"><comma-and-join><template #a v-if="false">A</template></comma-and-join></p>
<p id="one"><comma-and-join><template #a>A</template><template #b><span v-if="false">B</span></template></comma-and-join></p>
<p id="two"><comma-and-join><template #a v-if="true">A</template><template #b>B</template></comma-and-join></p>
<p id="three"><comma-and-join><template #x v-if="findings.length">{{ findings[0].title }}</template><template #y>Y</template><template #z><b>Z</b></template></comma-and-join></p>
<p id="custom"><comma-and-join comma="; " and=" & "><template #a>1</template><template #b>2</template><template #c>3</template><template #d>4</template></comma-and-join></p>`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<p id="none"><\/p>/);
    assert.match(r.html, /<p id="one">A<\/p>/);
    assert.match(r.html, /<p id="two">A and B<\/p>/);
    assert.match(r.html, /<p id="three">First, Y and <b>Z<\/b><\/p>/);
    assert.match(r.html, /<p id="custom">1; 2; 3 &amp; 4<\/p>/);
  });

  test('chart: PNG image of the physical size; layout 50 px per cm (or chart-width/height px), drawn at 3x', async () => {
    const r = await renderLive(`<chart :config="{ type: 'bar', data: { labels: ['a', 'b'], datasets: [{ data: [1, 2] }] } }" />
<chart :width="9" :height="6" :chart-width="300" :chart-height="200" :config="{ type: 'doughnut', data: { labels: ['x'], datasets: [{ data: [1] }] }, options: { plugins: { legend: { position: 'right', labels: { generateLabels: (c) => [] } } } } }" />
<chart :config="null" />`);
    try {
      const imgs = await dom(r, () =>
        Array.from(document.querySelectorAll('img.chart')).map((img) => ({
          style: img.getAttribute('style'),
          w: img.naturalWidth,
          h: img.naturalHeight,
          png: img.src.startsWith('data:image/png;base64,'),
        })),
      );
      assert.equal(imgs.length, 2);
      assert.deepEqual(imgs[0], { style: 'width: 15cm; height: 10cm;', w: 2250, h: 1500, png: true });
      assert.deepEqual(imgs[1], { style: 'width: 9cm; height: 6cm;', w: 900, h: 600, png: true });
      const w = warnings(r);
      assert.equal(w.length, 1);
      assert.equal(w[0].message, 'Chart could not be rendered');
      assert.deepEqual(errors(r), []);
    } finally {
      await r.context.close();
    }
  });

  test('a chart that is too large is named with its size', async () => {
    const r = await render(browser, {
      template: `<chart :chart-width="8000" :chart-height="6000" :config="{ type: 'bar', data: { labels: ['a'], datasets: [{ data: [1] }] } }" />`,
      data: DATA,
    });
    assert.ok(!r.html.includes('data:,'));
    const w = warnings(r);
    assert.deepEqual(
      w.map((m) => m.message),
      ['Chart could not be rendered'],
    );
    assert.match(w[0].details, /8000 x 6000/);
  });

  test('mermaid: inline SVG with SVG text labels, no foreignObject, for many diagram types', async () => {
    const diagrams = {
      flow: 'graph TD\n  A[Start node] -->|label| B{Decision}\n  B --> C[End<br>two lines]',
      sequence: 'sequenceDiagram\n  Alice->>Bob: Hello\n  Note right of Bob: thinks\n  Bob-->>Alice: Hi',
      klass: 'classDiagram\n  class Animal {\n    +String name\n    +eat()\n  }\n  Animal <|-- Dog',
      state: 'stateDiagram-v2\n  [*] --> Idle\n  Idle --> Busy: start\n  Busy --> [*]',
      er: 'erDiagram\n  CUSTOMER ||--o{ ORDER : places',
      gantt: 'gantt\n  title Plan\n  dateFormat YYYY-MM-DD\n  section Test\n  Recon :a1, 2024-01-01, 3d\n  Exploit :after a1, 2d',
      pie: 'pie title Findings\n  "High" : 2\n  "Low" : 5',
      mindmap: 'mindmap\n  root((Scope))\n    Web\n    Network',
      journey: 'journey\n  title Day\n  section Work\n    Test: 5: Me',
      timeline: 'timeline\n  title Project\n  2024 : Kickoff\n  2025 : Report',
    };
    const template = Object.entries(diagrams)
      .map(([k, v]) => `<div id="d-${k}"><mermaid-diagram :text="${JSON.stringify(v).replace(/"/g, '&quot;')}" /></div>`)
      .join('\n');
    const r = await renderLive(`${template}
<div id="d-body"><mermaid-diagram>
    graph LR
      X --> Y
</mermaid-diagram></div>
<div id="d-bad"><mermaid-diagram text="graph TD; A--" /></div>`);
    try {
      const info = await dom(r, () =>
        Array.from(document.querySelectorAll('[id^="d-"]')).map((d) => ({
          id: d.id,
          wrapper: d.firstElementChild?.className,
          svg: !!d.querySelector('.mermaid-diagram > svg'),
          foreign: d.querySelectorAll('foreignObject').length,
          texts: d.querySelectorAll('svg text').length,
        })),
      );
      for (const d of info) {
        assert.equal(d.wrapper, 'mermaid-diagram', d.id);
        assert.equal(d.foreign, 0, `${d.id} has no foreignObject`);
        if (d.id === 'd-bad') {
          assert.equal(d.svg, false);
        } else {
          assert.ok(d.svg, `${d.id} rendered`);
          assert.ok(d.texts > 0, `${d.id} has SVG text`);
        }
      }
      const w = warnings(r);
      assert.equal(w.length, 1, JSON.stringify(w));
      assert.equal(w[0].message, 'Mermaid diagram could not be rendered');
      assert.deepEqual(errors(r), []);
      assert.ok(!r.html.includes('<foreignObject'));
      assert.ok(!/text-anchor\s*:/.test(r.html), 'text-anchor only as SVG attribute');
      const texts = await dom(r, () => document.querySelector('#d-flow svg').textContent);
      assert.match(texts, /Start node/);
      assert.match(texts, /Decision/);
    } finally {
      await r.context.close();
    }
  });

  test('qrcode: PNG image; errors are warnings', async () => {
    const r = await renderLive(`<qrcode :value="report.title" /><qrcode value="x" :options="{ width: 300, margin: 1 }" /><qrcode :value="'x'.repeat(10000)" />`);
    try {
      const imgs = await dom(r, () => Array.from(document.querySelectorAll('img.qrcode')).map((i) => [i.src.slice(0, 22), i.naturalWidth]));
      assert.equal(imgs.length, 2);
      assert.equal(imgs[0][0], 'data:image/png;base64,');
      assert.equal(imgs[1][1], 300);
      assert.equal(warnings(r).length, 1);
      assert.equal(warnings(r)[0].message, 'QR code could not be rendered');
    } finally {
      await r.context.close();
    }
  });

  test('math-latex: display and inline, body form, KaTeX styles added', async () => {
    const r = await render(browser, {
      template: `<math-latex text="\\frac{a}{b}" /><p>inline <math-latex :display-mode="false" text="x^2" /></p>
<math-latex display-mode="false">
  \\sqrt{ {{ 2 }} }
</math-latex>
<math-latex text="\\frac{" />`,
      data: DATA,
    });
    assert.deepEqual(errors(r), []);
    assert.match(r.html, /<div class="math-display"><span class="katex-display"><span class="katex">/);
    assert.match(r.html, /<p>inline <span class="math-inline"><span class="katex">/);
    assert.match(r.html, /<annotation encoding="application\/x-tex">\\sqrt\{ \{\{ 2 \}\} \}<\/annotation>/);
    assert.match(r.html, /class="katex-error"/);
    assert.match(r.html, /<style id="axiom-katex-styles">@font-face/);
    assert.ok(r.html.indexOf('axiom-katex-styles') < r.html.indexOf('axiom-report-styles'));
  });

  test('no KaTeX styles without math', async () => {
    const r = await render(browser, { template: `<p>plain</p>`, data: DATA });
    assert.ok(!r.html.includes('axiom-katex-styles'));
    assert.equal(r.status, 'ok');
    assert.equal(text(r), 'plain');
  });
});
