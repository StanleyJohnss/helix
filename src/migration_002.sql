-- Keep the event ID stable while streaming, and send only changed rows on reconnect.
CREATE TABLE event_edits(
    event INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
    cursor INTEGER NOT NULL
);
CREATE INDEX event_cursor ON event_edits(cursor);
CREATE TRIGGER record_edit AFTER UPDATE OF text, kind, data ON events
BEGIN
    INSERT OR REPLACE INTO event_edits VALUES(new.id,-1);
END;

-- No request or response content belongs in the usage ledger.
CREATE TABLE requests(
    id TEXT PRIMARY KEY, run TEXT NOT NULL REFERENCES runs ON DELETE CASCADE,
    revision INTEGER NOT NULL, kind TEXT NOT NULL, started_ms INTEGER NOT NULL,
    duration_ms INTEGER, status TEXT NOT NULL, input INTEGER, output INTEGER, cached INTEGER
);
CREATE INDEX requests_by_run ON requests(run,started_ms);
PRAGMA user_version=2;

-- UI actions are retried only when a fresh visible session can be consulted.
CREATE TABLE interface_waits(
    run TEXT PRIMARY KEY REFERENCES runs ON DELETE CASCADE,
    revision INTEGER NOT NULL, operation TEXT NOT NULL UNIQUE
);
