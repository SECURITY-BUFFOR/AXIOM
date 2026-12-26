-- Accounts, sign-in, configuration and maintenance (see crates/axiom-db/SCHEMA.md).
--
-- Conventions: every table has an `id` primary key; `bytea` columns named in SCHEMA.md as
-- "sealed" hold an encryption container (axiom-crypto) of UTF-8 text or JSON.

CREATE TABLE users (
    id                   uuid PRIMARY KEY,
    created              timestamptz NOT NULL DEFAULT now(),
    updated              timestamptz NOT NULL DEFAULT now(),
    username             text        NOT NULL,
    -- Password in Django hasher notation (argon2$… or pbkdf2_sha256$…); NULL: no password.
    password_hash        text,
    password_changed     timestamptz,
    email                text,
    title_before         text,
    first_name           text,
    middle_name          text,
    last_name            text,
    title_after          text,
    phone                text,
    mobile               text,
    color                text        NOT NULL DEFAULT '#64b5f6',
    is_active            boolean     NOT NULL DEFAULT true,
    is_superuser         boolean     NOT NULL DEFAULT false,
    is_project_admin     boolean     NOT NULL DEFAULT false,
    is_user_manager      boolean     NOT NULL DEFAULT false,
    is_designer          boolean     NOT NULL DEFAULT false,
    is_template_editor   boolean     NOT NULL DEFAULT false,
    is_guest             boolean     NOT NULL DEFAULT false,
    is_system_user       boolean     NOT NULL DEFAULT false,
    is_global_archiver   boolean     NOT NULL DEFAULT false,
    must_change_password boolean     NOT NULL DEFAULT false,
    -- Per-user switch for password sign-in (the global switch is LOCAL_USER_AUTH_ENABLED).
    local_login_allowed  boolean     NOT NULL DEFAULT true,
    last_login           timestamptz,
    -- Consecutive failed second-factor codes; the account refuses codes at the limit.
    mfa_failures         integer     NOT NULL DEFAULT 0,
    CONSTRAINT users_username_not_blank CHECK (length(btrim(username)) > 0)
);
CREATE UNIQUE INDEX users_username_ci ON users (lower(username));
CREATE INDEX users_email_ci ON users (lower(email));

-- Server-side sessions. Lookup by HMAC of the cookie value; key and payload sealed.
CREATE TABLE sessions (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    lookup      bytea       NOT NULL UNIQUE,
    sealed_key  bytea       NOT NULL,
    payload     bytea       NOT NULL,
    user_id     uuid        REFERENCES users (id) ON DELETE CASCADE,
    created     timestamptz NOT NULL DEFAULT now(),
    expires     timestamptz NOT NULL
);
CREATE INDEX sessions_user ON sessions (user_id);
CREATE INDEX sessions_expires ON sessions (expires);

-- Second factors: totp | backup | fido2. `secrets` is sealed JSON whose shape depends on the kind.
CREATE TABLE mfa_methods (
    id          uuid PRIMARY KEY,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created     timestamptz NOT NULL DEFAULT now(),
    updated     timestamptz NOT NULL DEFAULT now(),
    kind        text        NOT NULL CHECK (kind IN ('totp', 'backup', 'fido2')),
    name        text        NOT NULL DEFAULT '',
    is_primary  boolean     NOT NULL DEFAULT false,
    secrets     bytea       NOT NULL
);
CREATE INDEX mfa_methods_user ON mfa_methods (user_id);
CREATE UNIQUE INDEX mfa_methods_one_primary ON mfa_methods (user_id) WHERE is_primary;

-- API tokens; only a digest of the secret is kept.
CREATE TABLE api_tokens (
    id                        uuid PRIMARY KEY,
    user_id                   uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created                   timestamptz NOT NULL DEFAULT now(),
    name                      text        NOT NULL DEFAULT '',
    token_hash                text        NOT NULL,
    expire_date               date,
    last_used                 timestamptz,
    admin_permissions_enabled boolean     NOT NULL DEFAULT false
);
CREATE INDEX api_tokens_user ON api_tokens (user_id);

-- External sign-in identities (OIDC provider id or `remoteuser`, plus the claim value).
CREATE TABLE auth_identities (
    id          uuid PRIMARY KEY,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created     timestamptz NOT NULL DEFAULT now(),
    updated     timestamptz NOT NULL DEFAULT now(),
    provider    text        NOT NULL,
    identifier  text        NOT NULL
);
CREATE UNIQUE INDEX auth_identities_unique ON auth_identities (provider, lower(identifier));
CREATE INDEX auth_identities_user ON auth_identities (user_id);

-- OpenPGP public keys users registered (archive key parts are encrypted to them).
CREATE TABLE user_public_keys (
    id          uuid PRIMARY KEY,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created     timestamptz NOT NULL DEFAULT now(),
    updated     timestamptz NOT NULL DEFAULT now(),
    name        text        NOT NULL DEFAULT '',
    enabled     boolean     NOT NULL DEFAULT true,
    key_format  text        NOT NULL DEFAULT 'pgp',
    armored     text        NOT NULL,
    info        jsonb       NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX user_public_keys_user ON user_public_keys (user_id);

-- Audit trail. `details` is sealed JSON.
CREATE TABLE audit_log (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    created       timestamptz NOT NULL DEFAULT now(),
    event         text        NOT NULL,
    actor_id      uuid        REFERENCES users (id) ON DELETE SET NULL,
    subject_type  text,
    subject_id    uuid,
    details       bytea       NOT NULL
);
CREATE INDEX audit_log_created ON audit_log (created DESC);
CREATE INDEX audit_log_event ON audit_log (event, created DESC);

-- Dynamic settings stored by the settings page (sealed JSON value per setting id).
CREATE TABLE config_values (
    id       text PRIMARY KEY,
    value    bytea       NOT NULL,
    updated  timestamptz NOT NULL DEFAULT now()
);

-- Periodic maintenance runs; one row per task id, claimed atomically.
CREATE TABLE periodic_tasks (
    id            text PRIMARY KEY,
    status        text        NOT NULL DEFAULT 'idle',
    started       timestamptz,
    completed     timestamptz,
    last_success  timestamptz,
    last_error    text
);

-- Notifications for one user. `content` is sealed JSON {title, text, link_url}.
CREATE TABLE notifications (
    id            uuid PRIMARY KEY,
    user_id       uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created       timestamptz NOT NULL DEFAULT now(),
    updated       timestamptz NOT NULL DEFAULT now(),
    kind          text        NOT NULL,
    read          boolean     NOT NULL DEFAULT false,
    visible_until timestamptz,
    project_id    uuid,
    notice_id     uuid,
    content       bytea       NOT NULL
);
CREATE INDEX notifications_user ON notifications (user_id, created DESC);

-- Notices written by administrators and delivered as notifications to a target audience.
CREATE TABLE admin_notices (
    id            uuid PRIMARY KEY,
    created       timestamptz NOT NULL DEFAULT now(),
    updated       timestamptz NOT NULL DEFAULT now(),
    author_id     uuid        REFERENCES users (id) ON DELETE SET NULL,
    audience      jsonb       NOT NULL DEFAULT '{}'::jsonb,
    visible_until timestamptz,
    content       bytea       NOT NULL
);
