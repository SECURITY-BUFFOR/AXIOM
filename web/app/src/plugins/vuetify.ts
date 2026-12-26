import 'vuetify/styles';
import { createVuetify } from 'vuetify';
import { aliases, mdi } from 'vuetify/iconsets/mdi';
import { initialTheme } from '@/stores/settings';

/** White where it reads well on the colour (4.5:1), black otherwise. */
export function textOn(hex: string): string {
  const h = hex.replace('#', '');
  const [r, g, b] = (h.length < 6 ? [...h].map((c) => c + c) : (h.match(/../g) ?? [])).slice(0, 3).map((c) => {
    const v = parseInt(c, 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05) >= 4.5 ? '#ffffff' : '#000000';
}
const SOLID = ['primary', 'secondary', 'error', 'warning', 'success', 'info', 'sev-critical', 'sev-high', 'sev-medium', 'sev-low', 'sev-info'];
const withText = (colors: Record<string, string>) => ({ ...colors, ...Object.fromEntries(SOLID.map((c) => [`on-${c}`, textOn(colors[c])])) });

// A severity has the same colour in both modes, in lists, headers and tables alike.
const severity = {
  'sev-critical': '#b8175a',
  'sev-high': '#cf3a28',
  'sev-medium': '#f0922a',
  'sev-low': '#e3c02f',
  'sev-info': '#6f9bc8',
};

// Black, white and one accent, as on axiom.securitybuffor.com. The accent (primary) is only used as
// a solid field with text on it: it marks what is current, selected or the main action. The frame
// (top bar, navigation, project tabs) uses the dark theme in both modes. Severity colours (sev-*)
// are the only other strong colours: they carry information, so nothing else competes with them.
export const vuetify = createVuetify({
  icons: { defaultSet: 'mdi', aliases, sets: { mdi } },
  theme: {
    defaultTheme: initialTheme(),
    themes: {
      light: {
        dark: false,
        colors: withText({
          background: '#ffffff',
          surface: '#ffffff',
          'surface-variant': '#000000',
          'on-surface-variant': '#ffffff',
          primary: '#0b7a80',
          secondary: '#4a4a4a',
          error: '#b3261e',
          warning: '#9a5a00',
          success: '#1f6e41',
          info: '#2f6190',
          ...severity,
          'code-tag': '#0b7a80',
          'code-keyword': '#9f1d4f',
        }),
        variables: { 'border-color': '#000000', 'border-opacity': 0.2, 'high-emphasis-opacity': 0.92, 'medium-emphasis-opacity': 0.68 },
      },
      dark: {
        dark: true,
        colors: withText({
          background: '#000000',
          surface: '#000000',
          'surface-variant': '#ffffff',
          'on-surface-variant': '#000000',
          primary: '#0b7a80',
          secondary: '#c0c0c0',
          error: '#ff8172',
          warning: '#f0a84a',
          success: '#74c99a',
          info: '#86aed6',
          ...severity,
          'code-tag': '#4cc3c8',
          'code-keyword': '#e2588f',
        }),
        variables: { 'border-color': '#ffffff', 'border-opacity': 0.28, 'high-emphasis-opacity': 0.9, 'medium-emphasis-opacity': 0.75 },
      },
    },
  },
  defaults: {
    global: { ripple: false },
    VTextField: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto' },
    VTextarea: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', autoGrow: true },
    VSelect: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto' },
    VCombobox: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto' },
    VAutocomplete: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto' },
    VCheckbox: { color: 'primary', hideDetails: 'auto' },
    VSwitch: { color: 'primary', hideDetails: 'auto', inset: true },
    VBtn: { variant: 'flat' },
    VCard: { variant: 'flat', border: true },
    VDialog: { scrollable: true },
    VMenu: { offset: 4 },
    VTooltip: { openDelay: 400, location: 'bottom' },
    VList: { density: 'compact' },
    VExpansionPanels: { elevation: 0 },
    VTabs: { density: 'compact', hideSlider: true },
  },
});
