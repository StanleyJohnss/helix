CREATE TEMP TABLE event_edits(event INTEGER PRIMARY KEY, cursor INTEGER NOT NULL);
CREATE INDEX temp.event_cursor ON event_edits(cursor);
CREATE TEMP TABLE stream_overlay(event INTEGER PRIMARY KEY, tail TEXT NOT NULL);
CREATE TEMP VIEW live_events AS
    SELECT e.id,e.run,e.kind,e.at,e.revision,
        CASE WHEN o.event IS NULL THEN e.text ELSE e.text||o.tail END AS text,e.data,e.source
    FROM main.events e LEFT JOIN stream_overlay o ON o.event=e.id;
