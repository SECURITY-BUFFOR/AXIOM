// Instance branding from a theme plugin (`frontend_settings.theme_url` in the public settings):
// product name, logo, browser icon, login message, default appearance and colours per theme.
import { reactive } from 'vue';
import { textOn, vuetify } from '@/plugins/vuetify';
import { uiSettings, initialTheme } from './settings';

type Theme = { colors?: Record<string, string> };
type Payload = { app_name?: string | null; logo?: string | null; favicon?: string | null; login_text?: string | null; default_theme?: 'light' | 'dark' | null; themes?: { light?: Theme; dark?: Theme } };

export const branding = reactive({
  appName: 'AXIOM',
  logo: null as string | null,
  favicon: null as string | null,
  loginText: null as string | null,
  defaultTheme: null as 'light' | 'dark' | null,
  loaded: false,
});

// The built-in colours, to return to when branding is removed.
const original: Record<string, Record<string, string>> = {};
let themeUrl: string | null = null;

function applyColors(themes: Payload['themes']) {
  for (const mode of ['light', 'dark'] as const) {
    const target = vuetify.theme.themes.value[mode];
    if (!target) continue;
    original[mode] ??= { ...target.colors } as Record<string, string>;
    const own = themes?.[mode]?.colors ?? {};
    Object.assign(target.colors, original[mode], own);
    // The text on a changed colour follows it, unless the theme names that too.
    for (const [name, color] of Object.entries(own)) {
      if (`on-${name}` in original[mode] && !(`on-${name}` in own)) target.colors[`on-${name}`] = textOn(color);
    }
  }
}

function applyIdentity() {
  document.title = branding.appName;
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
  const icon = branding.favicon || branding.logo;
  if (link) {
    link.href = icon || '/static/favicon.svg';
    link.type = !icon ? 'image/svg+xml' : icon.startsWith('data:') ? icon.slice(5).split(/[;,]/)[0] : '';
  }
}

async function fetchBranding() {
  if (!themeUrl) return;
  try {
    const res = await fetch(themeUrl, { credentials: 'same-origin' });
    if (!res.ok) return;
    const p = (await res.json()) as Payload;
    branding.appName = p.app_name || 'AXIOM';
    branding.logo = p.logo || null;
    branding.favicon = p.favicon || null;
    branding.loginText = p.login_text || null;
    branding.defaultTheme = p.default_theme || null;
    applyColors(p.themes);
    applyIdentity();
    // The instance default applies until someone picks light or dark themselves.
    if (!uiSettings.themeExplicit) vuetify.theme.global.name.value = initialTheme(branding.defaultTheme);
  } catch {
    /* keep the defaults */
  } finally {
    branding.loaded = true;
  }
}

/** Load (or reload) branding for the plugins listed in the public settings. */
export async function loadBranding(plugins: { frontend_settings?: Record<string, unknown> }[] | undefined) {
  themeUrl = (plugins ?? []).map((p) => p.frontend_settings?.theme_url).find((u): u is string => typeof u === 'string') ?? null;
  if (!themeUrl) {
    applyColors(undefined);
    Object.assign(branding, { appName: 'AXIOM', logo: null, favicon: null, loginText: null, defaultTheme: null, loaded: true });
    applyIdentity();
    return;
  }
  await fetchBranding();
}

// The branding page (a plugin iframe) asks for a refresh after saving.
window.addEventListener('message', (e) => {
  if (e.origin === location.origin && (e.data as { type?: string })?.type === 'axiom:branding-changed') void fetchBranding();
});
