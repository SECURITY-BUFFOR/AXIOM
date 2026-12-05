# Configuration

AXIOM reads **static settings** from the environment (`deploy/app.env`); they need a restart.
**Dynamic settings** can be set in the environment too (then they are read-only in the web
interface) or under **Settings** by superusers; they apply immediately.

## Static settings

| Setting | Default | Description |
|---|---|---|
| `SECRET_KEY` | — | Signs sessions and tokens. Required, at least 50 random characters (`axiom keygen`). |
| `ENCRYPTION_KEYS` | — | JSON list of data encryption keys (`[{"id": "…", "key": "<base64 32 bytes>", "cipher": "AES-GCM", "revoked": false}]`). Losing them makes data unrecoverable. |
| `DEFAULT_ENCRYPTION_KEY_ID` | — | Key used for new data; older keys still decrypt. Rotate by adding a key and switching this id. |
| `ENCRYPTION_PLAINTEXT_FALLBACK` | `false` | Read unencrypted values (data imported from instances without encryption). |
| `BACKUP_KEY` | — | Encrypts backups; at least 20 characters. Without it backups are disabled. |
| `ALLOWED_HOSTS` | `*` | Host names of the instance (comma separated). Needed for origin checks, FIDO2, password reset. |
| `SECURE_SSL_REDIRECT` | `false` | Behind TLS: mark cookies `Secure`, send HSTS. |
| `USE_X_FORWARDED_HOST` | `false` | Trust `X-Forwarded-Host` from the reverse proxy. |
| `USE_X_FORWARDED_FOR` | `false` | Take the client address (login limits) from the last `X-Forwarded-For` entry, which the reverse proxy must set. Enable only behind a proxy. |
| `DATABASE_URL` | — | `postgres://user:password@host:5432/db` (or `DATABASE_HOST`, `DATABASE_PORT`, `DATABASE_NAME`, `DATABASE_USER`, `DATABASE_PASSWORD`). |
| `DATABASE_POOL_MAX` | `8` | Database connections per process. |
| `REDIS_URL` | — | `redis://:password@host:6379/0`. Needed for several instances (collaboration fan-out, job queue); without it one instance works alone. Queued jobs go to `axiom worker` when one is running and run in the server process otherwise. |
| `BIND_ADDRESS` | `0.0.0.0:8000` | Listen address of `axiom serve`. |
| `SESSION_COOKIE_AGE` | `50400` | Session lifetime in seconds. |
| `MEDIA_ROOT` | `./data` | Base directory of uploaded files on the file system. |
| `FRONTEND_DIR` | `./web/dist` | Built web interface. |
| `PDF_SIDECAR_URL` | — | PDF service (WeasyPrint). Without it Chromium prints PDFs (reduced fidelity). |
| `PDF_RENDER_SCRIPT_PATH` | — | Report render bundle (`web/rendering/dist/bundle.js`). |
| `CHROMIUM_EXECUTABLE` | auto | Chromium used for HTML rendering. |
| `PDF_RENDERING_TIME_LIMIT` | `300` | Seconds per PDF. |
| `PDF_RENDER_CONCURRENCY` | `2` | Parallel renders per instance. |
| `SPELLCHECK_URL` | — | LanguageTool server for spell checking. |
| `PLUGIN_DIRS` | — | Directories with plugins (comma separated), see [plugins.md](plugins.md). |
| `MFA_FIDO2_RP_ID` | first `ALLOWED_HOSTS` entry | WebAuthn relying party id for security keys. |
| `MFA_SERVER_NAME` | `AXIOM` | Issuer name shown in authenticator apps. |
| `EMAIL_HOST`, `EMAIL_PORT` (25), `EMAIL_USE_TLS`, `EMAIL_USE_SSL`, `EMAIL_HOST_USER`, `EMAIL_HOST_PASSWORD`, `EMAIL_TIMEOUT` (10), `DEFAULT_FROM_EMAIL` | — | Outgoing email (password reset). |
| `DISABLE_WEBSOCKETS` | `false` | Clients use the HTTP polling fallback for collaboration. |
| `DISABLE_PERIODIC_TASKS` | `false` | Do not run maintenance in `axiom serve` (when `axiom worker` runs). |
| `LOAD_CONFIGURATIONS_FROM_DB` | `true` | Use dynamic settings saved in the database. |
| `UPLOAD_RANDOMIZE_NAME` | `true` | Add a random suffix to uploaded file names. |
| `IMPORT_MAX_ENTRIES` | `10000` | Most files and folders an uploaded archive (design, template, project or notes import) may contain. |
| `IMPORT_MAX_UNPACKED_SIZE` | `1073741824` | Most bytes an uploaded archive may hold once unpacked (1 GiB); larger archives are refused before anything is stored. |
| `IMPORT_MAX_JSON_SIZE` | `67108864` | Largest single exported object (`<id>.json`) in an uploaded archive, in bytes (64 MiB). |
| `INSTANCE_TAGS` | — | Labels shown in the web interface (for example `staging`). |
| `AXIOM_ALLOW_INSECURE_DEFAULTS` | `false` | Start with placeholder secrets (development only). |
| `DEBUG` | `false` | Verbose errors (development only). |

