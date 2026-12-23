const $ = (id) => document.getElementById(id);
const csrf = () => document.cookie.split('; ').find((c) => c.startsWith('csrftoken='))?.split('=')[1] ?? '';
const MAX_IMAGE = 256 * 1024;
const DEFAULT_ACCENT = { light: '#0b7a80', dark: '#0b7a80' };

// White where it reads well on the colour (4.5:1), black otherwise: what the app does.
function textOn(hex) {
  const h = hex.replace('#', '');
  const [r, g, b] = (h.length < 6 ? [...h].map((c) => c + c) : h.match(/../g)).slice(0, 3).map((c) => {
    const v = parseInt(c, 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05) >= 4.5 ? '#fff' : '#000';
}
const IDS = {
  app_name: 'PLUGIN_BRANDING_APP_NAME',
  logo: 'PLUGIN_BRANDING_LOGO',
  favicon: 'PLUGIN_BRANDING_FAVICON',
  login: 'PLUGIN_BRANDING_LOGIN_MESSAGE',
  default_theme: 'PLUGIN_BRANDING_DEFAULT_THEME',
  accent_light: 'PLUGIN_BRANDING_ACCENT_LIGHT',
  accent_dark: 'PLUGIN_BRANDING_ACCENT_DARK',
  colors: 'PLUGIN_BRANDING_COLORS',
};
const images = { logo: '', favicon: '' };
const isColor = (s) => /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(s);

function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === 'style') e.setAttribute('style', v);
    else e[k] = v;
  }
  e.append(...children);
  return e;
}

function setStatus(text, kind) {
  $('status').className = `ax-status${kind ? ` is-${kind}` : ''}`;
  $('status').textContent = text;
}

