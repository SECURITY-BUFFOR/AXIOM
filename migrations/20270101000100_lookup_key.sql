-- The key of the digests that sealed names and words are found by, itself sealed. The server
-- makes it when it is first needed, and it comes along with every backup.
CREATE TABLE lookup_key (
    id   boolean PRIMARY KEY DEFAULT true CHECK (id), -- there is only one row
    key  bytea NOT NULL
);

-- How many stored files a backup had to leave out, because they are not in the storage.
ALTER TABLE backup_log ADD COLUMN missing_files integer NOT NULL DEFAULT 0;
