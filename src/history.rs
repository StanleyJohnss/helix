//! Bound the first frame of a long conversation independently of the size of its
//! cold archive. The stable event ID, rather than a mutable offset, is the cursor.
use crate::*;

pub const MAX_EVENTS: usize = 500;
const PAGE_BYTES: usize = 4 * 1024 * 1024;

// Cursors expire on service restart. Keep one key per touched run, with no
// persistent log or replay on startup. Request receipts can arrive after
// completion (notably automatic titles), so an ended run is not immutable.
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE archive_size AS SELECT coalesce(sum(bytes),0) AS bytes FROM memory_blocks;
         CREATE TEMP TRIGGER archive_added AFTER INSERT ON main.memory_blocks BEGIN
             UPDATE archive_size SET bytes=bytes+new.bytes;
         END;
         CREATE TEMP TRIGGER archive_removed AFTER DELETE ON main.memory_blocks BEGIN
             UPDATE archive_size SET bytes=bytes-old.bytes;
         END;
         CREATE TEMP TRIGGER archive_resized AFTER UPDATE OF bytes ON main.memory_blocks BEGIN
             UPDATE archive_size SET bytes=bytes+new.bytes-old.bytes;
         END;
         CREATE TEMP TABLE run_edits(run TEXT PRIMARY KEY, cursor INTEGER NOT NULL) WITHOUT ROWID;
         CREATE INDEX temp.edited_runs ON run_edits(cursor);
         CREATE TEMP TRIGGER forget_run AFTER DELETE ON main.runs BEGIN
             DELETE FROM run_edits WHERE run=old.id;
         END;",
    )?;
    for (table, key) in [("runs", "id"), ("requests", "run")] {
        for op in ["INSERT", "UPDATE"] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER track_{table}_{op} AFTER {op} ON main.{table} BEGIN
                     INSERT INTO run_edits VALUES(new.{key},-1)
                     ON CONFLICT(run) DO UPDATE SET cursor=-1;
                 END;"
            ))?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Page {
    pub events: Vec<Value>,
    pub artifacts: Vec<Value>,
    pub earlier: bool,
}

pub fn before(db: &Connection, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?;
    let before = args["before"]
        .as_i64()
        .filter(|v| *v > 0)
        .context("Missing history boundary")?;
    let page = page(db, Some(thread), before, 0, 0)?;
    let mut result = json!({"thread":thread,"has_earlier":page.earlier});
    result["events"] = Value::Array(page.events);
    result["artifacts"] = Value::Array(page.artifacts);
    Ok(result)
}

pub fn snapshot(
    db: &Connection,
    thread: Option<&str>,
    after: &mut Option<i64>,
    previous: i64,
    windowed: bool,
) -> Result<Page> {
    if !windowed {
        let events = rows(
            db,
            "SELECT json_object('id',e.id,'run',run,'at',at,'kind',kind,'text',text,'data',json(data))
            FROM events e JOIN runs r ON e.run=r.id WHERE r.thread=?1 AND
            (e.id>?2 OR e.id IN (SELECT event FROM event_edits WHERE cursor>?3)) ORDER BY e.id",
            params![thread, after.unwrap_or(0), previous],
        )?;
        let artifacts = rows(
            db,
            "SELECT json_object('artifact_id',a.id,'run',run,'revision',a.revision,'manifest',json(manifest),'state',json(state))
            FROM artifacts a JOIN runs r ON r.id=a.run WHERE r.thread=? ORDER BY a.rowid",
            [thread],
        )?;
        return Ok(Page {
            events,
            artifacts,
            earlier: false,
        });
    }
    if let Some(boundary) = *after {
        let delta = page(db, thread, i64::MAX, boundary, previous)?;
        if !delta.earlier {
            return Ok(delta);
        }
        // A disconnected window may have missed an entire page. Never pass a
        // partial delta to the client with a cursor that skips the missing records.
        *after = None;
    }
    page(db, thread, i64::MAX, 0, 0)
}

// Select just the keys before building JSON and attaching potentially large
// manifests. Only changed artifacts accompany an incremental reply.
// The two disjoint ranges use separate indexes. Seek edits by cursor, and
// skip the per-run append scan altogether on an in-place stream update.
// Order the final lookup by primary key so the byte limit stops JSON work.
fn page(
    db: &Connection,
    thread: Option<&str>,
    before: i64,
    after: i64,
    previous: i64,
) -> Result<Page> {
    let mut stmt = db.prepare_cached(
        "WITH chosen AS MATERIALIZED (
          SELECT e.id FROM events e JOIN runs r ON e.run=r.id
          WHERE r.thread=?1 AND e.id<?2 AND e.id>?3 AND ?3<(SELECT max(id) FROM events)
          UNION ALL
          SELECT e.id FROM event_edits d INDEXED BY event_cursor CROSS JOIN events e ON e.id=d.event
          JOIN runs r ON r.id=e.run
          WHERE ?4>0 AND d.cursor>?4 AND e.id<=?3 AND r.thread=?1
          ORDER BY 1 DESC LIMIT ?5
        )
        SELECT json_object('id',e.id,'run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data)),
          CASE WHEN a.id IS NOT NULL THEN json_object(
              'artifact_id',a.id,'run',a.run,'revision',a.revision,'manifest',json(a.manifest),'state',json(a.state)) END
        FROM events e
        LEFT JOIN artifacts a ON e.kind='artifact' AND a.id=json_extract(e.data,'$.artifact_id') AND a.run=e.run
        WHERE e.id IN (SELECT id FROM chosen) ORDER BY e.id DESC",
    )?;
    let mut rows = stmt.query(params![thread, before, after, previous, MAX_EVENTS + 1])?;
    let mut result = Page::default();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        let record = row.get_ref(0)?.as_str()?;
        let artifact = row.get_ref(1)?.as_str_or_null()?;
        bytes += record.len() + artifact.map_or(0, str::len) + 2;
        if result.events.len() == MAX_EVENTS || (bytes > PAGE_BYTES && !result.events.is_empty()) {
            result.earlier = true;
            break;
        }
        result.events.push(serde_json::from_str(record)?);
        if let Some(artifact) = artifact {
            result.artifacts.push(serde_json::from_str(artifact)?);
        }
    }
    result.events.reverse();
    result.artifacts.reverse();
    Ok(result)
}
