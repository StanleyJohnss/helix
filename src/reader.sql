CREATE TEMP TABLE event_edits(event INTEGER PRIMARY KEY, cursor INTEGER NOT NULL);
CREATE INDEX temp.event_cursor ON event_edits(cursor);
CREATE TEMP TABLE stream_overlay(event INTEGER PRIMARY KEY, tail TEXT NOT NULL);
CREATE TEMP VIEW live_events AS
    SELECT e.id,e.run,e.kind,e.at,e.revision,
        CASE WHEN o.event IS NULL THEN e.text ELSE e.text||o.tail END AS text,e.data,e.source
    FROM main.events e LEFT JOIN stream_overlay o ON o.event=e.id;

-- An explicit agent speed belongs to its assignment. Older agents and
-- ordinary launches inherit the first user message, including legacy Fast.
CREATE TEMP VIEW run_speeds AS
    SELECT r.id, nullif(coalesce(
        CASE WHEN r.parent IS NOT NULL THEN (
            SELECT json_extract(e.data,'$.speed') FROM main.events e
            WHERE e.run=r.id AND e.kind='activity' AND json_extract(e.data,'$.tool')='agent'
            ORDER BY e.id LIMIT 1
        ) END,
        (SELECT coalesce(json_extract(e.data,'$.speed'),if(json_extract(e.data,'$.fast'),'priority'))
         FROM main.events e WHERE e.run=r.root_run AND e.kind='user' ORDER BY e.id LIMIT 1)
    ),'standard') AS speed FROM main.runs r;
