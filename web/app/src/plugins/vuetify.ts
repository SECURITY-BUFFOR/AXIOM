import 'vuetify/styles';
import { createVuetify } from 'vuetify';
import { aliases, mdi } from 'vuetify/iconsets/mdi';
import { initialTheme } from '@/stores/settings';

// Quiet slate neutrals with one teal accent for interaction. Severity colours (sev-*) are the only
// loud colours in the interface: they carry information, so nothing else competes with them.
export const vuetify = createVuetify({
  icons: { defaultSet: 'mdi', aliases, sets: { mdi } },
  theme: {
    defaultTheme: initialTheme(),
    themes: {
      light: {
        dark: false,
        colors: {
          background: '#f3f5f8',
          surface: '#ffffff',
          'surface-variant': '#e8ecf1',
          'on-surface-variant': '#2a3342',
          'surface-raised': '#f8f9fb',
          primary: '#0b7a80',
          secondary: '#4d5a6c',
          error: '#c23a2b',
          warning: '#b86b00',
          success: '#2c7a4b',
          info: '#3d6f9e',
          'sev-critical': '#9f1d4f',
          'sev-high': '#d9412e',
          'sev-medium': '#e0841a',
          'sev-low': '#c29b0c',
          'sev-info': '#5a7fa6',
        },
        variables: { 'border-color': '#1a2230', 'border-opacity': 0.12, 'high-emphasis-opacity': 0.92, 'medium-emphasis-opacity': 0.66 },
      },
      dark: {
        dark: true,
        colors: {
          background: '#151a23',
          surface: '#1b2130',
          'surface-variant': '#262e3e',
          'on-surface-variant': '#d5dbe4',
          'surface-raised': '#212838',
          primary: '#4cc3c8',
          secondary: '#9aa6b8',
          error: '#f07a6a',
          warning: '#f0a84a',
          success: '#74c99a',
          info: '#86aed6',
          'sev-critical': '#e2588f',
          'sev-high': '#f26d57',
          'sev-medium': '#f2a14a',
          'sev-low': '#dcbc3c',
          'sev-info': '#86a8cc',
        },
        variables: { 'border-color': '#c9d3e0', 'border-opacity': 0.13, 'high-emphasis-opacity': 0.92, 'medium-emphasis-opacity': 0.64 },
      },
    },
  },
  defaults: {
    global: { ripple: false },
    VTextField: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', color: 'primary' },
    VTextarea: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', autoGrow: true, color: 'primary' },
    VSelect: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', color: 'primary' },
    VCombobox: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', color: 'primary' },
    VAutocomplete: { variant: 'outlined', density: 'comfortable', hideDetails: 'auto', color: 'primary' },
    VCheckbox: { color: 'primary', hideDetails: 'auto' },
    VSwitch: { color: 'primary', hideDetails: 'auto', inset: true },
    VBtn: { variant: 'flat', rounded: 'md' },
    VCard: { variant: 'flat', border: true, rounded: 'lg' },
    VDialog: { scrollable: true },
    VMenu: { offset: 4 },
    VTooltip: { openDelay: 400, location: 'bottom' },
    VChip: { rounded: 'md' },
    VList: { density: 'compact' },
    VTabs: { color: 'primary', density: 'compact' },
  },
});