async function request(method, url, body) {
  const res = await fetch(url, {
    method,
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json', 'X-CSRFToken': csrf() },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    const text = data?.detail || (data && Object.entries(data).map(([k, v]) => `${k}: ${[v].flat().join(' ')}`).join(' ')) || `Request failed (${res.status})`;
    throw new Error(res.status === 403 ? `${text} Branding is managed by superusers in superuser mode.` : text);
  }
  return data;
}

function showThumb(kind) {
  const src = images[kind];
  $(`${kind}-thumb`).replaceChildren(...(src ? [el('img', { src, alt: '' })] : []));
  $(`${kind}-clear`).disabled = !src || $(`${kind}-file`).disabled;
}

function preview() {
  const name = $('app_name').value.trim() || 'AXIOM';
  const logo = images.logo;
  for (const mode of ['light', 'dark']) {
    const typed = $(`accent_${mode}`).value.trim();
    const accent = isColor(typed) ? typed : DEFAULT_ACCENT[mode];
    const box = $(`preview-${mode}`);
    box.replaceChildren(
      el('div', { className: 'bar' }, ...(logo ? [el('img', { src: logo, alt: '' })] : []), name),
      el('div', { className: 'content' },
        el('span', { className: 'btn', textContent: 'Save', style: `background:${accent};color:${textOn(accent)}` }),
        el('span', { className: 'link', textContent: 'A link' }),
        el('span', { textContent: mode === 'light' ? 'Light mode' : 'Dark mode', style: 'margin-left:auto;font-size:12px;opacity:.7' })),
      ...($('login').value.trim() ? [el('div', { className: 'login-preview', textContent: $('login').value.trim() })] : []),
    );
  }
}

function readImage(kind) {
  const file = $(`${kind}-file`).files[0];
  if (!file) return;
  if (file.size > MAX_IMAGE) {
    setStatus(`${file.name} is larger than 256 KB. Use a smaller image (SVG or PNG work well).`, 'error');
    $(`${kind}-file`).value = '';
    return;
  }
  const reader = new FileReader();
  reader.onload = () => {
    images[kind] = String(reader.result);
    showThumb(kind);
    preview();
    setStatus('');
  };
  reader.readAsDataURL(file);
}

function syncColor(mode, fromPicker) {
  const text = $(`accent_${mode}`);
  const pick = $(`accent_${mode}_pick`);
  if (fromPicker) text.value = pick.value;
  else if (isColor(text.value.trim()) && text.value.trim().length === 7) pick.value = text.value.trim();
  preview();
}

async function load() {
  try {
    const [def, values] = await Promise.all([request('GET', '/api/v1/utils/configuration/definition/'), request('GET', '/api/v1/utils/configuration/')]);
    const readOnly = new Set(def.plugins.filter((d) => d.read_only).map((d) => d.id));
    const str = (id) => (typeof values[id] === 'string' ? values[id] : values[id] == null ? '' : JSON.stringify(values[id]));
    $('app_name').value = str(IDS.app_name);
    $('login').value = str(IDS.login);
    $('default_theme').value = str(IDS.default_theme) || 'auto';
    for (const mode of ['light', 'dark']) {
      $(`accent_${mode}`).value = str(IDS[`accent_${mode}`]);
      $(`accent_${mode}_pick`).value = isColor($(`accent_${mode}`).value) && $(`accent_${mode}`).value.length === 7 ? $(`accent_${mode}`).value : DEFAULT_ACCENT[mode];
    }
    $('colors').value = str(IDS.colors);
    images.logo = str(IDS.logo);
    images.favicon = str(IDS.favicon);
    const controls = { app_name: ['app_name'], login: ['login'], default_theme: ['default_theme'], accent_light: ['accent_light', 'accent_light_pick'], accent_dark: ['accent_dark', 'accent_dark_pick'], colors: ['colors'], logo: ['logo-file'], favicon: ['favicon-file'] };
    for (const [key, ids] of Object.entries(controls)) for (const id of ids) $(id).disabled = readOnly.has(IDS[key]);
    $('readonly').textContent = readOnly.size ? 'Some values are set in the environment and cannot be changed here.' : '';
    showThumb('logo');
    showThumb('favicon');
    preview();
  } catch (e) {
    setStatus(e.message, 'error');
    $('save').disabled = true;
    $('reset').disabled = true;
  }
}

function changes() {
  const colors = $('colors').value.trim();
  if (colors) JSON.parse(colors); // throws on invalid JSON
  for (const mode of ['light', 'dark']) {
    const c = $(`accent_${mode}`).value.trim();
    if (c && !isColor(c)) throw new Error(`The ${mode} mode accent must look like #0b7a80.`);
  }
  const out = {
    [IDS.app_name]: $('app_name').value.trim(),
    [IDS.login]: $('login').value.trim(),
    [IDS.default_theme]: $('default_theme').value,
    [IDS.accent_light]: $('accent_light').value.trim(),
    [IDS.accent_dark]: $('accent_dark').value.trim(),
    [IDS.colors]: colors,
    [IDS.logo]: images.logo,
    [IDS.favicon]: images.favicon,
  };
  // Values set in the environment cannot be sent.
  for (const [key, id] of Object.entries(IDS)) {
    const control = { logo: 'logo-file', favicon: 'favicon-file' }[key] || key;
    if ($(control).disabled) delete out[id];
  }
  return out;
}

async function save(body, done) {
  $('save').disabled = true;
  try {
    await request('PATCH', '/api/v1/utils/configuration/', body);
    window.parent?.postMessage({ type: 'axiom:branding-changed' }, location.origin);
    setStatus(done, 'ok');
  } catch (e) {
    setStatus(e.message, 'error');
  } finally {
    $('save').disabled = false;
  }
}

$('form').addEventListener('submit', async (e) => {
  e.preventDefault();
  let body;
  try {
    body = changes();
  } catch (err) {
    return setStatus(err instanceof SyntaxError ? `Other colours: not valid JSON (${err.message}).` : err.message, 'error');
  }
  await save(body, 'Saved. The app uses the new branding now.');
});
$('reset').addEventListener('click', async () => {
  if (!confirm('Remove all branding and return to the built-in look?')) return;
  const body = Object.fromEntries(
    Object.entries(IDS)
      .filter(([key]) => !$({ logo: 'logo-file', favicon: 'favicon-file' }[key] || key).disabled)
      .map(([, id]) => [id, null]),
  );
  await save(body, 'Branding removed.');
  await load();
});
for (const kind of ['logo', 'favicon']) {
  $(`${kind}-file`).addEventListener('change', () => readImage(kind));
  $(`${kind}-clear`).addEventListener('click', () => { images[kind] = ''; $(`${kind}-file`).value = ''; showThumb(kind); preview(); });
}
for (const mode of ['light', 'dark']) {
  $(`accent_${mode}_pick`).addEventListener('input', () => syncColor(mode, true));
  $(`accent_${mode}`).addEventListener('input', () => syncColor(mode, false));
}
for (const id of ['app_name', 'login']) $(id).addEventListener('input', preview);
await load();
