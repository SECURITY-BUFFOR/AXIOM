// One render job: styles → compile → mount → wait for asynchronous components → lists and
// references → images → clean-up → serialise.
import katexCss from 'virtual:katex-css';
import { createApp, defineComponent, nextTick, type ComponentInternalInstance, type ComponentPublicInstance } from 'vue';
import { compileTemplate } from './compiler';
import { ChartComponent } from './components/chart';
import { ListOfFigures, ListOfTables, TableOfContents, updateLists } from './components/lists';
import { Markdown, textAround } from './components/markdown';
import { MermaidDiagram } from './components/mermaid';
import { reportInvalidRefs, Ref, updateRefs } from './components/ref';
import { CommaAndJoin, MathLatex, Pagebreak, QrCode } from './components/simple';
import { startJob, type JobState } from './context';
import { errorText, type RenderMessage } from './messages';
import { placeOf, TEMPLATE_PLACE } from './places';
import { buildScope, scopeContext } from './scope';
import { settle } from './tasks';

export interface RenderJob {
  /** The design's report template (Vue template syntax). */
  template: string;
  /** The design's report styles (CSS), inserted as a <style> element in <head>. */
  styles?: string | null;
  /** The data object (S05): report, finding_groups, pentesters, … */
  data: unknown;
  /** Report language for <html lang>; default `data.report.language`, then `en`. */
  language?: string | null;
  /** Time limit for the render in milliseconds (default 60000). */
  timeoutMs?: number | null;
}

export type RenderStatus = 'ok' | 'failed' | 'timeout';

export interface RenderResult {
  status: RenderStatus;
  /** The final document: `<!DOCTYPE html>` + `<html>` element. */
  html: string;
  messages: RenderMessage[];
  /** `<meta name content>` pairs of the final document (for PDF metadata and file names). */
  meta: Record<string, string>;
  timings: Record<string, number>;
}

const DEFAULT_TIMEOUT_MS = 60_000;
const STYLE_WAIT_MS = 10_000;
const FONT_WAIT_MS = 5_000;
const MAX_POST_PASSES = 6;

// Vue warnings every report triggers or that only concern Vue internals.
const SUPPRESSED_WARNINGS = [
  'Extraneous non-props attributes',
  'Extraneous non-emits event listeners',
  'enumerating keys on a component instance',
  'Runtime directive used on component with non-element root node',
  'Vue received a Component that was made a reactive object',
  'is not a valid custom element name',
];

function wait(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, Math.max(0, ms)));
}

function withDeadline<T>(promise: Promise<T>, ms: number): Promise<T | undefined> {
  return Promise.race([promise, wait(ms).then(() => undefined)]);
}

function reportLanguage(job: RenderJob): string {
  const fromJob = typeof job.language === 'string' ? job.language.trim() : '';
  if (fromJob) return fromJob;
  const data = job.data as { report?: { language?: unknown } } | null;
  const fromData = typeof data?.report?.language === 'string' ? data.report.language.trim() : '';
  return fromData || 'en';
}

/** Inserts the report styles and waits until they (and their @imports) have loaded. */
async function applyStyles(css: string, deadline: number): Promise<void> {
  const style = document.createElement('style');
  style.id = 'axiom-report-styles';
  const loaded = new Promise<void>((resolve) => {
    style.addEventListener('load', () => resolve(), { once: true });
    style.addEventListener('error', () => resolve(), { once: true });
  });
  style.textContent = css;
  document.head.appendChild(style);
  if (/@import/i.test(css)) await withDeadline(loaded, Math.min(STYLE_WAIT_MS, deadline - Date.now()));
  await withDeadline(document.fonts.ready, Math.min(FONT_WAIT_MS, deadline - Date.now()));
}

function componentTrace(instance: ComponentInternalInstance | null): string {
  const names: string[] = [];
  for (let i = instance; i; i = i.parent) {
    const type = i.type as { name?: string; __name?: string };
    names.push(`at <${type.name ?? type.__name ?? 'Anonymous'}>`);
  }
  return names.join('\n');
}

/** Tracks <img> elements that fail to load (registered before anything renders). */
function watchImages(): Set<string> {
  const failed = new Set<string>();
  document.addEventListener(
    'error',
    (event) => {
      const target = event.target;
      if (target instanceof HTMLImageElement) failed.add(target.getAttribute('src') ?? target.src);
    },
    true,
  );
  return failed;
}

