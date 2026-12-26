#!/usr/bin/env python3
"""Write the format parity corpus: archives in the reference platform's export format
(projecttypes/v1+v2, templates/v1+v2, projects/v1+v2, notes/v1), with AXIOM-authored content.

Usage: scripts/make-parity-corpus.py tests/parity/corpus
"""
import base64
import io
import json
import pathlib
import sys
import tarfile

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
T0 = "2025-03-04T10:00:00.000000Z"
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")


def uid(n):
    return f"00000000-0000-4000-8000-{n:012d}"


def write(name, objects, files=()):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for obj in objects:
            data = json.dumps(obj, indent=2, ensure_ascii=False).encode()
            info = tarfile.TarInfo(f"{obj['id']}.json")
            info.size = len(data)
            info.mtime = 1741082400
            tar.addfile(info, io.BytesIO(data))
        for path, data in files:
            info = tarfile.TarInfo(path)
            info.size = len(data)
            info.mtime = 1741082400
            tar.addfile(info, io.BytesIO(data))
    (out / name).write_bytes(buf.getvalue())


def f(id, type, label, origin="custom", **kw):
    d = {"id": id, "type": type, "label": label, "origin": origin, "default": None, "required": False, "help_text": None}
    if type in ("string", "markdown"):
        d["spellcheck"] = type == "markdown"
    d.update(kw)
    return d


FINDING_FIELDS = [
    f("title", "string", "Title", "core", default="New finding", required=True, spellcheck=False),
    f("cvss", "cvss", "CVSS", "predefined", default="n/a", cvss_version=None),
    f("cwe", "cwe", "CWE"),
    f("summary", "markdown", "Summary", "predefined", required=True),
    f("description", "markdown", "Description", "predefined"),
    f("recommendation", "markdown", "Recommendation", "predefined"),
    f("affected_components", "list", "Affected components", "predefined", items=f("", "string", "Component", "predefined", spellcheck=False)),
    f("references", "list", "References", "predefined", items=f("", "string", "Reference", "predefined", spellcheck=False)),
    f("retest_status", "enum", "Re-test status", "predefined", choices=[{"value": "open", "label": "Open"}, {"value": "resolved", "label": "Resolved"}, {"value": "partial", "label": "Partially resolved"}]),
    f("exploitability", "combobox", "Exploitability", suggestions=["Easy", "Medium", "Hard"], spellcheck=False),
    f("discovered", "date", "Discovered"),
    f("effort_days", "number", "Fix effort (days)", default=1),
    f("verified", "boolean", "Verified", default=False),
    f("owner", "user", "Owner"),
    f("evidence", "object", "Evidence", properties=[f("request", "markdown", "Request"), f("response", "markdown", "Response"), f("port", "number", "Port")]),
    f("raw", "json", "Raw scanner data", schema={"type": "object"}),
]

SECTIONS = [
    {"id": "executive_summary", "label": "Executive Summary", "fields": [
        f("title", "string", "Report title", "core", default="Penetration Test Report", required=True, spellcheck=False),
        f("executive_summary", "markdown", "Executive summary", required=True),
    ]},
    {"id": "scope", "label": "Scope", "fields": [
        f("scope", "markdown", "Scope"),
        f("targets", "list", "Targets", items=f("", "object", "Target", properties=[f("host", "string", "Host", spellcheck=False), f("note", "string", "Note")])),
        f("test_window", "object", "Test window", properties=[f("start", "date", "Start"), f("end", "date", "End")]),
    ]},
    {"id": "appendix", "label": "Appendix", "fields": [f("appendix", "markdown", "Appendix")]},
]

TEMPLATE = """<section id="cover"><h1>{{ report.title }}</h1><p>{{ report.customer }}</p></section>
<pagebreak />
<section><h2>Executive Summary</h2><markdown :text="report.executive_summary" /></section>
<section v-for="finding in findings" :key="finding.id">
  <h2 :id="finding.id">{{ finding.title }}</h2>
  <p>CVSS {{ finding.cvss.score }} ({{ finding.cvss.level }})</p>
  <markdown :text="finding.description" />
</section>
"""
STYLES = "@page { size: A4; margin: 2cm; } h1 { color: #1a4d8f; } @import '/assets/name/corpus-logo.png';\n"


def design_v2(n, name):
    return {
        "format": "projecttypes/v2", "id": uid(n), "created": T0, "updated": T0,
        "name": name, "language": "en-US", "status": "finished", "tags": ["parity", "corpus"],
        "report_sections": SECTIONS, "finding_fields": FINDING_FIELDS,
        "finding_ordering": [{"field": "cvss", "order": "desc"}, {"field": "title", "order": "asc"}],
        "finding_grouping": None,
        "default_notes": [
            {"id": uid(n * 10 + 1), "parent": None, "order": 1, "checked": None, "icon_emoji": "🗂️", "title": "Engagement", "text": "Contacts, VPN, test accounts."},
            {"id": uid(n * 10 + 2), "parent": uid(n * 10 + 1), "order": 1, "checked": False, "icon_emoji": None, "title": "Kick-off done", "text": ""},
        ],
        "report_template": TEMPLATE, "report_styles": STYLES,
        "report_preview_data": {"report": {"title": "Preview report", "executive_summary": "Preview **summary**."}, "findings": [{"id": uid(999), "title": "Preview finding", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}]},
        "assets": [{"id": uid(n * 10 + 5), "created": T0, "updated": T0, "name": "corpus-logo.png"}],
    }


