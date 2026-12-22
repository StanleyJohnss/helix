-- Project identity is the canonical working directory. This also covers
-- standalone chats, schedules and a project selected again in a new thread.
CREATE TABLE workspace_snapshots(
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    run TEXT REFERENCES runs ON DELETE SET NULL,
    fork TEXT,
    parent TEXT REFERENCES workspace_snapshots ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK(kind IN ('baseline','manual','base','safety','result')),
    label TEXT, created INTEGER NOT NULL, tree TEXT NOT NULL, head TEXT,
    pinned INTEGER NOT NULL DEFAULT 0, metadata TEXT NOT NULL CHECK(json_valid(metadata)),
    ignored TEXT NOT NULL, skipped TEXT NOT NULL, changed_files INTEGER NOT NULL,
    insertions INTEGER NOT NULL, deletions INTEGER NOT NULL
);
CREATE INDEX snapshots_context ON workspace_snapshots(project,fork,created);
CREATE INDEX snapshots_parent ON workspace_snapshots(parent);
CREATE INDEX snapshots_run ON workspace_snapshots(run);
CREATE UNIQUE INDEX one_baseline ON workspace_snapshots(run) WHERE kind='baseline';
CREATE UNIQUE INDEX one_fork_result ON workspace_snapshots(run) WHERE kind='result';

CREATE TABLE workspace_forks(
    id TEXT PRIMARY KEY, project TEXT NOT NULL, identity TEXT NOT NULL,
    run TEXT REFERENCES runs ON DELETE SET NULL, agent TEXT,
    base_snapshot TEXT REFERENCES workspace_snapshots ON DELETE SET NULL,
    created INTEGER NOT NULL, touched INTEGER NOT NULL, discarded INTEGER,
    pending TEXT CHECK(pending IN ('clone','discard'))
);
CREATE INDEX forks_project ON workspace_forks(project,discarded);
CREATE INDEX forks_base ON workspace_forks(base_snapshot);

ALTER TABLE jobs ADD COLUMN fork TEXT REFERENCES workspace_forks;
ALTER TABLE runs ADD COLUMN fork TEXT REFERENCES workspace_forks;
ALTER TABLE runs ADD COLUMN fork_pending INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runs ADD COLUMN workspace_head TEXT REFERENCES workspace_snapshots ON DELETE SET NULL;
CREATE INDEX runs_by_fork ON runs(fork) WHERE fork IS NOT NULL;
CREATE INDEX jobs_by_fork ON jobs(fork) WHERE fork IS NOT NULL;
CREATE INDEX runs_by_head ON runs(workspace_head) WHERE workspace_head IS NOT NULL;

-- The current merge base for uncheckpointed command edits. Keep only the
-- most recent observed value of a path, never an extra version per command.
-- A nonempty safety ID marks planned changes for an unfinished transfer.
-- An explicit restore can use them as a merge base. Recovery never writes
-- those changes back to the working directory.
CREATE TABLE workspace_edits(
    owner TEXT NOT NULL REFERENCES runs ON DELETE CASCADE,
    path BLOB NOT NULL, mode INTEGER, oid TEXT,
    safety TEXT NOT NULL DEFAULT '',
    PRIMARY KEY(owner,safety,path)
) WITHOUT ROWID;
CREATE TRIGGER retire_workspace_edits AFTER UPDATE OF status ON runs
WHEN NEW.parent IS NULL AND NEW.status IN ('completed','failed','cancelled')
BEGIN
    DELETE FROM workspace_edits WHERE owner=NEW.id;
END;
CREATE TABLE workspace_maintenance (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), day INTEGER NOT NULL
);
-- Keep the project discoverable until its private Git store is pruned,
-- even if the last history row was deleted just before a restart.
CREATE TABLE workspace_prune(project TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TRIGGER workspace_last_use AFTER UPDATE OF ended ON runs
WHEN NEW.ended IS NOT NULL
BEGIN
    UPDATE workspace_forks SET touched=max(touched,NEW.ended)
        WHERE run=NEW.id OR agent=NEW.id OR id=NEW.fork;
END;
PRAGMA user_version=9;
