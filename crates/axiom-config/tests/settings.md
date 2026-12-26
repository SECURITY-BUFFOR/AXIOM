# Dynamic settings of AXIOM

Written by the test `the_reference_is_generated_from_the_definitions` with `AXIOM_UPDATE_CONFIG_DOCS=1`.
After a change, change the tables in the documentation, too: `content/docs/setup/settings.md` in
AXIOM-website.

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