/**
 * Waits for the images and adds the ones that fail to `failed`. An image can be complete a moment before the browser
 * sends its error event, so a complete one without a size is asked whether there is a picture.
 */
async function waitForImages(deadline: number, failed: Set<string>): Promise<HTMLImageElement[]> {
  const images = Array.from(document.images);
  for (const img of images) if (img.loading === 'lazy') img.loading = 'eager';
  const pending = images.filter((img) => !img.complete);
  await withDeadline(
    Promise.all(
      pending.map(
        (img) =>
          new Promise<void>((resolve) => {
            img.addEventListener('load', () => resolve(), { once: true });
            img.addEventListener('error', () => resolve(), { once: true });
          }),
      ),
    ),
    deadline - Date.now(),
  );
  const empty = images.filter((img) => img.complete && !img.naturalWidth && img.getAttribute('src'));
  const broken = empty.map((img) => img.decode().catch(() => failed.add(img.getAttribute('src')!)));
  await withDeadline(Promise.all(broken), deadline - Date.now());
  return pending.filter((img) => !img.complete);
}

function collectMeta(): Record<string, string> {
  const meta: Record<string, string> = {};
  for (const el of Array.from(document.querySelectorAll('meta[name]'))) {
    const name = el.getAttribute('name');
    const content = el.getAttribute('content');
    if (name && content !== null && !(name in meta)) meta[name] = content;
  }
  return meta;
}

function addKatexStyles(): void {
  if (!document.querySelector('.katex') || document.getElementById('axiom-katex-styles')) return;
  const style = document.createElement('style');
  style.id = 'axiom-katex-styles';
  style.textContent = katexCss;
  // Before the report styles, so designs can override KaTeX's rules.
  const reportStyles = document.getElementById('axiom-report-styles');
  document.head.insertBefore(style, reportStyles ?? document.head.firstChild);
}

// A start tag of these elements ends an open paragraph when HTML is parsed.
const BLOCKS =
  'address, article, aside, blockquote, center, dd, details, dialog, dir, div, dl, dt, fieldset, figcaption, figure, footer, form, ' +
  'h1, h2, h3, h4, h5, h6, header, hgroup, hr, li, main, menu, nav, ol, p, pre, search, section, summary, table, ul';
// Inside these it does not reach the paragraph around them.
const BARRIERS = 'button, caption, marquee, object, table, td, template, th';

/**
 * The document is parsed again to make the PDF. In a paragraph that holds blocks, for example a
 * footnote with two paragraphs, the first block would end the paragraph and leave the footnote
 * empty. An `<object>` that is not visible itself keeps them together.
 */
function keepBlocksInParagraphs(): HTMLObjectElement[] {
  const objects: HTMLObjectElement[] = [];
  for (const block of Array.from(document.body.querySelectorAll(BLOCKS))) {
    const holder = block.parentElement?.closest(`p, ${BARRIERS}`);
    if (!holder?.matches('p')) continue;
    let child: Element = block;
    while (child.parentElement && child.parentElement !== holder) child = child.parentElement;
    const object = document.createElement('object');
    object.style.display = 'contents';
    child.replaceWith(object);
    object.append(child);
    objects.push(object);
  }
  return objects;
}

function serialise(): string {
  for (const script of Array.from(document.querySelectorAll('script'))) script.remove();
  document.body.removeAttribute('data-v-app');
  const objects = keepBlocksInParagraphs();
  const html = `<!DOCTYPE html>\n${document.documentElement.outerHTML}`;
  // Chromium prints this page itself, and it does not show what was moved into an <object>.
  for (const object of objects) object.replaceWith(...object.childNodes);
  return html;
}

function finish(state: JobState, status: RenderStatus, timings: Record<string, number>, started: number): RenderResult {
  timings.total = Math.round(performance.now() - started);
  const html = serialise();
  return { status, html, messages: state.log.result(), meta: collectMeta(), timings };
}

let running = false;

