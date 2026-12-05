const pluginId = location.pathname.split('/')[3];
const api = `/api/plugins/${pluginId}/api`;
const $ = (id) => document.getElementById(id);
const csrf = () => document.cookie.split('; ').find((c) => c.startsWith('csrftoken='))?.split('=')[1] ?? '';
let setting = 'PLUGIN_HOOKS_ENDPOINTS';
let readOnly = false;

function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === 'style') e.setAttribute('style', v);
    else e[k] = v;
  }
  e.append(...children);
  return e;
}

function setStatus(node, text, kind) {
  node.className = `ax-status${kind ? ` is-${kind}` : ''}`;
  node.textContent = text;
}

async function request(method, url, body) {
  const res = await fetch(url, {
    method,
    credentials: 'same-origin',
    headers: body === undefined ? { 'X-CSRFToken': csrf() } : { 'Content-Type': 'application/json', 'X-CSRFToken': csrf() },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    const text = data?.detail || (data && Object.values(data).flat().join(' ')) || `Request failed (${res.status})`;
    throw new Error(res.status === 403 ? `${text} Webhooks are managed by superusers in superuser mode.` : text);
  }
  return data;
}

function field(labelText, input) {
  return el('label', { className: 'ax-field' }, el('span', { textContent: labelText }), input);
}

function addRow(ep = { url: '', events: [], secret: '' }) {
  const url = el('input', { type: 'url', placeholder: 'https://example.com/axiom', value: ep.url, required: true, disabled: readOnly });
  const events = el('input', { type: 'text', placeholder: 'project.*, finding.created', value: (ep.events || []).join(', '), disabled: readOnly });
  const secret = el('input', { type: 'password', autocomplete: 'new-password', placeholder: 'optional', value: ep.secret || '', disabled: readOnly });
  const remove = el('button', { type: 'button', className: 'ax-btn', textContent: 'Remove', disabled: readOnly });
  const row = el('div', { className: 'endpoint' }, field('URL', url), field('Events', events), field('Secret', secret), remove);
  row.read = () => ({ url: url.value.trim(), events: events.value.split(',').map((s) => s.trim()).filter(Boolean), secret: secret.value });
  remove.addEventListener('click', () => { row.remove(); showEmpty(); });
  $('endpoints').append(row);
  showEmpty();
}

function showEmpty() {
  $('empty').classList.toggle('hidden', $('endpoints').children.length > 0);
}

async function loadEndpoints() {
  try {
    const data = await request('GET', `${api}/endpoints`);
    setting = data.setting;
    readOnly = data.read_only;
    $('endpoints').replaceChildren();
    for (const ep of data.endpoints) addRow(ep);
    showEmpty();
    const sources = {
      environment: `Set in the environment (${setting}); change it there.`,
      legacy: 'Read from the former setting PLUGIN_WEBHOOKS_WEBHOOKS. Saving here moves the list to the new setting.',
    };
    $('source').textContent = sources[data.source] || '';
    for (const id of ['add', 'save']) $(id).disabled = readOnly;
  } catch (e) {
    setStatus($('status'), e.message, 'error');
    for (const id of ['add', 'save', 'test']) $(id).disabled = true;
  }
}

async function save() {
  const rows = [...$('endpoints').children].map((r) => r.read());
  const bad = rows.find((r) => !/^https?:\/\/\S+$/.test(r.url));
  if (bad) return setStatus($('status'), 'Every endpoint needs an http:// or https:// address.', 'error');
  $('save').disabled = true;
  try {
    await request('PATCH', '/api/v1/utils/configuration/', { [setting]: JSON.stringify(rows) });
    setStatus($('status'), 'Saved. New events go to these endpoints from now on.', 'ok');
    await loadEndpoints();
  } catch (e) {
    setStatus($('status'), e.message, 'error');
  } finally {
    $('save').disabled = readOnly;
  }
}

async function sendTest() {
  $('test').disabled = true;
  try {
    const r = await request('POST', `${api}/test`);
    setStatus($('status'), `Test event sent to ${r.sent} endpoint${r.sent === 1 ? '' : 's'} (saved endpoints only).`, 'ok');
    setTimeout(loadLog, 1500);
  } catch (e) {
    setStatus($('status'), e.message, 'error');
  } finally {
    $('test').disabled = false;
  }
}

async function loadLog() {
  try {
    const list = await request('GET', `${api}/deliveries`);
    const table = $('log');
    table.replaceChildren();
    $('log-empty').classList.toggle('hidden', list.length > 0);
    if (!list.length) return;
    table.append(el('tr', {}, ...['Time', 'Event', 'Endpoint', 'Result', 'Attempts'].map((t) => el('th', { textContent: t }))));
    for (const d of list) {
      const result = d.status === 'delivered' ? `HTTP ${d.response_status}` : d.error || '';
      table.append(el('tr', {},
        el('td', { textContent: new Date(d.updated || d.created).toLocaleString() }),
        el('td', { textContent: d.event }),
        el('td', { className: 'url', textContent: d.url }),
        el('td', {}, el('span', { className: `badge ${d.status}`, textContent: d.status }), ' ', el('span', { className: 'ax-muted', textContent: result })),
        el('td', { textContent: String(d.attempts) }),
      ));
    }
  } catch (e) {
    $('log-empty').classList.remove('hidden');
    $('log-empty').textContent = e.message;
  }
}

$('add').addEventListener('click', () => addRow());
$('save').addEventListener('click', save);
$('test').addEventListener('click', sendTest);
$('refresh').addEventListener('click', loadLog);
await loadEndpoints();
await loadLog();
