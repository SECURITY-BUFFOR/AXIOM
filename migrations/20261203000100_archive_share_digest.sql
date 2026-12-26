-- Archiving: a digest of every key part's share, so that a share submitted for a
-- restore can be checked before it is used. The digest is SHA3-256 over the key part id and
-- the share; the share itself is only ever stored encrypted to its holder's OpenPGP key (and,
-- sealed, while a restore is in progress).
ALTER TABLE archive_key_parts ADD COLUMN share_digest bytea NOT NULL DEFAULT '\x'::bytea;
ALTER TABLE archive_key_parts ALTER COLUMN share_digest DROP DEFAULT;
CREATE INDEX archive_key_parts_archive ON archive_key_parts (archive_id);
