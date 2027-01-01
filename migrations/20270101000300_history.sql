-- Older versions of personal notes were kept, but nobody could open them.
DELETE FROM history_entries WHERE model = 'user_note';

-- Keys of sections are the same in many projects.
CREATE INDEX history_entries_in_project
    ON history_entries (project_id, model, object_id, history_date DESC, id DESC);
