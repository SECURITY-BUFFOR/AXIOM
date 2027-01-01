# Render bundle protocol (host ⇄ template runtime)

This describes how the render host (S05, the Rust side driving headless Chromium) uses the
template runtime bundle built from this package (S01). Protocol version: **1**
(`window.AxiomRender.protocol`).

## Build output

* `npm run build` (in `web/rendering`, or `npm run build` in `web`) writes one self-contained
  script: `web/rendering/dist/bundle.js` (an IIFE, about 7.4 MB; Vue with the template compiler,
  the markdown converter, Chart.js, Mermaid, KaTeX with its CSS and WOFF fonts, qrcode, lodash).
* The script loads nothing else: no chunks, no fonts, no network.
* The host finds it through `PDF_RENDER_SCRIPT_PATH` (default `./web/rendering/dist/bundle.js`).

## 1. Page and resources

The host serves everything itself by intercepting **every** request of the page (CDP
`Fetch.enable` with pattern `*`, or an equivalent). Use one fixed origin, for example
`https://render.axiom.local`; the runtime does not care which, but all URLs in templates are
root-relative (`/assets/…`, `/images/…`) and resolve against it.

| Request path | Answer |
|---|---|
| `/` (the document) | the shell document below, `text/html; charset=utf-8` |
| `/__axiom/bundle.js` | the bundle file, `text/javascript` |
| `/assets/global/<file>` | global assets (S02), for example `base.css` |
| `/assets/name/<file>` | design assets |
| `/images/name/<file>`, `/files/name/<file>` | project images and files referenced by the data |
| anything else on the origin | `404` |
| any other origin | fail the request (`Fetch.failRequest`, reason `BlockedByClient`) |

`data:` URLs are not requested and need no handling.

Shell document (exactly this; the runtime sets `lang` and inserts the styles itself):

```html
<!DOCTYPE html><html><head><meta charset="utf-8"><script src="/__axiom/bundle.js"></script></head><body></body></html>
```

Images: the runtime waits until every `<img>` has loaded or failed and reports failures (see
"Messages"). To avoid decoding large images in this stage the host may answer an image request
with a small valid placeholder of an image type instead of the real bytes; the HTML is not
affected. Do **not** disable image loading in Chromium (for example `imagesEnabled=false`):
failures could then no longer be told apart. The same paths must later be passed to the
WeasyPrint sidecar with the real bytes.

Chromium settings: device scale factor 1, any viewport (A4 at 96 dpi, 794×1123, is a good choice),
JavaScript enabled. Install the fonts that WeasyPrint uses (at least "Noto Sans") in the Chromium
environment too, so that Mermaid measures label text with the same font.

## 2. Starting a render

