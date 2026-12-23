# AXIOM plugins

A plugin is a directory with a `plugin.toml` manifest, found through `PLUGIN_DIRS` and switched
on through the `ENABLED_PLUGINS` setting (names or ids, environment or settings page; restart to
apply). `axiom plugin list|enable|disable|secret|new` manages them from the command line.

| Kind | Runs | Use for |
|------|------|---------|
| static (`backend.kind = "none"`) | browser only | pages that need no server logic |
| `wasm` | WebAssembly module inside AXIOM, sandboxed, with time and memory limits | small integrations, custom API routes, event hooks |
| `sidecar` | your own HTTP service, any language | heavy or long-running work |
| builtin | compiled into AXIOM | first-party plugins: `scanimport`, `numbering`, `mdexport`, `hooks`, `branding` |

## Manifest

```toml
id = "53c38b8f-206b-4f0c-bafe-ecab1063dfa9"   # stable UUID
name = "demoplugin"                           # lowercase letters, digits, underscores
version = "1.0.0"
min_axiom_version = "0.1"

[backend]
kind = "wasm"                    # none | wasm | sidecar
module = "backend/plugin.wasm"   # wasm
# url = "http://myplugin:9000"   # sidecar
allowed_hosts = []               # wasm: hosts reachable with the PDK's HTTP functions
timeout_ms = 5000
memory_max_pages = 1024          # 64 KiB pages

[frontend]
entry = "plugin.js"              # relative to static/
static = "static"

[[configuration]]                # shown in Settings, read with axiom_config_get
id = "PLUGIN_DEMOPLUGIN_GREETING"
type = "string"
default = "Hello"

[hooks]
events = ["project.*", "finding.created"]
```

Events: `project.created`, `project.updated`, `project.finished`, `project.archived`,
`project.deleted`, `finding.created`, `finding.updated`, `finding.deleted`, `section.updated`.
Event JSON: `{type, project_id, object_id, user_id, timestamp, data}`; live edits carry
`data.live = true`.

## Frontend

Files in `static/` are served at `/static/plugins/<id>/`. The entry module's default export
registers pages:

```js
export default function ({ plugin, pluginHelpers }) {
  pluginHelpers.addRoute({
    scope: 'main',                 // or 'project' (page per project, gets route.params.projectId)
    route: { path: 'demo', component: () => pluginHelpers.iframeComponent({ src: 'index.html' }) },
    menu: { title: 'Demo', icon: 'mdi-puzzle-outline' },
  });
}
```

Pages run in an iframe with the AXIOM session; call your API at `/api/plugins/<id>/api/...` and
send the `csrftoken` cookie as `X-CSRFToken` on writes. The content security policy allows only
same-origin scripts: put JavaScript in files, not inline.

To look like the rest of AXIOM, link the shared stylesheet from your page:

```html
<link rel="stylesheet" href="/static/plugin-ui/plugin-ui.css" />
```

It brings the AXIOM fonts and colours and follows the user's light or dark theme (AXIOM sets
`data-theme` on the iframe's `<html>` and keeps it in sync). Corners are square, and the accent
(`--ax-primary`) is a solid field with `--ax-on-primary` text on it, not a text colour. The pixel
face (`--ax-machine`) is for headings and buttons, at 16px or 32px only. Building blocks: `.ax-page` (page
container), `.ax-title`, `.ax-lead`, `.ax-card`, `.ax-row`, `.ax-field` (label + input),
`.ax-check`, `.ax-btn` and `.ax-btn--primary`, `.ax-drop` (file drop area), `.ax-status`
(`.is-ok`, `.is-error`), `.ax-list`, `.ax-muted`. The demo plugin and the builtin "Import scan"
page use it.

## WebAssembly plugins

