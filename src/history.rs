//! Bound the first frame of a long conversation independently of the size of its
//! cold archive. The stable event ID, rather than a mutable offset, is the cursor.
use crate::*;
use std::collections::BTreeSet;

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
         END;
         CREATE TEMP TRIGGER expire_changes AFTER DELETE ON main.workspace_changes
             WHEN EXISTS(SELECT 1 FROM runs WHERE id=old.run) BEGIN
             INSERT INTO run_edits VALUES(old.run,-1)
             ON CONFLICT(run) DO UPDATE SET cursor=-1;
         END;
         CREATE TEMP TABLE list_edits(kind TEXT, id TEXT, cursor INTEGER NOT NULL, PRIMARY KEY(kind,id)) WITHOUT ROWID;
         CREATE INDEX temp.edited_lists ON list_edits(kind,cursor);",
    )?;
    track_lists(db)?;
    for (table, key) in [
        ("runs", "id"),
        ("requests", "run"),
        ("workspace_changes", "run"),
    ] {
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

/// Remember which rows of the chat and project lists differ from an earlier
/// snapshot, including removed ones. Every column that `chats::list` reads needs
/// a trigger here. A cascade fires the triggers of the child rows as well.
fn track_lists(db: &Connection) -> Result<()> {
    let schedule =
        |row: &str| format!("{row}.kind='status' AND json_type({row}.data,'$.schedule')='text'");
    let of_run = |row: &str| format!("(SELECT thread FROM runs WHERE id={row}.run)");
    let mut triggers = vec![];
    for (table, kind, key) in [
        ("threads", "thread", "id"),
        ("projects", "project", "id"),
        ("project_folders", "project", "project"),
    ] {
        triggers.push((table, "INSERT", kind, format!("new.{key}"), None));
        triggers.push((table, "UPDATE", kind, format!("old.{key}"), None));
        triggers.push((table, "UPDATE", kind, format!("new.{key}"), None));
        triggers.push((table, "DELETE", kind, format!("old.{key}"), None));
    }
    let run = "UPDATE OF status,wake_at,thread,parent,scheduled";
    triggers.push(("runs", "INSERT", "thread", "new.thread".into(), None));
    triggers.push(("runs", run, "thread", "old.thread".into(), None));
    triggers.push(("runs", run, "thread", "new.thread".into(), None));
    triggers.push(("runs", "DELETE", "thread", "old.thread".into(), None));
    // The launch event of a scheduled task names the chat's shared folder.
    let event = "UPDATE OF kind,data,run";
    for (op, row) in [
        ("INSERT", "new"),
        (event, "old"),
        (event, "new"),
        ("DELETE", "old"),
    ] {
        triggers.push(("events", op, "thread", of_run(row), Some(schedule(row))));
    }
    for (index, (table, op, kind, id, when)) in triggers.into_iter().enumerate() {
        let when = when.map(|sql| format!("WHEN {sql}")).unwrap_or_default();
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER track_list_{index} AFTER {op} ON main.{table} {when} BEGIN
                 INSERT INTO list_edits SELECT '{kind}',{id},-1 WHERE {id} IS NOT NULL
                 ON CONFLICT(kind,id) DO UPDATE SET cursor=-1;
             END;"
        ))?;
    }
    Ok(())
}

/// A list row changed outside the database, such as a project's trust marker.
pub fn touch(db: &Connection, kind: &str, id: &str) -> Result<()> {
    db.execute(
        "INSERT INTO list_edits VALUES(?,?,-1) ON CONFLICT(kind,id) DO UPDATE SET cursor=-1",
        params![kind, id],
    )?;
    Ok(())
}

/// IDs that left a list after `previous`.
pub fn removed(db: &Connection, kind: &str, previous: i64) -> Result<Vec<Value>> {
    let table = if kind == "thread" {
        "threads"
    } else {
        "projects"
    };
    rows(
        db,
        &format!(
            "SELECT json_quote(id) FROM list_edits d WHERE kind=?1 AND cursor>?2
             AND NOT EXISTS(SELECT 1 FROM {table} WHERE id=d.id)"
        ),
        params![kind, previous],
    )
}

#[derive(Default)]
pub struct Page {
    pub events: Vec<Value>,
    pub artifacts: Vec<Value>,
    /// Messages of a partly loaded turn that are older than `events`.
    pub kept: Vec<Value>,
    pub earlier: bool,
}

pub fn before(db: &Connection, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?;
    let before = args["before"]
        .as_i64()
        .filter(|v| *v > 0)
        .context("Missing history boundary")?;
    let mut page = page(db, Some(thread), before, 0, 0)?;
    keep(db, thread, &mut page, Some(before))?;
    Ok(reply(thread, page))
}

