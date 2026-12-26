// Plugin page: talks to the plugin API at /api/plugins/<id>/api/ (same session as AXIOM).
const pluginId = location.pathname.split('/')[3];
const api = `/api/plugins/${pluginId}/api`;
const csrf = () => document.cookie.split('; ').find((c) => c.startsWith('csrftoken='))?.split('=')[1] ?? '';

async function call(path, options = {}) {
  const res = await fetch(api + path, { credentials: 'same-origin', ...options, headers: { 'Content-Type': 'application/json', 'X-CSRFToken': csrf(), ...(options.headers || {}) } });
  if (!res.ok) throw new Error(`${res.status}`);
  return res.json();
}

function fill(id, items, text) {
  const ul = document.getElementById(id);
  ul.replaceChildren(...items.map((i) => Object.assign(document.createElement('li'), { textContent: text(i) })));
}

async function load() {
  const hello = await call('/hello');
  document.getElementById('greeting').textContent = hello.message;
  const projectId = new URLSearchParams(location.search).get('projectId');
  if (projectId) document.getElementById('project').textContent = `Opened from project ${projectId}`;
  fill('notes', await call('/notes'), (n) => `${n.text} (${n.author})`);
  fill('events', Object.entries(await call('/events')), ([k, v]) => `${k}: ${v}`);
  fill('projects', (await call('/projects')).names, (n) => n);
}

document.getElementById('note-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const input = document.getElementById('note-text');
  await call('/notes', { method: 'POST', body: JSON.stringify({ text: input.value }) });
  input.value = '';
  await load();
});

load().catch((e) => (document.getElementById('greeting').textContent = `Plugin error: ${e.message}`));