### Storage

Uploads are stored per area: `UPLOADED_IMAGE`, `UPLOADED_FILE`, `UPLOADED_ASSET`,
`ARCHIVED_FILE`. `DEFAULT_STORAGE` (`filesystem` or `s3`) sets all of them; `<AREA>_STORAGE`
overrides one, `<AREA>_LOCATION` the directory or S3 prefix. S3: `DEFAULT_S3_ACCESS_KEY`,
`DEFAULT_S3_SECRET_KEY`, `DEFAULT_S3_SESSION_TOKEN`, `DEFAULT_S3_BUCKET_NAME`,
`DEFAULT_S3_ENDPOINT_URL`, `DEFAULT_S3_REGION`, or per area `<AREA>_S3_ACCESS_KEY` and so on.
Files are encrypted before they are stored when `ENCRYPTION_KEYS` is set.

### Single sign-on

* **OpenID Connect**: `OIDC_AUTHLIB_OAUTH_CLIENTS`, a JSON object per provider:
  ```json
  {"azure": {"label": "Microsoft", "client_id": "…", "client_secret": "…",
             "server_metadata_url": "https://login.microsoftonline.com/<tenant>/v2.0/.well-known/openid-configuration",
             "client_kwargs": {"scope": "openid email profile"},
             "user_identifier_claim": "email", "require_email_verified": false, "reauth_supported": true}}
  ```
  Register `https://<host>/login/oidc/<provider>/callback` as redirect URI. Users sign in when an
  administrator linked an identity (**Users → user → Sign-in methods**: provider id and the
  claim value, by default the email address). Authorization code flow with PKCE; claims come from
  the ID token received from the token endpoint and the userinfo endpoint.
* **Remote user**: `REMOTE_USER_AUTH_ENABLED=true`, `REMOTE_USER_AUTH_HEADER` (default
  `Remote-User`); identities with provider `remoteuser`. Only use behind a proxy that sets the
  header and strips it from client requests.
* `LOCAL_USER_AUTH_ENABLED=false` turns off password logins.

## Dynamic settings

### plugins

| Setting | Type | Default | Description |
|---|---|---|---|
| `ENABLED_PLUGINS` | list | `["scanimport","mdexport"]` | Plugins that are switched on, by name or by plugin id. Changes take effect after a restart. |

### other

| Setting | Type | Default | Description |
|---|---|---|---|
| `ENABLE_PRIVATE_DESIGNS` | boolean | `false` | Lets users without the designer role create their own private designs, visible only to them. A project started from a private design gets its own copy, which the project members can see. |
| `COMPRESS_IMAGES` | boolean | `true` | Shrinks uploaded images to save space while keeping enough quality for printed reports. |
| `GENERATE_ACCESSIBLE_PDFS` | boolean | `false` | Produces tagged PDF/UA files that screen readers can navigate. |
| `STATUS_DEFINITIONS` | list | `[{"id":"ready-for-review","label":"Ready for review","icon":"mdi-check"},{"id":"needs-improvement","label":"Needs improvement","icon":"mdi-exclamation-thick"}]` | Extra review states for sections and findings, each with an id, a label and an icon name. The states "in-progress" and "finished" always exist. |

### sharing

| Setting | Type | Default | Description |
|---|---|---|---|
| `DISABLE_SHARING` | boolean | `false` | Turns off sharing of project notes through public links. |
| `SHARING_PASSWORD_REQUIRED` | boolean | `false` | Every shared note link must be protected by a password. |
| `SHARING_READONLY_REQUIRED` | boolean | `false` | Shared note links are always read-only, so nobody can edit notes through a public link. |

### language