/// The page that ends with `event`, for a reader who holds nothing yet.
pub fn around(db: &Connection, thread: &str, event: i64) -> Result<Value> {
    let mut page = page(db, Some(thread), event + 1, 0, 0)?;
    keep(db, thread, &mut page, None)?;
    Ok(reply(thread, page))
}

fn reply(thread: &str, page: Page) -> Value {
    let mut result = json!({"thread":thread,"has_earlier":page.earlier});
    result["events"] = Value::Array(page.events);
    result["artifacts"] = Value::Array(page.artifacts);
    result["kept"] = Value::Array(page.kept);
    result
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
            FROM live_events e JOIN runs r ON e.run=r.id WHERE r.thread=?1 AND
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
            ..Page::default()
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
    let mut result = page(db, thread, i64::MAX, 0, 0)?;
    if let Some(thread) = thread {
        keep(db, thread, &mut result, None)?;
    }
    Ok(result)
}

/// The newest matching event IDs in descending order, at most `MAX_EVENTS + 1`.
/// Sorting the whole chat for one page made every page as slow as its history.
/// Each run's events are already ordered by index, so merge the runs instead.
fn newest(db: &Connection, thread: &str, before: i64, after: i64) -> Result<Vec<i64>> {
    // Few events were added anywhere since a recent boundary. Check those
    // directly instead of looking into each run of the chat.
    const RECENT: i64 = 4096;
    let last: i64 = db
        .prepare_cached("SELECT coalesce(max(id),0) FROM events")?
        .query_row([], |row| row.get(0))?;
    if last <= after {
        return Ok(vec![]);
    }
    if after > 0 && last - after <= RECENT {
        return Ok(db
            .prepare_cached(
                "SELECT e.id FROM events e CROSS JOIN runs r ON r.id=e.run
                 WHERE e.id>?1 AND e.id<?2 AND r.thread=?3 ORDER BY e.id DESC LIMIT ?4",
            )?
            .query_map(params![after, before, thread, MAX_EVENTS + 1], |row| {
                row.get(0)
            })?
            .collect::<rusqlite::Result<_>>()?);
    }
    let mut heads: std::collections::BinaryHeap<(i64, String)> = db
        .prepare_cached(
            "SELECT (SELECT max(id) FROM events WHERE run=r.id AND id>?2 AND id<?3),r.id
             FROM runs r WHERE r.thread=?1",
        )?
        .query_map(params![thread, after, before], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get(1)?))
        })?
        .filter_map(|row| match row {
            Ok((id, run)) => id.map(|id| Ok((id, run))),
            Err(error) => Some(Err(error)),
        })
        .collect::<rusqlite::Result<_>>()?;
    let mut ids = vec![];
    let mut run_events = db.prepare_cached(
        "SELECT id FROM events WHERE run=?1 AND id<=?2 AND id>?3 ORDER BY id DESC",
    )?;
    while let Some((head, run)) = heads.pop() {
        // Take this run's events until another run has a newer one.
        let next = heads.peek().map_or(after, |(id, _)| *id);
        let mut rows = run_events.query(params![run, head, after])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if id < next {
                heads.push((id, run));
                break;
            }
            ids.push(id);
            if ids.len() > MAX_EVENTS {
                return Ok(ids);
            }
        }
    }
    Ok(ids)
}

