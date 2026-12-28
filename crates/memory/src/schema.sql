-- A new or restored store must never collect another database's staging files.
CREATE TABLE IF NOT EXISTS memory_store (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    nonce TEXT NOT NULL
);
INSERT OR IGNORE INTO memory_store VALUES(1,lower(hex(randomblob(16))));

CREATE TABLE IF NOT EXISTS memory_blocks (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL,
    thread TEXT NOT NULL,
    run TEXT NOT NULL,
    event_key TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('user','signal','exchange','file')),
    observed INTEGER NOT NULL DEFAULT (unixepoch()),
    label TEXT NOT NULL,
    shared INTEGER NOT NULL DEFAULT 0 CHECK(shared IN (0,1)),
    items TEXT,
    bytes INTEGER NOT NULL,
    digest TEXT NOT NULL,
    binary INTEGER NOT NULL,
    redacted INTEGER NOT NULL,
    UNIQUE (project, thread, run, event_key)
);
CREATE INDEX IF NOT EXISTS memory_chronology ON memory_blocks(project, thread, seq);
CREATE INDEX IF NOT EXISTS memory_public ON memory_blocks(project, seq) WHERE shared=1;

-- Pending searchable copies are reproducible from committed replay items.
CREATE TABLE IF NOT EXISTS memory_pending_sync (
    id TEXT PRIMARY KEY NOT NULL REFERENCES memory_blocks(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS memory_revisions (
    project TEXT NOT NULL,
    thread TEXT NOT NULL,
    revision INTEGER NOT NULL,
    run TEXT NOT NULL,
    changed INTEGER NOT NULL DEFAULT (unixepoch()),
    operation TEXT NOT NULL,
    parent INTEGER NOT NULL,
    restored_from INTEGER,
    state TEXT NOT NULL,
    note_anchors TEXT,
    snapshot_after INTEGER,
    PRIMARY KEY(project, thread, revision)
);

-- The transaction revokes access first. Disk cleanup is restartable.
CREATE TABLE IF NOT EXISTS memory_unlink (id TEXT PRIMARY KEY NOT NULL);
CREATE TRIGGER IF NOT EXISTS memory_tombstone AFTER DELETE ON memory_blocks
BEGIN
    INSERT OR IGNORE INTO memory_unlink(id) VALUES (old.id);
END;

-- Archive copies that the service keeps for messages which are not yet history.
CREATE TABLE IF NOT EXISTS memory_held (id TEXT PRIMARY KEY NOT NULL);

-- Immutable, service-derived alternatives for delivery. A user role can never
-- disappear when an attachment is omitted. Older stores are indexed on open.
CREATE TABLE IF NOT EXISTS memory_views (
    owner TEXT PRIMARY KEY REFERENCES memory_blocks(id) ON DELETE CASCADE,
    original_bytes INTEGER NOT NULL,
    compact TEXT,
    slots TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS memory_remove_view AFTER DELETE ON memory_blocks
BEGIN
    DELETE FROM memory_views WHERE owner=old.id;
END;

-- Earlier revisions keep their original source IDs for provenance. A return
-- to a previous project must never reactivate an earlier external selection.
CREATE TABLE IF NOT EXISTS memory_scope_limits (
    project TEXT NOT NULL,
    thread TEXT NOT NULL,
    through_revision INTEGER NOT NULL,
    PRIMARY KEY(project, thread)
);

-- Visible image bodies can be prepared without scanning full replay records.
CREATE TABLE IF NOT EXISTS memory_images (
    owner TEXT NOT NULL REFERENCES memory_blocks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    source TEXT NOT NULL,
    mime TEXT NOT NULL,
    slot TEXT NOT NULL,
    PRIMARY KEY(owner,position)
) WITHOUT ROWID;
