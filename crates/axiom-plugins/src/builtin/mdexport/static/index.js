const pluginId = location.pathname.split('/')[3];
const projectId = new URLSearchParams(location.search).get('projectId');
const status = document.getElementById('status');

function setStatus(text, kind) {
  status.className = `ax-status${kind ? ` is-${kind}` : ''}`;
  status.textContent = text;
}

/** Fetch the export and save it under the name the server suggests; errors stay on the page. */
async function download(button, url) {
  button.disabled = true;
  setStatus('Preparing the export…');
  try {
    const res = await fetch(url, { credentials: 'same-origin' });
    if (!res.ok) {
      const body = await res.json().catch(() => null);
      throw new Error(body?.detail || `The export failed (${res.status}).`);
    }
    const name = /filename="([^"]+)"/.exec(res.headers.get('content-disposition') || '')?.[1] || 'export';
    const link = document.createElement('a');
    link.href = URL.createObjectURL(await res.blob());
    link.download = name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
    setStatus(`Downloaded ${name}.`, 'ok');
  } catch (e) {
    setStatus(e.message, 'error');
  } finally {
    button.disabled = false;
  }
}

if (!projectId) {
  setStatus('Open this page from a project.', 'error');
} else {
  const base = `/api/plugins/${pluginId}/api/projects/${encodeURIComponent(projectId)}/export`;
  for (const [id, url] of [['zip', base], ['single', `${base}?format=md`]]) {
    const button = document.getElementById(id);
    button.disabled = false;
    button.addEventListener('click', () => download(button, url));
  }
}