export async function render(job: RenderJob): Promise<RenderResult> {
  if (running) throw new Error('This page has already rendered a job; load a new page for the next one');
  running = true;
  const started = performance.now();
  const timeoutMs = typeof job.timeoutMs === 'number' && job.timeoutMs > 0 ? job.timeoutMs : DEFAULT_TIMEOUT_MS;
  const deadline = Date.now() + timeoutMs;
  const timings: Record<string, number> = {};
  const mark = (name: string, since: number) => {
    timings[name] = Math.round(performance.now() - since);
    return performance.now();
  };

  const language = reportLanguage(job);
  const state = startJob(language);
  const log = state.log;
  document.documentElement.lang = language;
  const failedImages = watchImages();
  window.addEventListener('error', (event) => {
    if (event.target && event.target !== window) return; // resource errors are handled elsewhere
    log.error('Script error', event.message || errorText(event.error));
  });
  window.addEventListener('unhandledrejection', (event) => {
    log.error('Unhandled error in an asynchronous operation', errorText(event.reason));
  });

  let t = performance.now();
  await applyStyles(typeof job.styles === 'string' ? job.styles : '', deadline);
  t = mark('styles', t);

  state.scope = buildScope(job.data);
  const compiled = compileTemplate(typeof job.template === 'string' ? job.template : '');
  if (!compiled.render) {
    for (const e of compiled.errors) {
      log.error('Template compilation error', [e.message, e.frame].filter(Boolean).join('\n\n'), {
        ...TEMPLATE_PLACE,
        line: e.line,
        column: e.column,
      });
    }
    t = mark('compile', t);
    return finish(state, 'failed', timings, started);
  }
  t = mark('compile', t);

  const templateRender = compiled.render;
  const Root = defineComponent({
    name: 'ReportTemplate',
    setup() {
      const ctx = scopeContext(null);
      const cache: unknown[] = [];
      return () => templateRender.call(ctx, ctx, cache);
    },
  });
  const app = createApp(Root);
  app.config.warnHandler = (msg: string, instance: ComponentPublicInstance | null, trace: string) => {
    if (SUPPRESSED_WARNINGS.some((s) => msg.includes(s))) return;
    const text = textAround(instance?.$ ?? null);
    log.warning(msg, trace.trim() || null, text === null ? null : placeOf(text));
  };
  app.config.errorHandler = (err: unknown, instance: ComponentPublicInstance | null, info: string) => {
    const trace = componentTrace(instance?.$ ?? null);
    log.error('Template error', [`${errorText(err)} (${info})`, trace].filter(Boolean).join('\n'), TEMPLATE_PLACE);
  };
  app.component('markdown', Markdown);
  app.component('pagebreak', Pagebreak);
  app.component('table-of-contents', TableOfContents);
  app.component('list-of-figures', ListOfFigures);
  app.component('list-of-tables', ListOfTables);
  app.component('ref', Ref);
  app.component('chart', ChartComponent);
  app.component('mermaid-diagram', MermaidDiagram);
  app.component('qrcode', QrCode);
  app.component('math-latex', MathLatex);
  app.component('comma-and-join', CommaAndJoin);

  try {
    app.mount(document.body);
  } catch (err) {
    log.error('Template error', errorText(err), TEMPLATE_PLACE);
    return finish(state, 'failed', timings, started);
  }
  await nextTick();
  t = mark('mount', t);

  let pendingWork = await settle(deadline);
  // Lists and references depend on the rendered document and change it; repeat until stable.
  for (let pass = 0; pass < MAX_POST_PASSES && !pendingWork.length; pass++) {
    const listsChanged = updateLists();
    await nextTick();
    const refsChanged = updateRefs();
    await nextTick();
    pendingWork = await settle(deadline);
    if (!listsChanged && !refsChanged) break;
  }
  t = mark('components', t);

  const stuckImages = pendingWork.length ? [] : await waitForImages(deadline, failedImages);
  t = mark('images', t);

  if (pendingWork.length || stuckImages.length || Date.now() > deadline) {
    const what = [...new Set(pendingWork)].concat(stuckImages.map((img) => `image ${img.getAttribute('src')}`));
    log.error(
      'Rendering timed out',
      `The render did not finish within ${Math.round(timeoutMs / 1000)} s.` + (what.length ? ` Still waiting for: ${what.join(', ')}.` : ''),
    );
    return finish(state, 'timeout', timings, started);
  }

  reportInvalidRefs();
  for (const src of failedImages) log.warning('Image could not be loaded', src);
  addKatexStyles();
  mark('finish', t);
  return finish(state, 'ok', timings, started);
}
