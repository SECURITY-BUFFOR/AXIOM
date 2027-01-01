# Changelog

All notable changes are listed here. Versions follow [semantic versioning](https://semver.org/).

## [Unreleased]

## [1.2.1] - 2027-01-01

### Changed
- The demo plugin is no longer part of an installation or of the release. Whoever writes plugins
  finds it, with its source, at
  [axiom.securitybuffor.com](https://axiom.securitybuffor.com/docs/plugins/demo/).

### Fixed
- A picture that cannot be loaded is always named when a report is made. On a busy server the
  warning could be missing.

## [1.2.0] - 2027-01-01

### Security
- Sign-in: links to reset a password go only to the address that is stored for the account, and
  end when it changes. Single sign-on ignores an email address that the provider itself calls
  unverified, tells identities apart that differ only in upper and lower case, and confirms who
  somebody is only when the provider asked. Backup codes no longer count as a second factor of
  their own, and the code that registered an authenticator app does not sign in once more.
- Sessions that ended stay ended, and rights that were taken away do not come back with a request
  that was still on its way. Live connections end with the session, token, link or administrator
  mode they were opened with.
- Archiving keys and links to sign-in providers need a confirmed identity, and are deleted only
  after a question. Withdrawn and expired OpenPGP keys are not used.
- The browser that makes reports no longer gets the settings and keys of the server, and where its
  own sandbox cannot run (the normal case in Docker) it has no network. Messages about reports name
  a reference instead of addresses and paths of the server.
- A scan file, an archive, a live message, a search or a text in a report can no longer stop the
  server or the reports of everybody.
- Assistant: it stops when the account, the model or the assistant itself is switched off, and
  works with the rights the user has at that moment. Text of a project reaches the model as data,
  not as words of the user, and the assistant cannot write its own instructions. Chats about a
  project are not shown to users who may not see it any more. Calls to a model server do not
  follow redirects.
- Shared notes: passwords are counted before they are compared, files come only from notes that are
  shared, only who may share releases files, and visitors do not learn the ids of members or see
  notes that were moved out.
- Pixelate leaves nothing of the picture under it. Uploaded photos lose what they tell about the
  place and the camera. HTML in a text cannot lay a link over the application any more.
- The path of webhook addresses, often a password, is no longer in the log of the server or the
  list of deliveries; older entries are cleaned. Plugins may set only settings of their own.
- Updates also renew Chromium, the system libraries, PostgreSQL 16, Redis 7 and the proxy. Until
  now they stayed as on the day of the installation. Every release is checked for libraries with
  known holes.
- Behind TLS AXIOM sends HSTS. Without a proxy, visitors can no longer choose the address that the
  limit of sign-ins counts (new installations; in an old one without a proxy set
  `USE_X_FORWARDED_FOR=false`). The containers run without extra rights, and git ignores backups
  and copies of `app.env`.
- The audit log has the old and the new values of changed accounts, and entries for changed keys,
  second factors, notices and settings, refused single sign-on and Markdown exports.

### Added
- **About**, at the bottom of the navigation, leads to the documentation and to who made AXIOM.

### Fixed
- Saving: text that was typed while the connection was away, next to a refused change, or right
  before a page was left is saved, or you are asked. Two people who change different things on the
  overview of a project, a group or a user no longer undo each other. Undo and uploads stay in the
  note or finding where they began, and drawings are sent again after a lost connection.
- A finished project takes no change that was still waiting. Locks of designs and templates are
  given back and taken over, and who may only read sees so.
- A project follows the fields of its own design. Values that do not fit are kept and come back
  with a field they fit.
- Archives have everything the project had, are read back before the project goes, and can be
  restored whatever the limits for imports are.
- Backups can be restored on a server with another `SECRET_KEY`, made by an older version, and
  after a failed update. A file that is missing is counted and reported. Encryption keys are
  compared before a restore changes anything.
- Copies of projects, templates and findings keep their pictures when the original loses them, and
  a copy that failed leaves nothing behind.
- History: each person has their own entries, translations have theirs, and it stays known who
  created something. Comments stay with their text, also when the field moves to another section.
- Reports: when `{{ … }}` in a text fails, as in a payload, the text stays as it was written, and
  the check before publishing opens the finding or section instead of blaming the design. Footnotes
  with several paragraphs, lists or code are complete. Pictures whose names have blanks, brackets
  or special letters are in the PDF and in the preview; photos stand upright, and TIFF pictures are
  shown. A chart that is too large is named.
- The list of findings, the report and the checks sort, group and score alike. CVSS 2.0 scores are
  never below 0. Words such as MASTODON are not marked as to-do.
- Texts from imports and other programs with the line breaks of Windows can be edited and are
  saved.
- Scan import: different issues of Burp extensions and own ZAP rules with the same number stay
  separate findings; passed and failed Nessus compliance checks are kept apart; files in other
  encodings are read; what does not fit the design goes into another field or is named before the
  import; an import creates all findings of an entry or none.
- Assistant: a chat with a current Claude model goes on after switching between Ask and Agent and
  after changes to the project; chats with DeepSeek and Mistral go on after tool calls. Stop is
  reliable. Answers that break off are recognised, long notes are read to the end, and a chat that
  is too long for the model says so.
- Plugins: webhooks arrive in order, also after a failed attempt, and survive a restart. Events of
  the background worker reach plugins. Project numbers have no gaps after errors. A Markdown
  export does not fail when a picture is missing.
- Signing in leads back to the page you came from, also with single sign-on. A server that does
  not answer no longer looks like being signed out; lists say when they could not be loaded.
  Working in AXIOM keeps the session, and right passwords do not use up the attempts of an account.
- "Ready to publish" appears only when the checks have run. A link to shared notes can be closed
  after the project was finished.
- Questions that ask for a name ask for it each time, and say what went wrong. A new API token is
  shown once only. The field for a code opens the keyboard with letters for backup codes. The bell
  shows the newest 100 notifications.
- Users, designs and templates are found completely: designs by a part of a tag, pages of the audit
  log without repeated entries, and a damaged project does not stop the search.
- Stopping AXIOM takes a few seconds: open editors are told, the worker finishes its task, and a
  task that had to be cut runs again at once.
- Updates: the alert about a new version and `deploy/update.sh` name the command that installs it,
  also for installations from images. Before, the script said "Updated" and changed nothing. An
  update also brings the files in `deploy` of the new version, leaves the settings alone when an
  image does not exist, and says how to go back when it fails.
- The installer refuses a database of another installation, a port that is taken and a name with a
  port, and installs from the archive of a release. `ALLOWED_HOSTS` with a port no longer stops
  uploads and live editing, and the password of the database may have any character.

### Changed
- A setting that cannot be used, and encryption keys without one that new data can be encrypted
  with, stop the start with a message. Until now they were ignored. `axiom check` shows it before.
- Reports are made side by side. When more than 32 reports wait, or one waits for more than two
  minutes, AXIOM says that the server is busy.
- Large archives, lists of templates, searches and uploads no longer hold up others, and a few
  connections to the database are enough; AXIOM opens at least three.
- Projects, designs, templates and users open with the keyboard, and notes have their menu on
  Shift+F10.
- The order of groups in a design can be chosen; groups by CVSS begin with "Critical".
- New fields of a design cannot have ids that AXIOM uses itself: `id`, `created`, `language`,
  `tags`, `findings` in the report; `id`, `created`, `order`, `data` in findings.
- The assistant asks one question at a time.
- The format of project numbers must contain `{n}`.
- `deploy/install.sh --keys <old app.env>` installs on a new server with the keys that the backup
  needs.
- Updating needs Docker 25 or newer, as installing does. Building from source needs Rust 1.97.

### Development
- `scripts/e2e.sh` runs the browser tests with a server and a database of their own.
- Development commands leave an installation in the same folder alone.
- The pipeline runs `cargo deny` and `npm audit`, and a release waits for them.

## [1.1.0] - 2026-12-30

### Interface
- New look: black, white and one accent, square corners, no shadows. The top bar, navigation and
  project tabs are black in both modes; the page is white in light and black in dark mode. IBM VGA
  for navigation, headings and buttons, IBM Plex for everything you write and read. The accent
  marks what is current, selected or the main action; other strong colours only show severity.
- Severity colours are the same in light and dark mode, and text on any coloured field (also on
  colours set by the branding plugin) is black or white, whichever can be read.
- Sign-in, password and "not found" pages show the AXIOM computer in typed characters. An
  instance with its own logo shows the logo instead.
- Phones: the report outline and the note list use the whole screen, and what you open replaces
  them until you go back.
- Top bar with breadcrumbs, notifications, personal notes and an account menu; the navigation
  collapses to an icon rail and groups administration pages.
- Project header with tabs and the number of findings per severity.
- Reporting sidebar: filter, findings in the design's order and groups with the score on its
  severity colour and the whole title, manual order by drag and drop, resizable width.
- Markdown editor: formatting toolbar (bold, italic, lists, checklists, quotes, code, tables,
  links, finding references, images, undo/redo), shortcuts (Ctrl+B/I/E/K, Ctrl+Alt+M to
  comment), Write/Split/Preview remembered between fields, full screen. The text cursor and
  selection are now visible in the dark theme.
- Notes: drag and drop in the tree, dropping to the right nests a note under the one above;
  Alt+arrow keys move, indent and outdent; expanded state is remembered; filter; tick
  checkboxes in the tree; icon picker; resizable sidebar.

### Projects and collaboration
- User groups: add a group to a project and its users are members while they are in the group
  (with the group's roles added to their own); managed under Administration → Groups.
- Fieldwork tab: project working files in folders with upload (files, folders, drag and drop
  from the desktop, progress), rename, move, delete, image preview and `.tar.gz` download;
  encrypted, included in backups and in full exports (archiving).
- Image editor for report images: crop, rotate, boxes, ellipses, arrows, pen, text, highlight,
  pixelate and black-out; saves a new image and updates the reference.
- Finding templates: choose the design whose finding fields are shown; hide optional fields.
- Markdown fields open in split view, use the full page width and can be resized.
- Opening the notes page no longer jumps back to the first note when someone else adds a note.
- Browser tests with two people editing the same finding and notes at the same time.

### Design and administration pages
- PDF designer: full-height editor and preview side by side (resizable); HTML, CSS and JSON
  code editors with highlighting, folding, completion and lint (template errors from the Vue
  compiler, CSS syntax errors, references to missing assets); preview data edited as fields
  (report sections and sample findings) or as JSON; assets as a thumbnail grid.
- PDF preview: auto-refresh switch, problem summary, collapsible messages.
- Publish: readiness summary, grouped checks that open the field, password generator and copy,
  full-height preview.
- Design header with tabs and breadcrumbs; General page with design facts.
- Notices, background tasks, backup and audit log redesigned; dialogs, menus and tooltips use
  the app's type.
- Plugin pages: shared stylesheet `/static/plugin-ui/plugin-ui.css` that follows the app's
  theme; builtin "Import scan" and "Markdown export" pages rebuilt on it.
- Fixed: reloading an administration page (`/admin/…`) or a plugin page showed "not found";
  design assets did not list in the designer; a new note could briefly show the previous note.

### Scan import, branding and to-dos
- Scan import rewritten: reads Nessus (`.nessus`), Nmap (XML), Burp Suite (XML issue
  export) and OWASP ZAP (XML or JSON report), several files at once; merges the results of a
  check into one finding with every affected host or URL (Nmap: one finding listing the open
  services); shows a preview to deselect from before importing. Finding templates tagged
  `import:<tool>:<check id>` (former `scanimport:…` tags must be renamed) or with the same
  title provide the texts and stay linked; otherwise the scanner's texts are used.
  Import as notes, template variables and the OpenVAS, Qualys, Prowler, ScoutSuite and SSLyze
  readers were dropped. API: `GET …/formats`, `POST …/projects/<id>/preview` (multipart) and
  `POST …/projects/<id>/import` replace `importers`, `parse` and `create` ([Plugins](https://axiom.securitybuffor.com/docs/plugins/writing/)).
  The builtin has a new plugin id; enable it by its name `scanimport`.
- New builtin plugin **branding**: Branding page for the product name, logo, login
  message, default appearance and light/dark colours, applied everywhere including the login
  page.
- To-do markers (`TODO`, `ToDo`, `TO-DO`, `To-Do`) are highlighted in red in markdown fields,
  text fields and the preview, and render as `<span class="todo">` in reports.

### AI assistant
- New set of tools: outline, open an item, search the project, find and read finding
  templates, read a guide, keep a plan, ask a question, hand reading work to a helper and have
  images described (when a vision model is configured); in Agent mode also create findings and
  notes, set a field and replace a passage of text. Tool calls are shown with readable labels
  in the chat. See [AI assistant](https://axiom.securitybuffor.com/docs/ai-assistant/).
- Project instructions: a top-level note titled "Assistant instructions" is added to every
  chat of the project; its sub-notes are guides the assistant can read. These notes are not
  shown to the assistant as ordinary notes.
- Field changes by the assistant are made under the project's editing lock, so an edit made
  at the same time in the editor or by another run is not overwritten.
- The API refuses chats with 403 `ai_disabled` when the assistant is switched off or no model
  is configured, and Agent mode with 403 `agent_not_allowed` without write access to the
  project (finished projects offer Ask only).
- A test model for trying the assistant without a provider: `scripts/mock-llm.py`.

### Audit log
- Events have dotted codes grouped by area (`auth.sign_in.failed`, `project.member.added`,
  `share.link.created`, …) and readable names; the audit log page filters by event or area.
  `GET /api/v1/utils/auditlog/?type=` accepts a code or a whole area (`project`) and
  answers 400 for unknown values. Entries carry `actor_name` and a `subject` (`type`, `id`,
  `name`), so they stay readable after the account or object is gone. Entries written by
  earlier versions keep their old codes.
- Note share links are audited (created, changed, revoked, locked after failed passwords).

### Rendering
- Base report styles match the design format exactly (root font size, spacing, table borders,
  heading/appendix/figure/table numbering, reference text), so imported designs render the
  same page for page.
- `{{ … }}` expressions inside markdown fields see the report data again (`report`,
  `finding_stats`, …); they were undefined in production builds.
- `<comma-and-join>` and `<ref>` no longer add stray spaces.
- Markdown links to `#anchors` render as references (plain text) like in the design format.
- The WeasyPrint sidecar was rewritten: it lays out several documents at once
  (`PDF_SIDECAR_WORKERS`, default 3) and rejects requests above `PDF_SIDECAR_MAX_REQUEST_MB`
  (default 256); its Python dependencies are pinned. Rebuild the sidecar image when updating.
- Concurrent PDF renders no longer fail: each Chromium run gets its own profile directory.
- The PDF image ships the fonts designs commonly use (Source Code Pro, Open Sans, Roboto Flex,
  Roboto Mono, Roboto Serif, STIX Two Text, Exo, Arimo), pinned and checksum-verified, plus
  substitutes for Arial, Helvetica, Verdana, Times New Roman and Courier New.

### Security
- Limits on password guessing (10 attempts per username and client address in 15 minutes, 100
  per username from all addresses) and on password-reset emails (5 per address and hour). The
  client address comes from the reverse proxy's `X-Forwarded-For` with
  `USE_X_FORWARDED_FOR=true` (set by the installer and updater).
- Image uploads: decoding is limited in size (decompression bombs) and in how many run at once.
- Scripts with an API token (`Authorization: Bearer`) can upload files and import archives: those
  requests no longer need a CSRF token; examples in [REST API](https://axiom.securitybuffor.com/docs/api/).
- Security updates of dependencies: lettre (SMTP injection and spoofed replies), wasmtime
  (plugin sandbox crashes and memory growth), cookie and url.
- A small JSON request, also without signing in, could end the server process
  (RUSTSEC-2026-0650): serde_json is updated.
- Files uploaded by users cannot run scripts in AXIOM any more: an HTML or SVG design asset opened
  in the browser ran with the rights of whoever opened it. Raster images and fonts still open,
  everything else downloads.
- Scan import: text from scanned hosts is no longer evaluated as template code in reports, and
  files with extremely nested XML or lists are refused or flattened instead of ending the server.
- Markdown: an escaped brace (`\{`) never starts an attribute block, and attribute blocks do not
  accept template directives (`v-…`).
- Changing one's own username or email address, and user managers setting their own password or
  linking a sign-in identity to their own account, needs a recent sign-in and cannot be done with
  an API token. The profile page saves username and email with a button.
- Second factors: parallel requests can no longer use a code twice or get more than the 30 tries
  after which an account locks.
- Sidecar plugins: users cannot reach `/events` or paths that are rewritten on the way (`..`), and
  the new `X-Axiom-Signature-V2` also covers query and body. `X-Axiom-Signature` is still sent;
  see [Plugins](https://axiom.securitybuffor.com/docs/plugins/writing/).
- `axiom keygen` writes ENCRYPTION_KEYS in single quotes so `.env` readers keep it intact; a
  `.env` that cannot be parsed now stops the server instead of being ignored.

### Behaviour changes
- Chat API: open questions from the assistant now have `interrupt_type` `question`.
- Built-in plugins have new names: `numbering` (was `projectnumber`), `mdexport`
  (`markdownexport`), `hooks` (`webhooks`) and `branding` (`customizetheme`). The old names
  still enable them for this release, with a warning in the log, and the old settings
  `PLUGIN_PROJECTNUMBER_PREFIX`, `PLUGIN_WEBHOOKS_WEBHOOKS` and `PLUGIN_CUSTOMIZETHEME_CONFIG`
  are read while the new ones are unset. Plugins named by their old id (UUID) in
  `ENABLED_PLUGINS` are not recognised; use the names. `ENABLED_PLUGINS` defaults to
  `["scanimport","mdexport"]`. See [Switch plugins on](https://axiom.securitybuffor.com/docs/plugins/installing/).
- New static settings `IMPORT_MAX_ENTRIES`, `IMPORT_MAX_UNPACKED_SIZE` and
  `IMPORT_MAX_JSON_SIZE` limit uploaded archives (designs, templates, projects, notes).
- `REMOTE_USER_AUTH_ENABLED` and `REMOTE_USER_AUTH_HEADER` can be changed on the settings page.
- The public settings no longer report a licence edition, and `/api/v1/utils/license/` is gone.
- "Run now" on the Tasks page works without a separate `axiom worker`: when no worker is
  running, the task runs in the server process instead of staying "running".
- Texts saved through the REST API (section and finding fields, notes, finding templates) are
  stored with `\n` line breaks; `\r\n` is converted, so live editing of such fields no longer
  forces a reload.
- Project search confirms each match against the decrypted text (no more unrelated projects in
  the results).
- Notes PDF export works with the WeasyPrint service.
- Fieldwork file and folder names are unique per folder regardless of case.
- Restoring an archived project no longer adds the restoring user as a member.
- Report rendering: attributes on `<table-of-contents>`, `<list-of-figures>` and
  `<list-of-tables>` (for example `id="toc"`) are kept on a wrapping element, so design styles
  such as `#toc li` apply; charts load the fonts named in their configuration before drawing
  and are laid out at 50 px per cm and drawn at three times that resolution (a 16 × 6 cm chart
  becomes a 2400 × 900 image); references to headings with their own text (markdown links
  `[text](#heading)`) show only that text, without the heading number. No more "Resource not
  found /favicon.ico" warning in render messages.
- The project header's finding count and severity bar follow findings added or changed
  elsewhere (assistant, scan import, other people) on every project page, without reloading.
- Settings page: plugin settings are titled with the plugin's name, and labels keep
  abbreviations (AI, PDF, OIDC, OAuth).
- Data that cannot be decrypted (for example sealed with a key missing from `ENCRYPTION_KEYS`)
  is now reported in the server log, not only as a `crypto` error response.
- Public note share pages no longer ask for the signed-in user (no 401 in the browser console).

### Installation
- `deploy/install.sh --proxy` sets up HTTPS in front of AXIOM (Caddy, in `deploy/proxy`) with your
  certificate, an example one or Let's Encrypt. Without `--proxy` nothing changes. See
  [HTTPS and certificates](https://axiom.securitybuffor.com/docs/setup/https/).
- `deploy/install.sh` reads the first superuser from `AXIOM_ADMIN` and `AXIOM_PASSWORD` and the
  project name from `COMPOSE_PROJECT_NAME`, if they are set.
- `deploy/install.sh` checks Docker before it asks or writes anything (25 or newer, with its Compose
  and buildx plugins) and offers to install Docker's own packages. It asks for the host name when
  `--host` is missing, says how computers find that name, and can run again after a failed build.
- Plugins of your own go into the folder `plugins`, and `ENABLED_PLUGINS` in `deploy/app.env` switches
  them on with the next `docker compose up -d`. The log names a plugin in that line that AXIOM does
  not find. Images built from source no longer contain such plugins (see `.dockerignore`): the
  containers read the folder itself. A sidecar plugin can bring its key (`secret`) and the fingerprint
  of its server's certificate (`pin`) in `plugin.toml`. See
  [Switch plugins on](https://axiom.securitybuffor.com/docs/plugins/installing/).
- Superusers see an alert when a new version is out, with the command that updates the server. The
  task `check_updates` asks GitHub once a day and sends nothing about the server; `UPDATE_CHECK=false`
  in `deploy/app.env` switches it off.
- `--help` of `deploy/install.sh` and `deploy/update.sh` works from every folder.
- Images for amd64 and arm64 at `ghcr.io/security-buffor/axiom` and `axiom-pdf`. With `--image`, `deploy/install.sh` and
  `deploy/update.sh` use them instead of building.

### Documentation
- The documentation is now at [axiom.securitybuffor.com/docs](https://axiom.securitybuffor.com/docs/). The folder `docs` is gone.

### Development
- `scripts/dev.sh` starts the development environment (Postgres, Redis and the PDF renderer in
  Docker, server and worker) with settings in `deploy/dev.env`.
- `scripts/install-test.sh` tests the installer, the proxy and an update in Docker.
- `scripts/test.sh` runs the checks and all Rust tests with a database, Redis and PDF service of its own, and GitHub runs it
  for every change.

## [1.0.0] - 2026-11-16

First release: a pentest reporting platform written in Rust, without a licence server. Report
designs and the REST API are compatible with SysReptor.

### Reporting
- Projects, report sections and findings with typed fields (string, markdown, CVSS, CWE, date,
  number, boolean, enum, combobox, user, JSON, nested objects and lists), review status, assignees,
  finding ordering and grouping, project checks before publishing.
- Real-time collaborative editing (operational transformation compatible with CodeMirror),
  comments on text ranges, presence.
- Finding templates with translations and images; designs with HTML/Vue templates, CSS paged
  media and assets; PDF rendering through WeasyPrint with a designer preview.
- Starter content: the "Security Buffor Penetration Test Report" design and 18 finding templates
  (`axiom seed`). It replaces the "AXIOM Standard Report"; instances that have that one keep it.

### Notes and sharing
- Project and personal notebooks (markdown and drawings), notes export/import (`notes/v1`),
  sharing of notes by link with optional password and expiry.

### Users and security
- Local login with TOTP, backup codes and FIDO2 security keys; OpenID Connect and remote-user
  single sign-on; password reset by email; API tokens; superuser mode with re-authentication;
  admin management of other users' MFA, tokens and SSO identities.
- Encryption at rest for all content and files; blind search index; audit log.
- Archiving with key splitting to users' OpenPGP keys; encrypted backups and restore.

### Platform
- History with point-in-time views, notifications and instance notices, background worker and
  periodic maintenance.
- Plugins: WebAssembly, sidecar and built-in plugins (scan import for Nessus/Nmap, webhooks,
  project numbers, markdown export) with frontend pages.
- AI assistant per project (Ask and Agent modes) for OpenAI-compatible and Anthropic models.
- Import and export of designs, finding templates, projects and notes; a REST API with an OpenAPI
  description at `/api/public/utils/openapi/`.
- Docker Compose deployment with `deploy/install.sh` and `deploy/update.sh`.
