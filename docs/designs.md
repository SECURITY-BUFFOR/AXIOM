# Report designs

A design defines the fields of reports and findings and how the PDF looks. Designs are edited
under **Designs** (designer permission) and exported/imported as `.tar.gz` archives in the same
format as SysReptor (`projecttypes/v2`; `v1` imports too).

Start from the shipped **AXIOM Standard Report** (`axiom seed`; sources in
`designs/axiom-standard/`) and duplicate it.

## Fields

* **Report fields** belong to sections (Management Summary, Scope, …); each section is edited on
  its own page in the project.
* **Finding fields** apply to every finding. `title` is required; `cvss` gives severity and
  sorting.
* Types: `string`, `markdown`, `cvss`, `cwe`, `date`, `number`, `boolean`, `enum`, `combobox`,
  `user`, `json`, `object` (nested fields) and `list` (of any type). Fields have a label, a
  default, `required` (checked before publishing), help text and spell checking.
* **Finding ordering** (for example CVSS descending, then title) and optional **grouping**.
* **Default notes** are copied into every new project's notebook (they can be imported from a
  notes export with *Import default notes*).

## Template

The PDF is rendered from an HTML template with Vue syntax, then laid out with CSS paged media
(WeasyPrint).

```html
<h1>{{ report.title }}</h1>
<markdown :text="report.executive_summary" />
<section v-for="f in findings" :key="f.id">
  <h2 :id="f.id" class="in-toc">{{ f.title }} ({{ f.cvss.score }})</h2>
  <markdown :text="f.description" />
</section>
```

Data available in templates:

| Name | Content |
|------|---------|
| `report` | All report fields, plus `report.findings` |
| `findings` | Findings in design order; each has its fields, `id`, `created`, `order` |
| `finding_groups` | `[{label, findings}]` when grouping is configured |
| `findings_critical` … `findings_info`, `finding_stats` | Findings per severity and counts (`count_total`, `count_critical`, …) |
| `pentesters` | Project members (`name`, `username`, `email`, `roles`, …), lead first |
| `data` | The raw data object |
| `lodash`, `computed` | Helpers |

Values by type: `cvss` → `{vector, score, level ("critical"…"info"), level_number, …}`, `cwe` →
`{value: "CWE-79", id, name, description}`, `enum` → `{value, label}`, `user` → user object,
`date` → `YYYY-MM-DD`, `markdown` → the source text (render it with `<markdown>`).

Components:

| Component | |
|-----------|---|
| `<markdown :text="…" />` | Render markdown (tables, code, footnotes, task lists, math, mermaid, images, template variables `{{ … }}`) |
| `<pagebreak />` | Page break |
| `<table-of-contents v-slot="items">` | Headings with class `in-toc` (`item.title`, `item.href`, `item.level`); page numbers via CSS `target-counter(attr(href), page)`. Attributes such as `id="toc"` stay on a wrapping `<div>` for styling |
| `<list-of-figures v-slot="items">`, `<list-of-tables v-slot="items">` | Figures/tables with captions |
| `<ref to="id" />` | Cross reference (number/title of a heading, figure or table). With a body (`<ref to="id">text</ref>`, or a markdown link `[text](#id)`) a heading reference shows just the text |
| `<chart :config="{…}" :width="15" :height="10" />` | Chart.js chart, rendered to an image (sizes in cm; the chart is laid out at 50 px per cm, so font sizes in the config are relative to that). Fonts named in the config are loaded from the design's `@font-face` rules first |
| `<mermaid-diagram :text="…" />` | Mermaid diagram |
| `<qrcode :value="…" />` | QR code |
| `<comma-and-join>` | Join children with commas and "and" |

## Styles and assets

`report_styles` is CSS. `@page` rules set margins and running headers/footers
(`counter(page)`, `string-set`). Upload images and fonts as **assets** and reference them as
`/assets/name/<file>`.

`@import "/assets/global/base.css";` loads the base styles that imported designs are written
against, so their values are fixed:

- Root font size 11pt in Noto Sans; headings sized in `rem` (h1 2rem … h6 1rem); blocks
  (`p`, lists, tables, code blocks) have a 0.8em bottom margin, none when last in a container.
- Tables are full width with 1px black borders; `caption` and `figcaption` are bold.
- Numbering: headings with class `numbered` count with `h1-counter` … `h6-counter`; inside
  an element with class `appendix` with `h1-appendix-counter` … (shown as `A`, `A.1`, …).
  The number is the heading's `::before` content, followed by 5mm padding.
- Figures and tables with a caption are numbered "Figure 3 - …" / "Table 2 - …"; the prefix
  comes from `--prefix-figure` / `--prefix-table` and follows the document language.
- `<ref>` and markdown links to `#id` render as normal text (class `ref`); references to
  numbered headings show the target number (`ref-heading-level2`, `ref-appendix-level1`, …),
  references to figures only "Figure 3".
- Footnotes (`^[text]` in markdown) go to the page's footnote area.
- To-do markers in markdown text (`TODO`, `ToDo`, `TO-DO`, `To-Do`) become
  `<span class="todo">`, so a design can make unfinished text stand out, e.g.
  `.todo { color: red; font-weight: bold; }`.

Fonts available to designs without uploading them: Noto Sans, Noto Serif and Noto Sans Mono
(the defaults), Noto CJK and emoji, Open Sans, Source Code Pro, Roboto Flex, Roboto Mono,
Roboto Serif, STIX Two Text, Exo and Arimo. Arial and Helvetica are replaced by Open Sans,
Verdana by Arimo, Times New Roman by STIX Two Text and Courier New by Noto Sans Mono.

## PDF file name

`<meta name="axiom-filename" content="…">` in the head (via `<teleport to="head">`) sets the
file name of the generated PDF; `<prefix>-filename` tags of imported designs work too.

## Preview

The designer renders the template with **preview data** (`report_preview_data`: `report` and
`findings`), so layouts can be checked without a project. Rendering messages (missing fields,
template errors, broken images) are listed next to the preview and when publishing a report.
