-- Deleting a folder, a notice or a stored file looks for what refers to it.
CREATE INDEX fieldwork_items_parent ON fieldwork_items (parent_id);
CREATE INDEX notifications_notice ON notifications (notice_id);
CREATE INDEX stored_files_storage ON stored_files (storage_key);