1. Navigate to the origin's `/` and wait for the `load` event.
2. Check `window.AxiomRender?.protocol === 1`. If `AxiomRender` is missing, the bundle did not
   load (wrong path, script error): fail with an error message ("Render bundle could not be
   loaded").
3. Evaluate, with `awaitPromise: true` and `returnByValue: true`:

   ```js
   window.AxiomRender.render(JOB)
   ```

   where `JOB` is the job object as a JSON literal. The promise resolves with the result
   object (section 3). It does not reject for template problems; it rejects only when `render`
   is called a second time in the same page.

The job object:

| Field | Type | Meaning |
|---|---|---|
| `template` | string | the design's report template (required) |
| `styles` | string \| null | the design's report styles (CSS); inserted as `<style id="axiom-report-styles">` in `<head>`; `@import "/assets/global/base.css"` loads through the interception |
| `data` | object | the data object from S05 (`report`, `finding_groups`, `pentesters`, …) |
| `language` | string \| null | report language for `<html lang>` and date formatting; default `data.report.language`, then `en` |
| `timeoutMs` | number \| null | time limit of the runtime, default 60000 |

Data contract notes (what the runtime reads beyond passing `data` through):
* `finding_groups[].findings` are flattened and sorted by `order`; if `finding_groups` is
  missing, `data.findings` is used as one group with label `""`.
* A finding's level: `severity.value` (or a plain `severity` string) when it is one of
  `critical|high|medium|low|info`, else `cvss.level`, else `info`.

Alternative to awaiting the promise (for hosts that cannot await): call
`window.AxiomRender.render(JOB)` without awaiting, then poll `window.AxiomRender.state` until it is
`"done"` and read `window.AxiomRender.result` (same object). A `axiom-render-done` event is also
dispatched on `window`. States: `ready` → `running` → `done`.

One page renders one job. For the next job open a new page (or navigate the same page to `/`
again); the browser process can be reused (pool).

## 3. Result

```ts
{
  status: 'ok' | 'failed' | 'timeout',
  html: string,                     // "<!DOCTYPE html>\n<html lang=…>…</html>"
  messages: Message[],
  meta: Record<string, string>,     // every <meta name content> of the final document
  timings: Record<string, number>,  // milliseconds: styles, compile, mount, components, images, finish, total
}
Message = { level: 'error'|'warning'|'info'|'debug', message: string, details: string|null,
            location: { type?, id?, name?, path?, line?, column? } | null }
```

* `status: "ok"`: the document is final. Messages may still contain errors (runtime errors in
  template expressions, compile errors in markdown text); an error-level message fails a publish
  (S05) regardless of `status`.
* `status: "failed"`: the template did not compile (messages hold the compile errors with code
  frames; `html` has an empty body) or the runtime itself failed (`html` may be `""`, one error
  message "Report rendering failed").
* `status: "timeout"`: asynchronous work (charts, diagrams, QR codes, images) was still pending at
  the time limit; `html` holds what was rendered so far and the messages contain the error
  "Rendering timed out" naming what it waited for.
* `html` contains no `<script>` elements. Its `<head>` holds the report styles, styles teleported
  by the template, `<meta>` elements and, when the document contains KaTeX output, a
  `<style id="axiom-katex-styles">` with KaTeX's CSS and fonts as data URLs (about 400 KB).
  Charts and QR codes are PNG data URLs in `<img>`; Mermaid diagrams are inline SVG.
* `meta` is ready for the sidecar's `html_meta` (`axiom-filename` or any `*-filename`, `title`,
  `author`, `subject`, `keywords`).
* `location` says where the cause is:
  * `{type: "design", path: "report_template"}` for the template, with 1-based `line` and `column`
    for compile errors. The host adds `id` and `name`.
  * `{type: "finding", id, name, path}` for a markdown text of a finding (`path` like
    `steps[1].text`), `{type: "report", path}` for one of the report (the host turns it into the
    section of the field), `{type: "note", name, path}` for a note.
  * `null` when the report as a whole is concerned, for example for a timeout.

## 4. Messages produced by the runtime

