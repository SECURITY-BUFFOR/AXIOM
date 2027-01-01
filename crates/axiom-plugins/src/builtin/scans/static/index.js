const pluginId = location.pathname.split('/')[3];
const projectId = new URLSearchParams(location.search).get('projectId');
const api = `/api/plugins/${pluginId}/api`;
const csrf = () => document.cookie.split('; ').find((c) => c.startsWith('csrftoken='))?.split('=')[1] ?? '';

const $ = (id) => document.getElementById(id);
const LEVELS = { critical: 'Critical', high: 'High', medium: 'Medium', low: 'Low', info: 'Info' };

/** Files chosen for the next analysis, and what the server said about each. */
let chosen = [];
let fileReport = new Map();
/** Findings of the last analysis; `selected` follows the checkboxes. */
let findings = [];
let busy = false;

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === 'class') node.className = v;
    else if (k === 'text') node.textContent = v;
    else if (k.startsWith('on')) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v);
  }
  for (const c of children) if (c != null) node.append(c);
  return node;
}

function setStatus(node, text, kind) {
  node.className = `ax-status${kind ? ` is-${kind}` : ''}`;
  node.textContent = text;
}

function size(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function plural(n, one, many = `${one}s`) {
  return `${n} ${n === 1 ? one : many}`;
}

/** Error text from the body of an API answer. */
function errorText(res, body) {
  if (body?.detail) return body.detail;
  const first = body && Object.values(body).flat().find((v) => typeof v === 'string');
  return first || `The request failed (${res.status}).`;
}

// ---- step 1: files ----

function renderFiles() {
  const list = $('files');
  list.replaceChildren(
    ...chosen.map((f, i) => {
      const report = fileReport.get(f);
      let info = size(f.size);
      let kind = '';
      if (report?.error) {
        info = report.error;
        kind = 'is-error';
      } else if (report) {
        info = `${report.tool_label}: ${plural(report.issues, 'issue')} from ${plural(report.results, 'result')}`;
        kind = 'is-ok';
      }
      return el(
        'li',
        {},
        el('span', { class: 'name', text: f.name }),
        el('span', { class: `info ${kind}`, text: info }),
        el('button', {
          type: 'button',
          class: 'remove',
          'aria-label': `Remove ${f.name}`,
          title: 'Remove',
          text: '×',
          onclick: () => {
            chosen.splice(i, 1);
            renderFiles();
          },
        }),
      );
    }),
  );
  $('analyse').disabled = busy || chosen.length === 0;
  $('clear').classList.toggle('hidden', chosen.length === 0 && findings.length === 0);
}

function addFiles(list) {
  for (const f of list) {
    if (!chosen.some((c) => c.name === f.name && c.size === f.size && c.lastModified === f.lastModified)) chosen.push(f);
  }
  setStatus($('status'), '');
  renderFiles();
}

async function analyse() {
  busy = true;
  renderFiles();
  setStatus($('status'), `Reading ${plural(chosen.length, 'file')}…`);
  setStatus($('result'), '');
  const form = new FormData();
  for (const f of chosen) form.append('file', f, f.name);
  try {
    const res = await fetch(`${api}/projects/${encodeURIComponent(projectId)}/preview`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'X-CSRFToken': csrf() },
      body: form,
    });
    const body = await res.json().catch(() => null);
    fileReport = new Map();
    (body?.files ?? []).forEach((r, i) => chosen[i] && fileReport.set(chosen[i], r));
    if (!res.ok) throw new Error(body?.detail || `The files could not be read (${res.status}).`);
    findings = body.findings;
    renderReview(body.warnings ?? []);
    const failed = body.files.filter((f) => f.error).length;
    setStatus(
      $('status'),
      failed
        ? `${plural(failed, 'file')} could not be read; the others are shown below.`
        : `Found ${plural(findings.length, 'issue')} in ${plural(body.files.length, 'file')}.`,
      failed ? 'error' : 'ok',
    );
  } catch (e) {
    setStatus($('status'), e.message, 'error');
  } finally {
    busy = false;
    renderFiles();
    updateCount();
  }
}

function clearAll() {
  chosen = [];
  fileReport = new Map();
  findings = [];
  $('file').value = '';
  $('review').classList.add('hidden');
  setStatus($('status'), '');
  setStatus($('result'), '');
  renderFiles();
}

// ---- step 2: review ----

