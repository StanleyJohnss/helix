//! Bound the first frame of a long conversation independently of the size of its
//! cold archive. The stable event ID, rather than a mutable offset, is the cursor.
use crate::*;

const MAX_EVENTS: usize = 500;
const PAGE_BYTES: usize = 4 * 1024 * 1024;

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
    Ok(
        json!({"thread":thread, "events":page.events,"artifacts":page.artifacts,"has_earlier":page.earlier}),
    )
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
          WHERE r.thread=?1 AND e.id<?2 AND
          (e.id>?3 OR (?4>0 AND e.id IN (SELECT event FROM event_edits WHERE cursor>?4)))
          ORDER BY e.id DESC LIMIT ?5
        )
        SELECT json_object('id',e.id,'run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data)),
          CASE WHEN a.id IS NOT NULL THEN json_object(
              'artifact_id',a.id,'run',a.run,'revision',a.revision,'manifest',json(a.manifest),'state',json(a.state)) END
        FROM chosen c JOIN events e ON e.id=c.id
        LEFT JOIN artifacts a ON e.kind='artifact' AND a.id=json_extract(e.data,'$.artifact_id') AND a.run=e.run
        ORDER BY e.id DESC",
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