| level | message | when |
|---|---|---|
| error | Template compilation error | the template does not compile (details: compiler message + code frame) |
| error | Markdown compilation error | markdown text does not compile as a template fragment; the HTML is shown without evaluation |
| error | Template expression in a text failed | an exception in an expression of a markdown text; the text is shown without evaluation |
| error | Template error | an exception while rendering (details: error, Vue info, component trace) |
| error | Script error / Unhandled error in an asynchronous operation | uncaught errors in the page (for example from a `<script>` in the template) |
| error | Rendering timed out | time limit reached |
| error | Report rendering failed | internal failure of the runtime |
| warning | *(Vue's warning text)* | template authoring warnings, for example `Property "x" was accessed during render but is not defined.` (details: component trace) |
| warning | Undefined CSS variable | `cssvar()` of a property not defined on `:root` |
| warning | Invalid reference | `<ref>` target missing, or not a heading/figure/table and no body |
| warning | Chart could not be rendered / Mermaid diagram could not be rendered / QR code could not be rendered / Math could not be rendered | component errors |
| warning | Image could not be loaded | an `<img>` failed to load; details: its `src` as written |

The runtime keeps the first 500 errors and the first 500 other messages, and adds an info message
"Further messages were omitted" with the number of the others.

The runtime does not see other failed requests (stylesheet imports, fonts). The host should add a
warning for every request it answered with 404 or failed **except image requests made by `<img>`**
(those are reported by the runtime), for example "Resource not found" with the path.

## 5. Timeouts and error cases on the host side

* Runtime limit: `timeoutMs` in the job (host setting, default 60 s). Internally the runtime waits
  at most 10 s for the report styles' `@import`s and 5 s for fonts, both within the limit.
* Host limit: wait for the `evaluate` at most `timeoutMs + 5 s`. When this expires (endless loop
  in a template expression, hung renderer), close the page; if that does not respond within a few
  seconds, kill the browser process and start a new one. Report the error
  "Rendering timed out" yourself.
* The same limit holds for everything the host evaluates in the page after the render: a script of
  the report can still run then.
* Dialogs (`Page.javascriptDialogOpening` for `alert`, `confirm`, `prompt`): the page stands still
  until the host answers with `Page.handleJavaScriptDialog`. Refuse them and add a warning.
* Page crash (`Inspector.targetCrashed`) or a CDP error while evaluating: error message
  "Report rendering failed" with the reason; recycle the browser.
* `render` called twice in one page: the promise rejects ("already started"); this is a host bug.
* Bundle file missing on disk: fail before starting Chromium with a clear error naming
  `PDF_RENDER_SCRIPT_PATH`.

## 6. After the render

Send `html` to the WeasyPrint sidecar (`POST /render` with `html`, `resources` = the resources
the document references as base64, `html_meta` = `meta`). The relative URLs in the HTML are the
same paths that were served to Chromium.

## 7. Output markup (contract with the base styles, S01/S02)

* The template is rendered directly into `<body>` (no wrapper element).
* `<markdown>` → `<div class="markdown">…</div>`, with `inline` → `<span class="markdown-inline">…</span>`.
* `<pagebreak>` → `<div class="pagebreak" style="break-after: page;"></div>`.
* `<table-of-contents>`, `<list-of-figures>`, `<list-of-tables>` render only their slot (no
  wrapper) when written without attributes; attributes on the component (`id`, `class`, …) are
  kept on a `<div>` around the slot, so `<table-of-contents id="toc">` can be styled as `#toc`.
  Generated ids are `toc-<n>`, `figure-<n>`, `table-<n>` (first free number).
* `<ref to="x">` → `<a href="#x" class="ref …"><span class="ref-title">title or body</span></a>`;
  classes `ref-heading`, `ref-heading-level<n>` (numbered), `ref-appendix`,
  `ref-appendix-level<n>` (numbered, inside `.appendix`), `ref-figure`, `ref-table`, `ref-custom`
  (with a body). An element inside a figure (for example an image carrying the id) counts as the
  figure.
* `<chart>` → `<img class="chart" src="data:image/png…" style="width: Wcm; height: Hcm;">`. Chart.js
  lays the chart out on 50 px per cm (or `chart-width`×`chart-height` px) and draws at a pixel
  ratio of 3 (a 16×6 cm chart is a 2400×900 PNG); font faces named in the config (`font.family`)
  are loaded before drawing.
* A heading reference with a body (`ref-heading ref-custom`, e.g. a markdown link to a heading)
  shows only the body; the base styles add the heading number only to references without one.
* `<mermaid-diagram>` → `<div class="mermaid-diagram"><svg …></svg></div>`; labels are SVG
  `<text>`, `text-anchor` is an attribute (WeasyPrint ignores the CSS property), no
  `<foreignObject>`.
* `<qrcode>` → `<img class="qrcode" src="data:image/png…">`.
* `<math-latex>` → `<div class="math-display">` (display) or `<span class="math-inline">`
  around KaTeX's HTML+MathML output.
* `<comma-and-join>` renders the joined slot contents without a wrapper.