Build with [extism-pdk](https://github.com/extism/rust-pdk) for `wasm32-unknown-unknown`
(`axiom plugin new <name>` creates a working skeleton; `plugins/demoplugin` shows every feature).

Exports:

* `handle_http(request) -> response` for `/api/plugins/<id>/api/<path>` (logged-in users only).
  Request: `{method, path, query, headers, body, body_base64, user}`; response:
  `{status, headers, body}` (a JSON `body` is sent as JSON). Plugins cannot set cookies or
  security headers.
* `on_event(event)` for subscribed events.

Host functions (strings in and out):

| Function | Purpose |
|----------|---------|
| `axiom_log(level, message)` | write to the AXIOM log |
| `axiom_config_get(id)` | value of one of the plugin's own settings (JSON) |
| `axiom_kv_get(key)`, `axiom_kv_set(key, json)`, `axiom_kv_delete(key)`, `axiom_kv_list(prefix)` | the plugin's private key-value store |
| `axiom_api_call({method, path, body})` | call `/api/v1/...` as the user of the current request, with the same permission checks |

Plugins have no direct database access: everything goes through the key-value store or the API,
so a plugin can never see more than the user it serves.

## Sidecar plugins

AXIOM forwards `/api/plugins/<id>/api/<path>` to `<url>/<path>` and POSTs subscribed events to
`<url>/events` (`{"event": …}`). Users cannot call `/events`, nor paths with `.` or `..` segments,
backslashes or control characters (`400`). Every request carries:

* `X-Axiom-Plugin`, `X-Axiom-Timestamp` (unix seconds), `X-Axiom-Request-Id`
* `X-Axiom-User`: base64 JSON `{id, username, name, is_superuser, is_admin, …}` (empty for events)
* `X-Axiom-Signature-V2`: hex HMAC-SHA256 over these values joined with `"\n"`: `v2`, timestamp,
  request id, method, path, query, hex SHA-256 of the body, `X-Axiom-User`. The path is
  percent-decoded and starts with `/` (without the path of the plugin's `url`); the query is as
  sent, without `?`, and empty when there is none
* `X-Axiom-Signature`: the first version, hex HMAC-SHA256 over
  `timestamp + "\n" + request_id + "\n" + method + "\n" + path + "\n" + X-Axiom-User`. It does
  not protect the query and the body; check `X-Axiom-Signature-V2` instead

The key is printed by `axiom plugin secret <name>`. Reject requests with a wrong signature or an
old timestamp; never trust `X-Axiom-User` without checking the signature. In Python:

```python
message = "\n".join(["v2", h["X-Axiom-Timestamp"], h["X-Axiom-Request-Id"], method, path, query,
                     hashlib.sha256(body).hexdigest(), h["X-Axiom-User"]])
expected = hmac.new(secret.encode(), message.encode(), hashlib.sha256).hexdigest()
ok = hmac.compare_digest(expected, h["X-Axiom-Signature-V2"])
```

## Builtin plugins

* **scanimport**: the project tab "Import scan". Upload one or more scanner exports, review
  the findings they would become, deselect what you do not want and import the rest.

  | Tool | Input | Check id in template tags |
  | --- | --- | --- |
  | Nessus | `.nessus` (v2 XML) | plugin ID |
  | Nmap | XML output (`-oX`) | `open-services` (one finding for all open ports) |
  | Burp Suite | XML issue export | issue type (decimal) |
  | OWASP ZAP | traditional XML or JSON report | alert reference, else plugin id |

  The format is recognised from the content, not the file name. Results of the same check are
  merged into one finding; the hosts, ports or URLs go to *affected components* (e.g.
  `10.0.0.5:443/tcp (www)`, `https://shop.example/search [q parameter]`). Severity comes from
  the scanner (Nessus 0–4, Burp High/Medium/Low/Information, ZAP risk code 0–3) and is
  written to a `severity` field; a CVSS vector is taken when the scanner provides one (Nessus:
  v3, else v4, else v2). Informational results are offered but not selected; results marked
  as false positives in Burp or ZAP are left out.

  Texts come from a finding template when one matches, in this order: a template tagged
  `import:<tool>:<check id>` (e.g. `import:nessus:19506`, `import:zap:10038-1`), then a template
  whose title equals the result's title (tags of the previous importer, `scanimport:…`, are not
  used; retag such templates). The most used template wins. The finding gets the template's
  values in the project language, the scan's affected components, and the scan's CVSS vector and
  severity only when the template has no CVSS vector; it stays linked to the template. Without a
  template the scanner's texts are used: title, summary (Nessus synopsis), description with the
  scanner's evidence per place (first ten; Nmap: a table of the open services and detected
  software), recommendation and references (links, CVE and CWE). Scanner HTML is converted to
  Markdown and escaped, so imported text never contains raw HTML. Values for fields the
  project's design does not have (summary, recommendation, references, affected components) are
  appended to the description; the preview warns when the design has no severity field.

  API below `/api/plugins/<id>/api` (logged-in users with write access to the project):
  `GET formats` lists the tools; `POST projects/<project>/preview` (multipart, one or more
  `file` parts, up to 20 files and 200 MB) returns `files` (tool and count, or the error per
  file), `findings` (`key`, `tool`, `check_id`, `title`, `scanner_title`, `level`,
  `scanner_level`, `cvss`, `affected_components`, `selected`, `suggested_tag`,
  `template: {id, title, matched_by: tag|title, tag}`, `data`) and `warnings`;
  `POST projects/<project>/import` with JSON `{"findings": [{"template": id|null, "data":
  {…}}]}` (preview entries, possibly edited) creates them and answers
  `201 {"created", "findings": [{id, title, template}]}`; the same endpoint with multipart
  files reads and imports the default selection in one step (`include_info=true` adds the
  informational ones). Findings are created through the regular finding service, so history,
  `finding.created` events, webhooks and live editors see them.
