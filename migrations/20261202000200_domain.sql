-- Reporting domain (see crates/axiom-db/SCHEMA.md).
--
-- Written by the foundation task so that permission checks (project membership, archive key
-- holders) work from the start. The tasks that implement these areas own the tables: until
-- the first release they may change this file directly (reset the test database), afterwards
-- only through new migrations.

-- ---- users and groups ----

CREATE TABLE user_groups (
    id           uuid PRIMARY KEY,
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    name         text        NOT NULL,
    description  text        NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX user_groups_name_ci ON user_groups (lower(name));

CREATE TABLE user_group_members (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    group_id  uuid NOT NULL REFERENCES user_groups (id) ON DELETE CASCADE,
    user_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    UNIQUE (group_id, user_id)
);

-- ---- designs ("projecttypes") ----

CREATE TABLE designs (
    id                 uuid PRIMARY KEY,
    created            timestamptz NOT NULL DEFAULT now(),
    updated            timestamptz NOT NULL DEFAULT now(),
    scope              text        NOT NULL CHECK (scope IN ('global', 'private', 'project')),
    status             text        NOT NULL DEFAULT 'in-progress',
    language           text        NOT NULL DEFAULT 'en-US',
    name               text        NOT NULL,
    tags               text[]      NOT NULL DEFAULT '{}',
    owner_id           uuid        REFERENCES users (id) ON DELETE CASCADE,  -- private designs
    project_id         uuid,                                                 -- project copies
    copy_of_id         uuid,
    usage_count        integer     NOT NULL DEFAULT 0,
    -- created | imported | imported_dependency | snapshot | customized | copied
    source             text        NOT NULL DEFAULT 'created',
    -- Sealed JSON: field definitions, sections, ordering, template, styles, preview data, default notes.
    body               bytea       NOT NULL
);
CREATE INDEX designs_scope ON designs (scope);

-- ---- projects ----

CREATE TABLE projects (
    id                      uuid PRIMARY KEY,
    created                 timestamptz NOT NULL DEFAULT now(),
    updated                 timestamptz NOT NULL DEFAULT now(),
    name                    bytea       NOT NULL,      -- sealed text
    design_id               uuid        NOT NULL REFERENCES designs (id),
    language                text        NOT NULL DEFAULT 'en-US',
    tags                    text[]      NOT NULL DEFAULT '{}',
    readonly                boolean     NOT NULL DEFAULT false,
    finished                timestamptz,
    override_finding_order  boolean     NOT NULL DEFAULT false,
    copy_of_id              uuid,
    extra                   bytea,                     -- sealed JSON (fields kept from older designs, imported members)
    search_dirty            boolean     NOT NULL DEFAULT true,
    -- created | imported | copied
    source                  text        NOT NULL DEFAULT 'created'
);
ALTER TABLE designs ADD CONSTRAINT designs_project_fk
    FOREIGN KEY (project_id) REFERENCES projects (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE project_members (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id  uuid   NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    user_id     uuid   NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    roles       text[] NOT NULL DEFAULT '{}',
    UNIQUE (project_id, user_id)
);
CREATE INDEX project_members_user ON project_members (user_id);

CREATE TABLE project_groups (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id  uuid   NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    group_id    uuid   NOT NULL REFERENCES user_groups (id) ON DELETE CASCADE,
    roles       text[] NOT NULL DEFAULT '{}',
    UNIQUE (project_id, group_id)
);

CREATE TABLE sections (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id   uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    section_key  text        NOT NULL,               -- report section id from the design
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    status       text        NOT NULL DEFAULT 'in-progress',
    assignee_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    data         bytea       NOT NULL,               -- sealed JSON
    UNIQUE (project_id, section_key)
);

CREATE TABLE findings (
    id           uuid PRIMARY KEY,
    project_id   uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    status       text        NOT NULL DEFAULT 'in-progress',
    assignee_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    template_id  uuid,
    position     integer     NOT NULL DEFAULT 0,
    data         bytea       NOT NULL                -- sealed JSON
);
CREATE INDEX findings_project ON findings (project_id);

-- ---- finding templates ----

CREATE TABLE finding_templates (
    id           uuid PRIMARY KEY,
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    tags         text[]      NOT NULL DEFAULT '{}',
    usage_count  integer     NOT NULL DEFAULT 0,
    search_dirty boolean     NOT NULL DEFAULT true,
    source       text        NOT NULL DEFAULT 'created',
    copy_of_id   uuid
);

CREATE TABLE template_translations (
    id           uuid PRIMARY KEY,
    template_id  uuid        NOT NULL REFERENCES finding_templates (id) ON DELETE CASCADE,
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    language     text        NOT NULL,
    is_main      boolean     NOT NULL DEFAULT false,
    status       text        NOT NULL DEFAULT 'in-progress',
    data         bytea       NOT NULL,               -- sealed JSON
    UNIQUE (template_id, language)
);
CREATE UNIQUE INDEX template_translations_one_main ON template_translations (template_id) WHERE is_main;

-- ---- notes (project notebooks and personal notebooks) ----

CREATE TABLE notes (
    id            uuid PRIMARY KEY,
    created       timestamptz NOT NULL DEFAULT now(),
    updated       timestamptz NOT NULL DEFAULT now(),
    project_id    uuid        REFERENCES projects (id) ON DELETE CASCADE,
    owner_id      uuid        REFERENCES users (id) ON DELETE CASCADE,
    parent_id     uuid        REFERENCES notes (id) ON DELETE CASCADE,
    position      integer     NOT NULL DEFAULT 0,
    kind          text        NOT NULL DEFAULT 'text',
    checked       boolean,
    icon_emoji    text,
    assignee_id   uuid        REFERENCES users (id) ON DELETE SET NULL,
    title         bytea       NOT NULL,              -- sealed text
    body          bytea       NOT NULL,              -- sealed text (markdown)
    drawing       bytea,                             -- sealed JSON (drawing notes)
    CONSTRAINT notes_one_owner CHECK ((project_id IS NULL) <> (owner_id IS NULL))
);
CREATE INDEX notes_project ON notes (project_id);
CREATE INDEX notes_owner ON notes (owner_id);
CREATE INDEX notes_parent ON notes (parent_id);

CREATE TABLE note_shares (
    id                 uuid PRIMARY KEY,
    created            timestamptz NOT NULL DEFAULT now(),
    updated            timestamptz NOT NULL DEFAULT now(),
    note_id            uuid        NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
    created_by_id      uuid        REFERENCES users (id) ON DELETE SET NULL,
    expire_date        date        NOT NULL,
    password           bytea,                            -- sealed text (shown to members)
    comment            bytea,                            -- sealed text
    writable           boolean     NOT NULL DEFAULT false,
    comments_allowed   boolean     NOT NULL DEFAULT false,
    revoked            boolean     NOT NULL DEFAULT false,
    failed_passwords   integer     NOT NULL DEFAULT 0
);
CREATE INDEX note_shares_note ON note_shares (note_id);

-- Files a share may serve: referenced when the link was created or uploaded through it
-- (`allowed`), or referenced later and waiting for approval (`pending`).
CREATE TABLE note_share_files (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    created   timestamptz NOT NULL DEFAULT now(),
    share_id  uuid        NOT NULL REFERENCES note_shares (id) ON DELETE CASCADE,
    file_id   uuid        NOT NULL,
    status    text        NOT NULL CHECK (status IN ('allowed', 'pending')),
    UNIQUE (share_id, file_id)
);

-- ---- comments ----

CREATE TABLE comments (
    id             uuid PRIMARY KEY,
    created        timestamptz NOT NULL DEFAULT now(),
    updated        timestamptz NOT NULL DEFAULT now(),
    project_id     uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    author_id      uuid        REFERENCES users (id) ON DELETE SET NULL,
    field_path     text        NOT NULL,
    status         text        NOT NULL DEFAULT 'open',
    text_range     jsonb,
    quoted         bytea,                            -- sealed text (text_original)
    body           bytea       NOT NULL              -- sealed text
);
CREATE INDEX comments_project ON comments (project_id);

CREATE TABLE comment_answers (
    id          uuid PRIMARY KEY,
    created     timestamptz NOT NULL DEFAULT now(),
    updated     timestamptz NOT NULL DEFAULT now(),
    comment_id  uuid        NOT NULL REFERENCES comments (id) ON DELETE CASCADE,
    author_id   uuid        REFERENCES users (id) ON DELETE SET NULL,
    body        bytea       NOT NULL
);
CREATE INDEX comment_answers_comment ON comment_answers (comment_id);

-- ---- uploaded images and files ----

-- owner_kind: project | user_notes | design | template | share_pending
-- kind: image | file | asset
CREATE TABLE stored_files (
    id             uuid PRIMARY KEY,
    created        timestamptz NOT NULL DEFAULT now(),
    updated        timestamptz NOT NULL DEFAULT now(),
    owner_kind     text        NOT NULL,
    owner_id       uuid        NOT NULL,
    kind           text        NOT NULL,
    name           bytea       NOT NULL,             -- sealed text
    name_digest    bytea       NOT NULL,             -- keyed digest of the name (uniqueness, lookup)
    storage_key    text        NOT NULL,
    size           bigint      NOT NULL DEFAULT 0,
    uploaded_by_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    share_id       uuid,                             -- uploads through a share waiting for approval
    UNIQUE (owner_kind, owner_id, kind, name_digest)
);

-- ---- history ----

CREATE TABLE history_entries (
    id            bigserial   PRIMARY KEY,
    history_date  timestamptz NOT NULL DEFAULT now(),
    -- Start of the editing window this entry collects (merging, see axiom_core::history).
    window_start  timestamptz NOT NULL DEFAULT now(),
    project_id    uuid,
    -- project | section | finding | project_note | user_note | design | template | template_translation
    model         text        NOT NULL,
    object_id     text        NOT NULL,
    history_type  text        NOT NULL DEFAULT '~' CHECK (history_type IN ('+', '~', '-')),
    user_id       uuid        REFERENCES users (id) ON DELETE SET NULL,
    data          bytea       NOT NULL                -- sealed JSON snapshot
);
CREATE INDEX history_entries_object ON history_entries (model, object_id, history_date DESC);
CREATE INDEX history_entries_project ON history_entries (project_id, history_date DESC);

-- ---- edit locks and live collaboration ----

CREATE TABLE edit_locks (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    object_type  text        NOT NULL,
    object_id    text        NOT NULL,
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created      timestamptz NOT NULL DEFAULT now(),
    last_ping    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (object_type, object_id)
);

-- Live-collaboration event log. `related_id` is the project (reporting and project notes) or
-- the user (personal notes); versions count 1, 2, 3 … per related_id without gaps.
CREATE TABLE collab_events (
    id         bigserial PRIMARY KEY,
    created    timestamptz NOT NULL DEFAULT clock_timestamp(),
    related_id uuid        NOT NULL,
    version    bigint      NOT NULL,
    path       text        NOT NULL,
    type       text        NOT NULL,                 -- collab.update_text, collab.update_key, …
    client_id  text,
    data       bytea       NOT NULL,                 -- sealed JSON (the message body)
    UNIQUE (related_id, version)
);
CREATE INDEX collab_events_created ON collab_events (created);

-- Highest version removed from the log per related_id: older bases must resync.
CREATE TABLE collab_pruned (
    related_id uuid   PRIMARY KEY,
    version    bigint NOT NULL
);

-- Connected collaboration clients (websocket or HTTP fallback), for the client lists.
CREATE TABLE collab_clients (
    client_id  text        NOT NULL,
    channel    text        NOT NULL,                 -- e.g. reporting:<project id>
    user_id    uuid        REFERENCES users (id) ON DELETE CASCADE,
    transport  text        NOT NULL,                 -- websocket | fallback
    created    timestamptz NOT NULL DEFAULT now(),
    last_seen  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (channel, client_id)
);
CREATE INDEX collab_clients_last_seen ON collab_clients (last_seen);

-- ---- search over encrypted text (keyed trigram digests) ----

CREATE TABLE search_tokens (
    id           bigserial PRIMARY KEY,
    object_type  text  NOT NULL,                     -- project | template
    object_id    uuid  NOT NULL,
    project_id   uuid,
    token        bytea NOT NULL                      -- 16-byte keyed digest of one trigram
);
CREATE INDEX search_tokens_token ON search_tokens (object_type, token);
CREATE INDEX search_tokens_object ON search_tokens (object_type, object_id);
CREATE INDEX search_tokens_project ON search_tokens (project_id);

-- ---- notifications per user are in the accounts migration ----

-- ---- archiving ----

CREATE TABLE archived_projects (
    id                    uuid PRIMARY KEY,
    created               timestamptz NOT NULL DEFAULT now(),
    updated               timestamptz NOT NULL DEFAULT now(),
    name                  bytea       NOT NULL,      -- sealed text
    tags                  text[]      NOT NULL DEFAULT '{}',
    threshold             integer     NOT NULL,
    storage_key           text        NOT NULL,
    restore_started       timestamptz,
    delete_after          timestamptz
);

CREATE TABLE archive_key_parts (
    id              uuid PRIMARY KEY,
    created         timestamptz NOT NULL DEFAULT now(),
    archive_id      uuid        NOT NULL REFERENCES archived_projects (id) ON DELETE CASCADE,
    user_id         uuid        NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    public_key_id   uuid        NOT NULL REFERENCES user_public_keys (id) ON DELETE RESTRICT,
    to_holder       text        NOT NULL,            -- share encrypted to the holder's key (armored)
    released        timestamptz,
    released_share  bytea                            -- sealed share while a restore is in progress
);
CREATE INDEX archive_key_parts_user ON archive_key_parts (user_id);

-- ---- fieldwork (working files per project) ----

CREATE TABLE fieldwork_items (
    id             uuid PRIMARY KEY,
    created        timestamptz NOT NULL DEFAULT now(),
    updated        timestamptz NOT NULL DEFAULT now(),
    project_id     uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    parent_id      uuid        REFERENCES fieldwork_items (id) ON DELETE CASCADE,
    kind           text        NOT NULL CHECK (kind IN ('folder', 'file')),
    name           bytea       NOT NULL,
    name_digest    bytea       NOT NULL,
    size           bigint      NOT NULL DEFAULT 0,
    storage_key    text,
    created_by_id  uuid        REFERENCES users (id) ON DELETE SET NULL
);
CREATE INDEX fieldwork_items_project ON fieldwork_items (project_id, parent_id);

-- ---- AI assistant chat ----

CREATE TABLE chat_threads (
    id           uuid PRIMARY KEY,
    created      timestamptz NOT NULL DEFAULT now(),
    updated      timestamptz NOT NULL DEFAULT now(),
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    project_id   uuid        REFERENCES projects (id) ON DELETE CASCADE,
    model_id     text,
    title        bytea       NOT NULL,
    run_state    text        NOT NULL DEFAULT 'idle',
    run_owner    text,
    run_heartbeat timestamptz
);

CREATE TABLE chat_messages (
    id         uuid PRIMARY KEY,
    created    timestamptz NOT NULL DEFAULT now(),
    thread_id  uuid        NOT NULL REFERENCES chat_threads (id) ON DELETE CASCADE,
    role       text        NOT NULL,
    content    bytea       NOT NULL                  -- sealed JSON
);
CREATE INDEX chat_messages_thread ON chat_messages (thread_id, created);

-- ---- backups ----

CREATE TABLE backup_log (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    created   timestamptz NOT NULL DEFAULT now(),
    kind      text        NOT NULL,
    user_id   uuid        REFERENCES users (id) ON DELETE SET NULL
);
