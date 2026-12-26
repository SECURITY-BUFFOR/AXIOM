# Starter content

Shipped with AXIOM and loaded with `axiom seed` (or on the first start by `deploy/install.sh`):

* `axiom-standard/`: the design "AXIOM Standard Report" (`design.json` with fields, sections and
  preview data, `template.html`, `styles.css`): cover, contents, management summary with a
  severity chart and finding table, scope and approach, rating scale, one page per finding,
  appendix.
* `finding-templates.json`: common findings (web, authentication, infrastructure) in English,
  tagged `axiom-starter`.

All of it is original AXIOM content under the project licence. Change it freely: `axiom seed`
only adds what is missing (by name for the design, by tag for templates) and never overwrites.
