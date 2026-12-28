# Starter content

Shipped with AXIOM and loaded with `axiom seed` (or on the first start by `deploy/install.sh`):

* `security-buffor-report/`: the design "Security Buffor Penetration Test Report" (`design.json`
  with fields, sections and preview data, `template.html`, `styles.css`, `assets/`): cover,
  contents, document control, executive summary, test results with a severity chart, attack
  walkthrough, one page per finding, remediation summary, severity ratings, appendix.
  An example of the PDF is on <https://axiom.securitybuffor.com/designs/>.
* `finding-templates.json`: common findings (web, authentication, infrastructure) in English,
  tagged `axiom-starter`.

The name and website on the pages are fields of the report (`company_name`, `company_website` in
the section "Meta"): change their default values in the design once, and every new report carries
your company. The pictures in `assets/` can be replaced under the same names.

All of it is original AXIOM content under the project licence, except for the fonts in
`security-buffor-report/assets/`: IBM Plex is under the SIL Open Font License 1.1, "Web437 IBM VGA"
by VileR (int10h.org) under CC BY-SA 4.0.

Change it freely: `axiom seed` only adds what is missing (by name for the design, by tag for
templates) and never overwrites. An instance that was set up with the earlier "AXIOM Standard
Report" keeps it and gets the new design beside it.
