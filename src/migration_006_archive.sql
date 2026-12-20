-- Older stores constrained shared=1 to files. Replace just that column,
-- retaining block IDs, sequence numbers, replay views and original files.
DROP INDEX memory_public;
ALTER TABLE memory_blocks RENAME COLUMN shared TO shared_file;
ALTER TABLE memory_blocks ADD COLUMN shared INTEGER NOT NULL DEFAULT 0 CHECK(shared IN (0,1));

-- A linked standalone chat or a chat moved between projects can carry
-- material from its previous workspace. Keep that history private.
UPDATE memory_blocks AS b SET shared=1
WHERE shared_file=1 OR (
    kind<>'file' AND EXISTS(
        SELECT 1 FROM runs r JOIN threads t ON r.thread=t.id JOIN projects p ON t.project=p.id
        WHERE r.id=b.run AND r.parent IS NULL AND r.thread=b.thread
              AND p.id=b.project AND p.path=r.cwd
    ) AND NOT EXISTS(
        SELECT 1 FROM memory_scope_limits s WHERE s.project=b.project AND s.thread=b.thread
    )
);
ALTER TABLE memory_blocks DROP COLUMN shared_file;
CREATE INDEX memory_public ON memory_blocks(project, seq) WHERE shared=1;