function row(f) {
  const box = el('input', { type: 'checkbox', 'aria-label': `Import ${f.title}` });
  box.checked = f.selected;
  const tr = el('tr');
  box.addEventListener('change', () => {
    f.selected = box.checked;
    tr.classList.toggle('is-off', !f.selected);
    updateCount();
  });
  tr.classList.toggle('is-off', !f.selected);

  const title = el('div', { class: 'title', text: f.title || f.scanner_title });
  if (f.template) {
    title.append(
      el('span', {
        class: 'chip template',
        text: f.template.matched_by === 'tag' ? 'template (tag)' : 'template (title)',
        title: f.template.tag ? `Template found by the tag ${f.template.tag}` : 'Template with the same title',
      }),
    );
  }
  const meta = [];
  if (f.template && f.scanner_title !== f.title) meta.push(`Scanner: ${f.scanner_title}`);
  if (!f.template) meta.push(`No matching template (template tag: ${f.suggested_tag})`);
  if (f.level !== f.scanner_level) meta.push(`scanner rated it ${LEVELS[f.scanner_level] ?? f.scanner_level}`);
  const parts = f.affected_components;
  const details = el(
    'details',
    {},
    el('summary', { text: plural(parts.length, 'affected component') }),
    el('ul', {}, ...parts.map((p) => el('li', { text: p }))),
  );
  tr.append(
    el('td', { class: 'pick' }, box),
    el('td', {}, el('span', { class: `sev ${f.level}`, text: LEVELS[f.level] ?? f.level })),
    el('td', {}, title, meta.length ? el('div', { class: 'meta', text: meta.join(' · ') }) : null, parts.length ? details : null),
    el('td', { class: 'col-tool', text: `${toolName(f.tool)} ${f.check_id}` }),
    el('td', { class: 'col-cvss' }, el('div', { class: 'cvss', text: f.cvss ?? '—' })),
  );
  return tr;
}

const TOOLS = { nessus: 'Nessus', nmap: 'Nmap', burp: 'Burp', zap: 'ZAP' };
const toolName = (t) => TOOLS[t] ?? t;

function renderReview(warnings) {
  $('review').classList.remove('hidden');
  const w = $('warnings');
  w.replaceChildren(...warnings.map((t) => el('li', { text: t })));
  w.classList.toggle('hidden', warnings.length === 0);
  $('rows').replaceChildren(...findings.map(row));
  $('empty').classList.toggle('hidden', findings.length > 0);
  $('table-wrap').classList.toggle('hidden', findings.length === 0);
  updateCount();
}

function updateCount() {
  const n = findings.filter((f) => f.selected).length;
  const button = $('import');
  button.textContent = n ? `Import ${plural(n, 'finding')}` : 'Import';
  button.disabled = busy || n === 0;
  const all = $('toggle-all');
  all.checked = n > 0 && n === findings.length;
  all.indeterminate = n > 0 && n < findings.length;
}

function selectWhere(test) {
  findings.forEach((f) => (f.selected = test(f)));
  $('rows').replaceChildren(...findings.map(row));
  updateCount();
}

async function importSelected() {
  const selected = findings.filter((f) => f.selected);
  if (!selected.length) return;
  busy = true;
  updateCount();
  setStatus($('result'), `Creating ${plural(selected.length, 'finding')}…`);
  try {
    const res = await fetch(`${api}/projects/${encodeURIComponent(projectId)}/import`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-CSRFToken': csrf() },
      body: JSON.stringify({ findings: selected.map((f) => ({ template: f.template?.id ?? null, data: f.data })) }),
    });
    const body = await res.json().catch(() => null);
    // The imported findings are no longer offered, so a second click cannot duplicate them.
    // They were created in the order of the list, also when one of them failed.
    const done = new Set(selected.slice(0, body?.created ?? 0));
    if (done.size) {
      findings = findings.filter((f) => !done.has(f));
      renderReview([]);
    }
    if (!res.ok) throw new Error(errorText(res, body));
    const link = el('a', { href: `/projects/${encodeURIComponent(projectId)}/reporting`, target: '_top', text: 'Open the findings' });
    $('result').className = 'ax-status is-ok';
    $('result').replaceChildren(`Created ${plural(body.created, 'finding')}. `, link);
  } catch (e) {
    setStatus($('result'), e.message, 'error');
  } finally {
    busy = false;
    updateCount();
  }
}

// ---- wiring ----

async function loadFormats() {
  try {
    const res = await fetch(`${api}/formats`, { credentials: 'same-origin' });
    if (!res.ok) return;
    const list = await res.json();
    $('formats').textContent = `Supported: ${list.map((f) => `${f.name} ${f.input}`).join(' · ')}`;
  } catch {
    // The list is a hint only.
  }
}

if (!projectId) {
  setStatus($('status'), 'Open this page from a project.', 'error');
} else {
  const drop = $('drop');
  $('file').addEventListener('change', (e) => addFiles(e.target.files));
  drop.addEventListener('dragover', (e) => {
    e.preventDefault();
    drop.classList.add('is-over');
  });
  drop.addEventListener('dragleave', () => drop.classList.remove('is-over'));
  drop.addEventListener('drop', (e) => {
    e.preventDefault();
    drop.classList.remove('is-over');
    addFiles(e.dataTransfer.files);
  });
  $('analyse').addEventListener('click', analyse);
  $('clear').addEventListener('click', clearAll);
  $('import').addEventListener('click', importSelected);
  $('select-all').addEventListener('click', () => selectWhere(() => true));
  $('select-none').addEventListener('click', () => selectWhere(() => false));
  $('select-rated').addEventListener('click', () => selectWhere((f) => f.level !== 'info'));
  $('toggle-all').addEventListener('change', (e) => selectWhere(() => e.target.checked));
  loadFormats();
  renderFiles();
}