// Select just the keys before building JSON and attaching potentially large
// manifests. Only changed artifacts accompany an incremental reply.
// Appended and edited events are disjoint ranges with separate indexes.
// Read records newest first so the byte limit stops JSON work.
fn page(
    db: &Connection,
    thread: Option<&str>,
    before: i64,
    after: i64,
    previous: i64,
) -> Result<Page> {
    let mut result = Page::default();
    let Some(thread) = thread else {
        return Ok(result);
    };
    let mut ids = newest(db, thread, before, after)?;
    if previous > 0 && ids.len() <= MAX_EVENTS {
        // Every edited ID is at or below the boundary, so it follows the others.
        let edited = db
            .prepare_cached(
                "SELECT e.id FROM event_edits d INDEXED BY event_cursor CROSS JOIN events e ON e.id=d.event
                 JOIN runs r ON r.id=e.run
                 WHERE d.cursor>?1 AND e.id<=?2 AND r.thread=?3 ORDER BY e.id DESC LIMIT ?4",
            )?
            .query_map(
                params![previous, after, thread, MAX_EVENTS + 1 - ids.len()],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        ids.extend(edited);
    }
    let mut record = db.prepare_cached(
        "SELECT json_object('id',e.id,'run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data)),
          CASE WHEN a.id IS NOT NULL THEN json_object(
              'artifact_id',a.id,'run',a.run,'revision',a.revision,'manifest',json(a.manifest),'state',json(a.state)) END
        FROM json_each(?1) AS ids CROSS JOIN live_events e ON e.id=ids.value
        LEFT JOIN artifacts a ON e.kind='artifact' AND a.id=json_extract(e.data,'$.artifact_id') AND a.run=e.run",
    )?;
    let mut bytes = 0;
    let mut rows = record.query([serde_json::to_string(&ids)?])?;
    while let Some(row) = rows.next()? {
        let event = row.get_ref(0)?.as_str()?;
        let artifact = row.get_ref(1)?.as_str_or_null()?;
        bytes += event.len() + artifact.map_or(0, str::len) + 2;
        if result.events.len() == MAX_EVENTS || (bytes > PAGE_BYTES && !result.events.is_empty()) {
            result.earlier = true;
            break;
        }
        result.events.push(serde_json::from_str(event)?);
        if let Some(artifact) = artifact {
            result.artifacts.push(serde_json::from_str(artifact)?);
        }
    }
    result.events.reverse();
    result.artifacts.reverse();
    Ok(result)
}

/// A cancelled job can report back after the next turn has begun. Keep the
/// messages of every turn crossing this page, even when a late receipt owns
/// its first event. The reader already has the turn at the paging boundary.
fn keep(db: &Connection, thread: &str, result: &mut Page, held: Option<i64>) -> Result<()> {
    let Some(first) = result.events.first().filter(|_| result.earlier) else {
        return Ok(());
    };
    let visible: BTreeSet<_> = result.events.iter().map(|e| s(&e["run"])).collect();
    let mut query = db.prepare_cached(
        "WITH turns(root) AS (
           SELECT root_run FROM runs WHERE id IN (SELECT value FROM json_each(?3))
           UNION SELECT (SELECT id FROM runs WHERE thread=?1 AND parent IS NULL ORDER BY rowid DESC LIMIT 1)
                 WHERE ?4 IS NULL
           EXCEPT SELECT r.root_run FROM events e JOIN runs r ON r.id=e.run WHERE e.id=?4
         )
         SELECT json_object('id',e.id,'run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data)),
          CASE WHEN a.id IS NOT NULL THEN json_object(
              'artifact_id',a.id,'run',a.run,'revision',a.revision,'manifest',json(a.manifest),'state',json(a.state)) END
        FROM runs r CROSS JOIN events e ON e.run=r.id
        LEFT JOIN artifacts a ON e.kind='artifact' AND a.id=json_extract(e.data,'$.artifact_id') AND a.run=e.run
        WHERE r.thread=?1 AND e.id<?2 AND r.root_run IN (SELECT root FROM turns)
          AND (e.kind IN ('ask','artifact','error') OR r.parent IS NULL AND e.kind IN ('user','answer','assistant'))
        ORDER BY e.id",
    )?;
    let mut rows = query.query(params![
        thread,
        first["id"].as_i64(),
        serde_json::to_string(&visible)?,
        held
    ])?;
    let mut artifacts = vec![];
    while let Some(row) = rows.next()? {
        result
            .kept
            .push(serde_json::from_str(row.get_ref(0)?.as_str()?)?);
        if let Some(artifact) = row.get_ref(1)?.as_str_or_null()? {
            artifacts.push(serde_json::from_str(artifact)?);
        }
    }
    result.artifacts.splice(0..0, artifacts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interleaved_receipts_keep_each_visible_turns_prompt() -> Result<()> {
        let (_tmp, app, first) = crate::tests::setup().await?;
        let send = async |text: &str| {
            commands::handle(
                &app,
                "send",
                &json!({"thread":first.thread, "text":text}),
                &uuid(),
            )
            .await
        };
        app.db
            .lock()
            .execute("UPDATE runs SET status='cancelled' WHERE id=?", [&first.id])?;
        let middle = send("Second prompt").await?;
        app.transaction(|db| {
            // The cancelled job finishes after the next message was sent.
            event(db, &first.id, "job", "Cancelled", json!({}))?;
            event(
                db,
                s(&middle["run"]),
                "assistant",
                "Second answer",
                json!({}),
            )?;
            db.execute(
                "UPDATE runs SET status='completed' WHERE id=?",
                [s(&middle["run"])],
            )?;
            Ok(())
        })?;
        let latest = send("Third prompt").await?;
        app.transaction(|db| {
            let late: i64 = db.query_row(
                "SELECT max(id) FROM events WHERE run=?",
                [&first.id],
                |row| row.get(0),
            )?;
            let count: usize =
                db.query_row("SELECT count(*) FROM events WHERE id>=?", [late], |row| {
                    row.get(0)
                })?;
            for _ in count..MAX_EVENTS {
                event(db, s(&latest["run"]), "commentary", "Working", json!({}))?;
            }
            let page = snapshot(db, Some(&first.thread), &mut None, 0, true)?;
            assert_eq!(page.events[0]["id"], late);
            assert!(page.kept.iter().any(|e| e["text"] == "Second prompt"));
            Ok(())
        })
    }
}
