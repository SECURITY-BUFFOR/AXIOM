# AXIOM database schema

PostgreSQL 14+ (uses `gen_random_uuid()`). Migrations live in `migrations/` at the repository
root and are embedded into the binary (`axiom_db::MIGRATIONS`); `axiom migrate` and
`axiom serve --migrate` apply them, `axiom check` and the health check report pending ones.

| Migration | Content |
|---|---|
| `20261202000100_accounts.sql` | accounts, sign-in, configuration, maintenance, notifications |
| `20261202000200_domain.sql` | reporting domain |
| `20261203000100_archive_share_digest.sql` | digests of archive key shares |
| `20261203000300_plugins_chat.sql` | plugin storage, AI assistant runs and message order |
| `20261230000100_updates.sql` | the newest published version |
| `20261231000100_sessions.sql` | the value of the session cookie is not stored any more |
| `20270101000100_lookup_key.sql` | the key of the digests, files missing in a backup |
| `20270101000200_indexes.sql`, `20270101000300_history.sql` | indexes; personal notes have no history |
| `20270101000400_unused_columns.sql` | columns that nothing used are gone |

Applied migrations must not change (their checksums are stored); schema changes go into new
migrations.

## Conventions

* Every table has a primary key column `id`, except `plugin_kv`, `collab_clients` and
  `collab_pruned`. Most ids are
  UUIDs chosen by the application; `collab_events`, `history_entries` and `search_tokens` use `bigserial`.
* `created` / `updated` are `timestamptz` set by the database (`updated` by the repository).
* **Sealed columns** (`bytea`) hold an encryption container (S09) made by
  `axiom_db::Cipher` from UTF-8 text (`enc_str`/`dec_str`) or JSON (`enc_json`/`dec_json`).
  Without encryption keys and with plaintext fallback they hold the plain bytes. Never query
  their content in SQL.
* **Digests** for lookups of sealed values (`sessions.lookup`, `stored_files.name_digest`,
  `fieldwork_items.name_digest`, `search_tokens.token`) are keyed HMACs computed by the
  services, never plain hashes of guessable text. Those of names and of the search use the
  random key in `lookup_key` (`axiom_core::lookup`), which is part of every backup: they stay
  valid on another server and with another `SECRET_KEY`.
* Case-insensitive uniqueness uses expression indexes on `lower(...)` (usernames, group
  names, identities).
* Text arrays (`tags`, `roles`) are `text[]`.

## Accounts and sign-in (implemented)

| Table | Columns (sealed in *italics*) | Notes |
|---|---|---|
| `users` | username, password_hash, password_changed, email, title_before, first/middle/last_name, title_after, phone, mobile, color, is_active, role flags (is_superuser, is_project_admin, is_user_manager, is_designer, is_template_editor, is_guest, is_system_user, is_global_archiver), must_change_password, local_login_allowed, last_login, mfa_failures | `password_hash` in Django hasher notation (`argon2$argon2id$…`, `pbkdf2_sha256$…` accepted); `NULL` = no password. Unique `lower(username)`. |
| `sessions` | lookup (HMAC of the cookie value), *payload* (session JSON), user_id, expires | Deleted with the user. |
| `mfa_methods` | user_id, kind (`totp`/`backup`/`fido2`), name, is_primary, *secrets* | At most one primary per user (partial unique index). |
| `api_tokens` | user_id, name, token_hash (`sha3_256$$<hex>`), expire_date, last_used, admin_permissions_enabled | Token format: `axiom_<base64(id:secret)>`. |
| `auth_identities` | user_id, provider (OIDC id or `remoteuser`), identifier | Unique `(provider, lower(identifier))`. |
| `user_public_keys` | user_id, name, enabled, key_format (`pgp`), armored, info (jsonb: fingerprint, algorithm, uids, …) | Referenced by `archive_key_parts` (RESTRICT). |
| `audit_log` | event, actor_id, subject_type, subject_id, *details* | Newest-first index. |
| `config_values` | id (setting id), *value* (JSON) | Dynamic settings saved in the settings page. |
| `periodic_tasks` | id (task id), status, started, completed, last_success, last_error, found (what the check for a new version found) | Claimed with an atomic upsert (`periodic::try_claim`). |
| `notifications` | user_id, kind, read, visible_until, project_id, notice_id, *content* (`{title, text, link_url}`) | |
| `admin_notices` | author_id, audience (jsonb `{user_conditions, visible_for_days}`), visible_until, *content* | Delivered as `custom` notifications (`notifications.notice_id`), see `axiom_core::notices`. |

## Reporting domain

Repositories: `designs`, `projects` (members, attached groups), `sections`, `findings`,
`templates`, `files`, `locks`, `notes`, `shares`, `comments`, `history`, `search`, admin notices
in `notifications`, `backups`, `fieldwork`, `groups`, `archive`, `chat`, `collab`.

