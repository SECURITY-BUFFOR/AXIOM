-- Plugins and the AI assistant.

-- AI chat threads: the agent mode of the thread and the current (or last) run.
-- run_state: idle (never ran), running, completed, interrupted, error, cancelled.
ALTER TABLE chat_threads
    ADD COLUMN agent     text  NOT NULL DEFAULT 'project_ask',
    ADD COLUMN run_id    uuid,
    ADD COLUMN run_error bytea;                          -- sealed text
CREATE INDEX chat_threads_user ON chat_threads (user_id, project_id, updated DESC);

-- Messages keep their insertion order (several can share a timestamp).
ALTER TABLE chat_messages ADD COLUMN seq bigserial;
DROP INDEX chat_messages_thread;
CREATE INDEX chat_messages_thread ON chat_messages (thread_id, seq);

-- Private key-value store of each plugin (counters, delivery logs, plugin data).
CREATE TABLE plugin_kv (
    plugin_id uuid        NOT NULL,
    key       text        NOT NULL,
    value     jsonb       NOT NULL,
    updated   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (plugin_id, key)
);