# Designs: current format and the legacy dict-based field format.
d2 = design_v2(1, "Corpus Design v2")
write("design-v2.tar.gz", [d2], [(f"{d2['id']}-assets/corpus-logo.png", PNG)])

legacy_report = {"title": {"type": "string", "label": "Report title", "origin": "core", "default": "Report", "required": True, "spellcheck": False},
                 "summary": {"type": "markdown", "label": "Summary", "origin": "custom", "default": None, "required": False, "spellcheck": True}}
legacy_finding = {"title": {"type": "string", "label": "Title", "origin": "core", "default": "Finding", "required": True, "spellcheck": False},
                  "cvss": {"type": "cvss", "label": "CVSS", "origin": "core", "default": "n/a", "required": True},
                  "description": {"type": "markdown", "label": "Description", "origin": "predefined", "default": None, "required": False, "spellcheck": True},
                  "ports": {"type": "list", "label": "Ports", "origin": "custom", "default": None, "required": False, "items": {"type": "number", "label": "Port", "origin": "custom", "default": None, "required": False}}}
d1 = {"format": "projecttypes/v1", "id": uid(2), "created": T0, "updated": T0, "name": "Corpus Design v1 (legacy)", "language": "de-DE", "status": "in-progress", "tags": [],
      "report_fields": legacy_report, "report_sections": [{"id": "main", "label": "Main", "fields": ["title", "summary"]}],
      "finding_fields": legacy_finding, "finding_field_order": ["title", "cvss", "description", "ports"], "finding_ordering": [{"field": "title", "order": "asc"}],
      "default_notes": [], "report_template": "<h1>{{ report.title }}</h1>", "report_styles": "", "report_preview_data": {}, "assets": []}
write("design-v1.tar.gz", [d1])

# Templates.
t2 = {"format": "templates/v2", "id": uid(3), "created": T0, "updated": T0, "tags": ["web", "injection", "corpus"],
      "translations": [
          {"id": uid(31), "created": T0, "updated": T0, "is_main": True, "language": "en-US", "status": "finished",
           "data": {"title": "Reflected cross-site scripting", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", "cwe": "CWE-79",
                    "summary": "User input is reflected without encoding.", "description": "The parameter `q` is echoed into the page.\n\n![Proof](/images/name/xss-proof.png)",
                    "recommendation": "Encode output for its context.", "references": ["https://owasp.org/www-community/attacks/xss/"]}},
          {"id": uid(32), "created": T0, "updated": T0, "is_main": False, "language": "de-DE", "status": "in-progress",
           "data": {"title": "Reflektiertes Cross-Site-Scripting", "summary": "Benutzereingaben werden ohne Kodierung ausgegeben."}},
      ],
      "images": [{"id": uid(35), "created": T0, "updated": T0, "name": "xss-proof.png"}]}
t1 = {"format": "templates/v1", "id": uid(4), "created": T0, "updated": T0, "tags": ["legacy"], "language": "en-US", "status": "finished",
      "data": {"title": "Missing security headers", "cvss": "n/a", "description": "No `Strict-Transport-Security` header."}}
write("templates.tar.gz", [t2, t1], [(f"{t2['id']}-images/xss-proof.png", PNG)])

