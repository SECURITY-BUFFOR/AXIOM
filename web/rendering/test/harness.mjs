// Test host for the render bundle: plays the render host's part of PROTOCOL.md with Playwright.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';

const here = dirname(fileURLToPath(import.meta.url));
export const packageDir = resolve(here, '..');
export const repoDir = resolve(packageDir, '../..');
export const bundlePath = process.env.PDF_RENDER_SCRIPT_PATH || join(packageDir, 'dist/bundle.js');
export const globalAssetsDir = join(repoDir, 'crates/axiom-render/assets/global');

export const ORIGIN = 'https://render.axiom.local';
export const SHELL_HTML =
  '<!DOCTYPE html><html><head><meta charset="utf-8"><script src="/__axiom/bundle.js"></script></head><body></body></html>';

const TYPES = {
  '.css': 'text/css',
  '.js': 'text/javascript',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.svg': 'image/svg+xml',
  '.webp': 'image/webp',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.ttf': 'font/ttf',
  '.txt': 'text/plain',
};

function contentType(path) {
  const m = /\.[a-z0-9]+$/i.exec(path);
  return (m && TYPES[m[0].toLowerCase()]) || 'application/octet-stream';
}

export async function launchBrowser() {
  const executablePath = process.env.CHROMIUM_EXECUTABLE;
  if (executablePath) return chromium.launch({ executablePath });
  try {
    return await chromium.launch();
  } catch {
    return chromium.launch({ executablePath: '/usr/bin/chromium' });
  }
}

/**
 * Renders a job in a fresh page. `resources` maps URL paths (`/assets/name/x.png`) to Buffers.
 * `hang` lists paths that are never answered, `before` is a function that the page runs first. Returns the bundle's result plus the requests the
 * host could not answer.
 */
export async function renderJob(browser, job, { resources = {}, timeoutMs = 60_000, hang = [], before = null } = {}) {
  if (!existsSync(bundlePath)) throw new Error(`Bundle not built: ${bundlePath} (run npm run build)`);
  const bundle = readFileSync(bundlePath);
  const context = await browser.newContext({ deviceScaleFactor: 1, javaScriptEnabled: true });
  if (before) await context.addInitScript(before);
  const page = await context.newPage();
  const unanswered = [];
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== ORIGIN) {
      unanswered.push(url.href);
      return route.abort('blockedbyclient');
    }
    const path = decodeURIComponent(url.pathname);
    if (path === '/') return route.fulfill({ status: 200, contentType: 'text/html; charset=utf-8', body: SHELL_HTML });
    if (path === '/__axiom/bundle.js') return route.fulfill({ status: 200, contentType: 'text/javascript', body: bundle });
    if (hang.includes(path)) return; // never answered (simulates a stuck resource)
    if (Object.prototype.hasOwnProperty.call(resources, path)) {
      return route.fulfill({ status: 200, contentType: contentType(path), body: resources[path] });
    }
    const global = /^\/assets\/global\/([a-z0-9._-]+)$/.exec(path);
    if (global && existsSync(join(globalAssetsDir, global[1]))) {
      return route.fulfill({ status: 200, contentType: contentType(path), body: readFileSync(join(globalAssetsDir, global[1])) });
    }
    unanswered.push(path);
    return route.fulfill({ status: 404, contentType: 'text/plain', body: 'not found' });
  });
  try {
    await page.goto(`${ORIGIN}/`, { waitUntil: 'load' });
    // The host's own limit is a little longer than the runtime's, so the runtime can report first.
    let timer;
    const hostLimit = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('host timeout')), timeoutMs + 5000);
    });
    try {
      const result = await Promise.race([page.evaluate((j) => window.AxiomRender.render(j), { timeoutMs, ...job }), hostLimit]);
      return { ...result, unanswered, page, context };
    } finally {
      clearTimeout(timer);
    }
  } catch (err) {
    await context.close();
    throw err;
  }
}

/** Renders and closes the page; for tests that only look at the result. */
export async function render(browser, job, options) {
  const result = await renderJob(browser, job, options);
  await result.context.close();
  delete result.page;
  delete result.context;
  return result;
}

export function errors(result) {
  return result.messages.filter((m) => m.level === 'error');
}

export function warnings(result) {
  return result.messages.filter((m) => m.level === 'warning');
}

/** The <body> of the result's HTML, parsed in a page for structural assertions. */
export function bodyOf(result) {
  const m = /<body[^>]*>([\s\S]*)<\/body>/.exec(result.html);
  return m ? m[1] : '';
}
