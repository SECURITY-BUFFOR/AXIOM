-- Nothing ever wrote or read these.
ALTER TABLE note_shares DROP COLUMN comments_allowed;
ALTER TABLE stored_files DROP COLUMN share_id;
ALTER TABLE archived_projects DROP COLUMN delete_after;
