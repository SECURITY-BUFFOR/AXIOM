import { reactive, watch } from 'vue';

// Per-browser interface preferences (theme, panel widths, collapsed notes). Kept in
// localStorage, which can be unavailable (private windows, blocked storage): every access is
// guarded and the defaults always work.

export type ThemePref = 'system' | 'light' | 'dark';
export type EditorMode = 'edit' | 'split' | 'preview';

type Settings = {
  theme: ThemePref;
  /** The user picked a mode in the account menu (otherwise the instance default applies). */
  themeExplicit: boolean;
  navExpanded: boolean;
  /** The version whose alert this person has closed. */
  hiddenUpdate: string;
  reportingSidebarWidth: number;
  notesSidebarWidth: number;
  sidePanelWidth: number;
  /** Note ids whose children are hidden in the tree. */
  collapsedNotes: string[];
  /** Markdown field view; split (write + preview) unless the user picks another. */
  markdownMode: EditorMode;
  /** Template editor: show the finding fields of this design ('all' = every design). */
  templateFieldsDesign: string;
  /** Template editor: optional fields the user has hidden. */
  hiddenTemplateFields: string[];
};

const KEY = 'axiom.ui';
const DEFAULTS: Settings = {
  theme: 'system',
  themeExplicit: false,
  navExpanded: false,
  hiddenUpdate: '',
  reportingSidebarWidth: 300,
  notesSidebarWidth: 300,
  sidePanelWidth: 380,
  collapsedNotes: [],
  markdownMode: 'split',
  templateFieldsDesign: 'all',
  hiddenTemplateFields: [],
};

function load(): Settings {
  try {
    const raw = localStorage.getItem(KEY);
    if (raw) return { ...DEFAULTS, ...(JSON.parse(raw) as Partial<Settings>) };
  } catch {
    /* storage unavailable or corrupt: defaults */
  }
  return { ...DEFAULTS };
}

export const uiSettings = reactive<Settings>(load());

watch(
  uiSettings,
  (v) => {
    try {
      localStorage.setItem(KEY, JSON.stringify(v));
    } catch {
      /* storage unavailable */
    }
  },
  { deep: true },
);

export function prefersDark(): boolean {
  return !!window.matchMedia?.('(prefers-color-scheme: dark)').matches;
}

/** Vuetify theme name for the stored preference. */
export function initialTheme(instanceDefault?: 'light' | 'dark' | null): 'light' | 'dark' {
  if (!uiSettings.themeExplicit && instanceDefault) return instanceDefault;
  if (uiSettings.theme === 'system') return prefersDark() ? 'dark' : 'light';
  return uiSettings.theme;
}

export function isNoteCollapsed(id: string): boolean {
  return uiSettings.collapsedNotes.includes(id);
}

export function setNoteCollapsed(id: string, collapsed: boolean) {
  const i = uiSettings.collapsedNotes.indexOf(id);
  if (collapsed && i < 0) uiSettings.collapsedNotes.push(id);
  if (!collapsed && i >= 0) uiSettings.collapsedNotes.splice(i, 1);
}