| Setting | Type | Default | Description |
|---|---|---|---|
| `PREFERRED_LANGUAGES` | list |  | Language codes offered in language menus, in display order. The first one is preselected for new items. Empty offers every supported language. |
| `SPELLCHECK_DICTIONARY_PER_USER` | boolean | `false` | Words added to the dictionary go into the personal dictionary of the user instead of the dictionary shared by everybody. |
| `SPELLCHECK_MODE_PICKY` | boolean | `false` | Asks the spell checker for its stricter style and grammar rules as well. |
| `SPELLCHECK_LANGUAGETOOL_CONFIG` | json | `"{\"disabledRules\": \"TODO,TO_DO_HYPHEN\"}"` | LanguageTool options as JSON, sent with every check, for example to switch individual rules or rule categories on or off. |

### archiving

| Setting | Type | Default | Description |
|---|---|---|---|
| `ARCHIVING_THRESHOLD` | number | `2` | How many users with archive keys must take part to restore an archived project. The default of two keeps a four-eyes principle. |
| `PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS` | boolean | `true` | Any member of a project may archive it and take part in restoring it. When off, only users with the archiver role can. |
| `AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER` | number |  | Number of days after which finished projects are archived automatically. Empty keeps them as they are. |
| `AUTOMATICALLY_DELETE_PROJECTS_AFTER` | number |  | Number of days after which finished and archived projects are deleted automatically. Empty never deletes them. |

### permissions

| Setting | Type | Default | Description |
|---|---|---|---|
| `GUEST_USERS_CAN_EDIT_PROJECTS` | boolean | `true` | Guest users may change the content of projects they are a member of. |
| `GUEST_USERS_CAN_UPDATE_PROJECT_SETTINGS` | boolean | `true` | Guest users may change the settings of their projects, such as name, members and design. |
| `GUEST_USERS_CAN_CREATE_PROJECTS` | boolean | `true` | Guest users may start new projects. |
| `GUEST_USERS_CAN_DELETE_PROJECTS` | boolean | `true` | Guest users may delete projects they are a member of. |
| `GUEST_USERS_CAN_IMPORT_PROJECTS` | boolean | `false` | Guest users may import projects from archive files. |
| `GUEST_USERS_CAN_SEE_ALL_USERS` | boolean | `false` | Guest users may list every user of the instance, not only the members of their own projects. |
| `GUEST_USERS_CAN_SHARE_NOTES` | boolean | `false` | Guest users may create public links to project notes. |

### auth

| Setting | Type | Default | Description |
|---|---|---|---|
| `DEFAULT_AUTH_PROVIDER` | string |  | Sign-in method used without asking when several are available; the login page sends users straight to it. |
| `DEFAULT_REAUTH_PROVIDER` | string |  | Sign-in method used when a user must confirm their identity again before a sensitive action. |
| `OIDC_AUTHLIB_OAUTH_CLIENTS` | json |  | OpenID Connect providers as a JSON object keyed by provider id (client id, client secret, metadata URL and options). |
| `REMOTE_USER_AUTH_ENABLED` | boolean | `false` | Signs users in from a header set by an authenticating reverse proxy. Only safe when the proxy removes that header from client requests. |
| `REMOTE_USER_AUTH_HEADER` | string | `"Remote-User"` | Name of the request header that carries the user name for proxy sign-in. |
| `LOCAL_USER_AUTH_ENABLED` | boolean | `true` | Allows signing in with user name and password. Before turning it off, make sure every user has a single sign-on identity. |
| `FORGOT_PASSWORD_ENABLED` | boolean | `false` | Offers a password reset by email on the login page. Needs a mail server, password sign-in, and ALLOWED_HOSTS set to the real host name. |

### ai agent

| Setting | Type | Default | Description |
|---|---|---|---|
| `AI_AGENT_ENABLED` | boolean | `true` | Switches the AI assistant on or off for everybody. It also needs at least one configured model. |
| `AI_AGENT_MODELS` | list |  | Language models the assistant can use, one JSON object per model with provider, model name, endpoint and API key. OpenAI-compatible services, Anthropic, Mistral, DeepSeek and Ollama are supported. |
| `AI_AGENT_DISCLAIMER` | string | `"AI can make mistakes. Do not use without manual review."` | Notice shown next to the AI assistant. |
| `AI_AGENT_SYSTEM_PROMPT` | markdown |  | Additional instructions given to the AI assistant in every conversation. |
