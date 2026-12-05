// Move the generated index.html next to the static directory so the backend finds both.
import { renameSync, existsSync, mkdirSync, copyFileSync, cpSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const dist = resolve(here, '..', '..', 'dist');
const from = resolve(dist, 'static', 'index.html');
const to = resolve(dist, 'index.html');
if (existsSync(from)) {
  renameSync(from, to);
  console.log(`moved index.html -> ${to}`);
}
const publicFavicon = resolve(here, '..', 'public', 'favicon.svg');
if (existsSync(publicFavicon)) {
  mkdirSync(resolve(dist, 'static'), { recursive: true });
  copyFileSync(publicFavicon, resolve(dist, 'static', 'favicon.svg'));
}

// Fonts for the plugin stylesheet (plugin pages are separate documents and load their own).
const fontDir = resolve(dist, 'static', 'plugin-ui', 'fonts');
mkdirSync(fontDir, { recursive: true });
for (const [pkg, file] of [
  ['ibm-plex-sans', 'ibm-plex-sans-latin-400-normal.woff2'],
  ['ibm-plex-sans', 'ibm-plex-sans-latin-500-normal.woff2'],
  ['ibm-plex-sans', 'ibm-plex-sans-latin-600-normal.woff2'],
  ['ibm-plex-mono', 'ibm-plex-mono-latin-400-normal.woff2'],
]) {
  const src = resolve(here, '..', '..', 'node_modules', '@fontsource', pkg, 'files', file);
  if (existsSync(src)) copyFileSync(src, resolve(fontDir, file));
}

// Drawing fonts, served by AXIOM itself (the drawing editor would otherwise fetch them from a CDN,
// which the content security policy blocks). ExcalidrawEditor.vue points EXCALIDRAW_ASSET_PATH here.
const excalidrawFonts = resolve(here, '..', '..', 'node_modules', '@excalidraw', 'excalidraw', 'dist', 'prod', 'fonts');
if (existsSync(excalidrawFonts)) cpSync(excalidrawFonts, resolve(dist, 'static', 'excalidraw', 'fonts'), { recursive: true });