* **numbering** (former name `projectnumber`): gives every new project the next number and
  adds it to the project's tags, so it shows in the project list and reaches report templates
  with the other tags. `PLUGIN_NUMBERING_FORMAT` builds the tag (default `#{n}`): `{n}` is the
  number (`{n:03}` pads it to three digits), `{year}`, `{yy}` and `{month}` the creation date,
  e.g. `SB-{year}-{n:03}` → `SB-2026-007`. With the year in the format, numbering restarts every
  year. `PLUGIN_NUMBERING_START` is the lowest number handed out. The counter lives in the
  plugin's key-value store; `GET /api/plugins/<id>/api/projects/<project>` returns a project's
  `{number, tag}`.
* **mdexport** (former name `markdownexport`): the project page "Markdown export".
  `GET /api/plugins/<id>/api/projects/<project>/export` returns a ZIP: `README.md` (overview
  with links), `sections/NN-<id>.md` and `findings/NN-<title>.md` (report order), each with
  YAML front matter (title, status, assignee; findings also severity, CVSS vector and score),
  and the images and files the texts reference in `images/` and `files/`, with the links
  rewritten to them. `?format=md` returns the whole report as one Markdown document instead.
* **hooks** (former name `webhooks`): setting `PLUGIN_HOOKS_ENDPOINTS`, a JSON list of
  `{"url", "events", "secret"}` (`events`: types, prefixes like `finding.*`, `*`, or empty
  for all). Each matching event is POSTed as `{"event", "timestamp", "data": {"project_id",
  "object_id", "user_id", "details"}}` with `X-Axiom-Event`, `X-Axiom-Delivery` and, with a
  secret, `X-Axiom-Signature: sha256=<hex HMAC-SHA256 of the body>`. Deliveries without a 2xx
  answer are retried after 2, 10 and 30 seconds; live edits are sent at most every 30 seconds
  per object. The administration page "Webhooks" edits the endpoints, sends a test event
  (`ping`) and shows the last 200 deliveries (`GET …/deliveries`, `GET …/endpoints`,
  `POST …/test`, superusers in superuser mode).
* **branding** (former name `customizetheme`): the administration page "Branding" (with a
  light and dark preview) for the product name, logo, browser icon (the logo when empty), a
  message on the login page, the default light/dark mode and the accent colour of each mode.
  Settings `PLUGIN_BRANDING_APP_NAME`, `…_LOGO`, `…_FAVICON` (data URLs of images, or paths on
  this server), `…_LOGIN_MESSAGE`, `…_DEFAULT_THEME` (`auto`, `light`, `dark`),
  `…_ACCENT_LIGHT`, `…_ACCENT_DARK` (`#rrggbb`) and `…_COLORS`:
  `{"all": {"colors": {…}}, "light": {"colors": {…}}, "dark": {"colors": {…}}}` for any other
  colour of the interface (`sev-critical` etc.; `risk-critical` is accepted too). Applies to
  everyone, the login page included: the web app reads the public
  `GET /api/plugins/<id>/api/theme` when it loads. Other plugins can theme the app the same
  way by publishing `theme_url` in their frontend settings.

### Former names

The builtins `projectnumber`, `markdownexport`, `webhooks` and `customizetheme` were renamed.
For this release `ENABLED_PLUGINS` still accepts the old names (the plugin starts and a
deprecation warning is logged and shown in `axiom plugin list` and `/api/v1/utils/plugins/`),
and the old settings are still read while the new one is not set:
`PLUGIN_PROJECTNUMBER_PREFIX` (format `<prefix>{n}`), `PLUGIN_WEBHOOKS_WEBHOOKS` and
`PLUGIN_CUSTOMIZETHEME_CONFIG` (as `PLUGIN_BRANDING_COLORS`). `axiom plugin enable` writes the
new name. The old names will stop working in the next release.
