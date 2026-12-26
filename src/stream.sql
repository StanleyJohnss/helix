CREATE TEMP TABLE event_edits(event INTEGER PRIMARY KEY, cursor INTEGER NOT NULL);
CREATE INDEX temp.event_cursor ON event_edits(cursor);
CREATE TEMP TABLE stream_overlay(event INTEGER PRIMARY KEY, tail TEXT NOT NULL);
CREATE TEMP VIEW live_events AS
    SELECT e.id,e.run,e.kind,e.at,e.revision,
        CASE WHEN o.event IS NULL THEN e.text ELSE e.text||o.tail END AS text,e.data,e.source
    FROM main.events e LEFT JOIN stream_overlay o ON o.event=e.id;
CREATE TEMP TRIGGER record_edit AFTER UPDATE OF text,kind,data ON main.events
BEGIN
    INSERT INTO event_edits VALUES(new.id,-1) ON CONFLICT(event) DO UPDATE SET cursor=-1;
END;
CREATE TEMP TRIGGER forget_edit AFTER DELETE ON main.events
BEGIN
    DELETE FROM event_edits WHERE event=old.id;
    DELETE FROM stream_overlay WHERE event=old.id;
END;
CREATE TEMP TRIGGER checkpoint_stream AFTER UPDATE OF text ON main.events
WHEN EXISTS(SELECT 1 FROM stream_overlay WHERE event=new.id)
BEGIN
    DELETE FROM stream_overlay WHERE event=new.id;
    DELETE FROM stream_chunks WHERE event=new.id;
END;
-- Restore the last acknowledged fragments before interrupting unfinished turns.
INSERT INTO stream_overlay SELECT event,group_concat(delta,'' ORDER BY rowid)
    FROM stream_chunks GROUP BY event;
