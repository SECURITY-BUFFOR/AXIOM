-- Nothing reads the value of the cookie, so it is not stored at all, not even sealed.
ALTER TABLE sessions DROP COLUMN sealed_key;
