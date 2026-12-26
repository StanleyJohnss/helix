-- Edit cursors expire with the service. Keep crash recovery independent of them.
DROP TRIGGER record_edit;
DROP TABLE event_edits;
CREATE TABLE stream_chunks(
    event INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    delta TEXT NOT NULL
);
CREATE INDEX chunks_by_event ON stream_chunks(event);
CREATE INDEX questions_by_run ON questions(run);
CREATE INDEX unfinished_messages ON events(run) WHERE kind IN ('assistant','commentary','summary') AND json_extract(data,'$.streaming')=1;
CREATE INDEX unfinished_searches ON events(run) WHERE kind='activity' AND json_extract(data,'$.tool')='web_search' AND json_extract(data,'$.status')='running';
CREATE INDEX memory_event ON memory_blocks(run,event_key);
CREATE INDEX requests_started ON requests(started_ms);
CREATE INDEX memory_age ON memory_blocks(kind,observed);
CREATE INDEX threads_project ON threads(project);
CREATE INDEX runs_root ON runs(root_run);
CREATE INDEX runs_ended ON runs(ended);
CREATE INDEX forks_run ON workspace_forks(run);
CREATE INDEX forks_agent ON workspace_forks(agent);
CREATE INDEX effects_run ON effects(run);
CREATE INDEX artifacts_run ON artifacts(run);

-- Index only finished messages. No second copy of the original text.
CREATE VIRTUAL TABLE message_fts USING fts5(text, content='', contentless_delete=1,
    tokenize='trigram case_sensitive 1', detail=none);
INSERT INTO message_fts(message_fts,rank) VALUES('secure-delete',1);
CREATE VIEW searchable AS SELECT id,text FROM events
    WHERE kind IN ('user','answer','assistant') AND NOT coalesce(json_extract(data,'$.streaming'),0);
INSERT INTO message_fts(rowid,text) SELECT id,text FROM searchable;
CREATE TRIGGER index_message AFTER INSERT ON events WHEN new.kind IN ('user','answer','assistant')
BEGIN
    INSERT INTO message_fts(rowid,text) SELECT id,text FROM searchable WHERE id=new.id;
END;
CREATE TRIGGER replace_message AFTER UPDATE OF text,kind,data,id ON events
WHEN old.kind IN ('user','answer','assistant') OR new.kind IN ('user','answer','assistant')
BEGIN
    DELETE FROM message_fts WHERE rowid=old.id;
    INSERT INTO message_fts(rowid,text) SELECT id,text FROM searchable WHERE id=new.id;
END;
CREATE TRIGGER forget_message AFTER DELETE ON events WHEN old.kind IN ('user','answer','assistant')
BEGIN
    DELETE FROM message_fts WHERE rowid=old.id;
END;
-- The trigram tokenizer can stop at a NUL. Check these rare rows in full.
CREATE INDEX message_nul ON events(id) WHERE instr(text,char(0))>0 AND kind IN ('user','answer','assistant');
PRAGMA user_version=10;