| Table | Purpose | Sealed | Plain columns used for queries |
|---|---|---|---|
| `user_groups`, `user_group_members` | user groups | – | name, description |
| `designs` | designs ("projecttypes"), scope `global`/`private`/`project` | *body* (fields, sections, ordering, template, styles, preview data, default notes) | scope, status, language, name, tags, owner_id, project_id, copy_of_id, usage_count, source (`created`, `copied`, `snapshot`, `customized`, `imported`, `imported_dependency`) |
| `projects` | projects; `design_id` is always the project's own copy (scope `project`) | *name*, *extra* (`report_extra`: values of report fields the design no longer has; `replaced_values`: values replaced on a design change because their type changed; `imported_members`) | design_id, language, tags, readonly, finished, override_finding_order, copy_of_id, search_dirty, source (`created`, `copied`, `imported`) |
| `project_members` | direct members with roles | – | `(project_id, user_id)` unique, roles |
| `project_groups` | groups added to projects with roles | – | |
| `sections` | report sections per project | *data* | section_key (design section id), status, assignee_id |
| `findings` | findings; *data* keeps values of fields the design no longer has | *data* | status, assignee_id, template_id, position (manual order) |
| `finding_templates`, `template_translations` | templates and translations (one main; translation data holds only the fields it sets) | *data* | tags, usage_count, source, copy_of_id, language, is_main, status |
| `notes` | project notes (`project_id`) or personal notes (`owner_id`), exactly one set | *title*, *body*, *drawing* | parent_id, position, kind, checked, icon_emoji, assignee_id |
| `note_shares` | public share links | *password* (shown to members), *comment* | note_id, expire_date (date), writable, revoked, failed_passwords (link revoked after 10) |
| `note_share_files` | files a link may serve | – | share_id, file_id, status (`allowed` / `pending` approval) |
| `comments`, `comment_answers` | comments on field paths | *body*, *quoted* | field_path, status, text_range (jsonb) |
| `stored_files` | images, files, assets; owner_kind `project`/`user_notes`/`design`/`template` (no foreign key: services delete them with the owner) | *name* | name_digest, kind, storage_key (copies share content; removed with the last row), size; unique per owner and kind |
| `history_entries` | snapshots for timelines and restore | *data* (snapshot JSON) | `id` bigserial, history_date, window_start (merge window), model (`project`, `section`, `finding`, `project_note`, `design`, `template`, `template_translation`), object_id (text; section key for sections), project_id, history_type (`+`/`~`/`-`), user_id |
| `edit_locks` | exclusive edit locks | – | `(object_type, object_id)` unique, last_ping |
| `collab_events` | live-collaboration event log (kept for a retention window) | *data* | related_id (project or user), version (1, 2, … per related_id, unique), path, type, client_id |
| `collab_pruned` | highest pruned version per related_id (older bases must resync) | – | related_id, version |
| `collab_clients` | connected collaboration clients (websocket or HTTP fallback) | – | client_id, channel, user_id, transport, last_seen |
| `search_tokens` | keyed trigram digests for search over sealed text (scheme in `axiom_core::search`) | – | object_type (`project`/`template`), object_id, project_id, token (16 bytes) |
| `archived_projects`, `archive_key_parts` | encrypted archives (export encrypted with a random key, file in the "archived" storage area) and one Shamir key part per holder | *name*, *released_share* | threshold, storage_key, restore_started (first share of the current restore) (deletion dates follow the setting); key parts: to_holder (OpenPGP message), share_digest (SHA3-256 of part id and share, migration `20261203000100`), released; they reference `users` and `user_public_keys` with RESTRICT |
| `fieldwork_items` | working files and folders | *name* | name_digest (of the lower-cased name; names are unique per folder ignoring case), kind, parent_id, storage_key, size |
| `chat_threads`, `chat_messages` | AI assistant (`axiom_db::chat`) | *title*, *run_error*, *content* | agent (`project_ask`/`project_agent`), model_id, run_state (`idle`, `running`, `completed`, `interrupted`, `error`, `cancelled`), run_id, run_owner, run_heartbeat; messages ordered by `seq` |
| `plugin_kv` | private key-value store per plugin (`axiom_plugins::kv`) | – | `(plugin_id, key)` primary key, value jsonb |
| `backup_log` | backups and restores made (`axiom_db::backups`) | – | kind (`backup`, `restore`), user_id (`NULL`: command line), missing_files (known to the database, but not in the storage) |
| `lookup_key` | the one key of the digests of names and of the search (`axiom_db::lookup`) | *key* | made at the first use |

Foreign keys that matter for permissions and deletion:

* Deleting a user cascades to sessions, MFA methods, tokens, identities, public keys,
  notifications, memberships, personal notes, chat threads and locks; it is **refused** while
  the user holds archive key parts (`archive_key_parts.user_id` RESTRICT). Author/assignee
  columns become `NULL`.
* `user_public_keys` that protect archive key parts cannot be deleted (RESTRICT).
* `designs.project_id` → `projects` is deferrable, so a project and its design copy can be
  created in one transaction.
