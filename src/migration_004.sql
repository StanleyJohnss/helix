-- Preserve row IDs, foreign keys, replies and scheduled run history. Bundled
-- SQLite supports dropping this column constraint without rebuilding threads.
ALTER TABLE threads ALTER COLUMN project DROP NOT NULL;
ALTER TABLE threads ADD COLUMN pinned_at INTEGER;
CREATE INDEX jobs_by_run ON jobs(run);
CREATE INDEX tool_operation ON events(run, json_extract(data,'$.operation_id')) WHERE kind='tool';
PRAGMA user_version=4;