# Projects.
F1, F2 = uid(51), uid(52)
p2 = {"format": "projects/v2", "id": uid(5), "created": T0, "updated": T0, "name": "Corpus project v2", "language": "en-US", "tags": ["corpus", "web"], "override_finding_order": False,
      "report_data": {"title": "ACME Web Application Test", "executive_summary": "Two findings, one **high**.\n\nSee ![scope](/images/name/network.png).",
                      "scope": "https://app.acme.test", "targets": [{"host": "app.acme.test", "note": "production"}, {"host": "api.acme.test", "note": None}],
                      "test_window": {"start": "2025-03-01", "end": "2025-03-04"}, "appendix": "Tools: curl, a browser.", "unknown_legacy_key": "kept as is"},
      "members": [{"id": uid(90), "email": "former-tester@example.test", "username": "former-tester", "name": "Former Tester", "roles": ["pentester"]}],
      "project_type": design_v2(6, "Corpus project design"),
      "sections": [{"id": s["id"], "created": T0, "updated": T0, "assignee": None, "status": st} for s, st in zip(SECTIONS, ["finished", "in-progress", "in-progress"])],
      "findings": [
          {"id": F1, "created": T0, "updated": T0, "assignee": None, "status": "finished", "template": uid(3), "order": 1,
           "data": {"title": "Reflected cross-site scripting", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", "cwe": "CWE-79", "summary": "Reflected input.",
                    "description": "Payload `<svg onload=alert(1)>`.", "recommendation": "Encode output.", "affected_components": ["https://app.acme.test/search"],
                    "references": [], "retest_status": "open", "exploitability": "Easy", "discovered": "2025-03-02", "effort_days": 0.5, "verified": True, "owner": None,
                    "evidence": {"request": "GET /search?q=%3Csvg%3E", "response": "200 OK", "port": 443}, "raw": {"scanner": "manual", "confidence": 0.9}}},
          {"id": F2, "created": T0, "updated": T0, "assignee": None, "status": "in-progress", "template": None, "order": 2,
           "data": {"title": "Verbose server banner", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:L/I:N/A:N", "summary": "Version disclosed.", "affected_components": ["api.acme.test:443"],
                    "references": ["https://cwe.mitre.org/data/definitions/200.html"], "retest_status": None, "verified": False, "evidence": {"port": 443}}},
      ],
      "notes": [
          {"id": uid(61), "created": T0, "updated": T0, "type": "text", "title": "Recon", "text": "nmap output:\n\n```\n443/tcp open https\n```\n\n[raw](/files/name/scan.txt)", "checked": None, "icon_emoji": "🔎", "order": 1, "parent": None, "excalidraw_data": None, "assignee": None},
          {"id": uid(62), "created": T0, "updated": T0, "type": "text", "title": "Verify XSS in IE mode", "text": "", "checked": True, "icon_emoji": None, "order": 1, "parent": uid(61), "excalidraw_data": None, "assignee": None},
          {"id": uid(63), "created": T0, "updated": T0, "type": "excalidraw", "title": "Network sketch", "text": "", "checked": None, "icon_emoji": None, "order": 2, "parent": None,
           "excalidraw_data": {"elements": [{"id": "rect1", "type": "rectangle", "x": 10, "y": 10, "width": 100, "height": 50, "version": 3, "versionNonce": 42, "isDeleted": False}]}, "assignee": None},
      ],
      "images": [{"id": uid(71), "created": T0, "updated": T0, "name": "network.png"}],
      "files": [{"id": uid(72), "created": T0, "updated": T0, "name": "scan.txt"}],
      "comments": [{"id": uid(81), "created": T0, "updated": T0, "user": None, "path": f"findings.{F1}.data.description", "text_range": {"from": 0, "to": 7},
                    "text_original": "Payload", "text": "Add the exact request.", "answers": [{"id": uid(82), "created": T0, "updated": T0, "user": None, "text": "Done."}]}]}
write("project-v2.tar.gz", [p2], [(f"{p2['id']}-images/network.png", PNG), (f"{p2['id']}-files/scan.txt", b"443/tcp open https\n"),
                                  (f"{p2['project_type']['id']}-assets/corpus-logo.png", PNG)])

p1 = {"format": "projects/v1", "id": uid(7), "created": T0, "updated": T0, "name": "Corpus project v1 (legacy)", "language": "de-DE", "tags": [],
      "pentesters": [{"id": uid(91), "username": "legacy-user", "name": "Legacy User", "roles": ["lead"]}],
      "project_type": {**d1, "id": uid(8)},
      "report_data": {"title": "Alter Bericht", "summary": "Kurz."},
      "sections": [{"id": "main", "created": T0, "updated": T0, "assignee": None, "status": "in-progress"}],
      "findings": [{"id": uid(75), "created": T0, "updated": T0, "assignee": None, "status": "in-progress", "template": None, "order": 1,
                    "data": {"title": "Offene Ports", "cvss": "n/a", "description": "Viele.", "ports": [22, 80, 443]}}],
      "images": []}
write("project-v1.tar.gz", [p1])

# Notes.
n1 = {"format": "notes/v1", "id": uid(9),
      "notes": [{"id": uid(95), "created": T0, "updated": T0, "type": "text", "title": "Personal checklist", "text": "![logo](/images/name/corpus-logo.png)", "checked": None, "icon_emoji": "✅", "order": 1, "parent": None, "excalidraw_data": None},
                {"id": uid(96), "created": T0, "updated": T0, "type": "text", "title": "Report written", "text": "", "checked": False, "icon_emoji": None, "order": 1, "parent": uid(95), "excalidraw_data": None}],
      "images": [{"id": uid(97), "created": T0, "updated": T0, "name": "corpus-logo.png"}], "files": []}
write("notes.tar.gz", [n1], [(f"{n1['id']}-images/corpus-logo.png", PNG)])
print("written:", ", ".join(sorted(p.name for p in out.glob("*.tar.gz"))))
