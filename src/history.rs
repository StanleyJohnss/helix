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

    /// A fixed sequence, so a failure repeats.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % sides
        }
        fn pick<'a>(&mut self, list: &'a [String]) -> Option<&'a str> {
            (!list.is_empty()).then(|| list[self.roll(list.len())].as_str())
        }
    }

    fn ids(db: &Connection, sql: &str) -> Result<Vec<String>> {
        Ok(rows(db, sql, [])?
            .iter()
            .map(|id| s(id).to_owned())
            .collect())
    }

    /// The same join the interface performs in ListMerge.swift.
    fn merge(old: &Value, new: &Value, kind: &str) -> Value {
        let delta = new[kind].as_array().unwrap();
        let removed = new[format!("{kind}_removed")].as_array().unwrap();
        let mut list: Vec<Value> = old[kind]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                !removed.contains(&row["id"]) && !delta.iter().any(|d| d["id"] == row["id"])
            })
            .chain(delta)
            .cloned()
            .collect();
        list.sort_by_key(|row| {
            let field = if kind == "threads" {
                "updated"
            } else {
                "created"
            };
            (row[field].as_i64().unwrap(), row["seq"].as_i64().unwrap())
        });
        if kind == "threads" {
            list.reverse();
        }
        Value::Array(list)
    }

    #[tokio::test]
    async fn list_deltas_rebuild_the_full_lists_after_any_change() -> Result<()> {
        let (_tmp, app, _run) = crate::tests::setup().await?;
        let outside = tempfile::tempdir()?;
        let mut dice = Dice(7);
        let ask = async |args: Value| commands::handle(&app, "snapshot", &args, &uuid()).await;
        let mut shown = ask(json!({"windowed":true})).await?;
        assert!(shown["lists_after"].is_null());
        for step in 0..400 {
            for _ in 0..=dice.roll(3) {
                let (projects, threads, runs) = {
                    let db = app.db.lock();
                    (
                        ids(&db, "SELECT json_quote(id) FROM projects")?,
                        ids(&db, "SELECT json_quote(id) FROM threads")?,
                        ids(&db, "SELECT json_quote(id) FROM runs")?,
                    )
                };
                let project = dice.pick(&projects).map(str::to_owned);
                let thread = dice.pick(&threads).map(str::to_owned);
                // The shared folder needs a scheduled task in a chat without a project.
                let launched = ids(
                    &app.db.lock(),
                    "SELECT json_quote(r.id) FROM runs r JOIN threads t ON t.id=r.thread
                     WHERE r.scheduled AND t.project IS NULL",
                )?;
                let act = dice.roll(16);
                let run = if matches!(act, 13 | 14) && !launched.is_empty() {
                    dice.pick(&launched)
                } else {
                    dice.pick(&runs)
                }
                .map(str::to_owned);
                let number = dice.roll(5) as i64;
                let (cmd, args) = match act {
                    0 => {
                        // Only a folder outside Helix storage can be trusted.
                        let path = outside.path().join(uuid());
                        std::fs::create_dir(&path)?;
                        let folder = outside.path().join(uuid());
                        std::fs::create_dir(&folder)?;
                        (
                            "project.create",
                            json!({"name":format!("P{step}"),"path":path,"folders":[folder]}),
                        )
                    }
                    1 | 2 => ("thread.create", json!({"project":project})),
                    3 => (
                        "thread.rename",
                        json!({"thread":thread,"title":format!("T{step}")}),
                    ),
                    4 => ("thread.pin", json!({"thread":thread,"pinned":number > 1})),
                    5 => ("thread.assign", json!({"thread":thread,"project":project})),
                    6 => (
                        "project.trust",
                        json!({"project":project,"trusted":number > 1}),
                    ),
                    7 if number == 0 => ("project.delete", json!({"project":project})),
                    7 | 8 => ("thread.delete", json!({"thread":thread})),
                    9 | 10 => (
                        "send",
                        json!({"thread":thread,"text":format!("Task {step}")}),
                    ),
                    _ => {
                        // Direct writes cover each column that the lists read.
                        let Some(run) = run else { continue };
                        // Such as a second active run in one chat.
                        let _ = app.transaction(|db| {
                            match act {
                                11 => {
                                    let status = ["completed", "failed", "waiting", "running", "cancelled"][number as usize];
                                    db.execute("UPDATE runs SET status=? WHERE id=?", [status, &run])?
                                }
                                12 => db.execute(
                                    "UPDATE runs SET wake_at=nullif(?,0),scheduled=? WHERE id=?",
                                    params![number, number % 2, run],
                                )?,
                                13 => {
                                    event(db, &run, "status", "Queued", json!({"schedule":format!("s{number}")}))?;
                                    1
                                }
                                14 => match number {
                                    0 => db.execute("DELETE FROM events WHERE run=? AND kind='status'", [&run])?,
                                    1 => db.execute("UPDATE events SET data='{}' WHERE run=? AND kind='status'", [&run])?,
                                    _ => db.execute("UPDATE projects SET name=?1,created=?2 WHERE id=(SELECT project FROM threads WHERE id=(SELECT thread FROM runs WHERE id=?3))", params![format!("N{step}"), number, run])?,
                                },
                                _ => db.execute(
                                    "UPDATE threads SET updated=? WHERE id=(SELECT thread FROM runs WHERE id=?)",
                                    params![number, run],
                                )?,
                            };
                            Ok(())
                        });
                        continue;
                    }
                };
                // Refused commands are part of the mix.
                let _ = commands::handle(&app, cmd, &args, &uuid()).await;
            }
            let delta = ask(json!({"windowed":true,"lists_after":shown["cursor"]})).await?;
            let full = ask(json!({"windowed":true})).await?;
            assert_eq!(delta["lists_after"], shown["cursor"]);
            for kind in ["projects", "threads"] {
                assert_eq!(
                    merge(&shown, &delta, kind),
                    full[kind],
                    "{kind} at step {step}"
                );
            }
            assert_eq!(delta["thread"], full["thread"]);
            shown = full;
        }
        // A cursor from another service process gets complete lists.
        for cursor in [app.instance - 1, app.cursor.load(Ordering::Acquire) + 1] {
            let full = ask(json!({"windowed":true,"lists_after":cursor})).await?;
            assert!(full["lists_after"].is_null());
            assert_eq!(full["threads"], shown["threads"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_launch_event_alone_updates_the_folder_of_its_chat() -> Result<()> {
        let (_tmp, app, _run) = crate::tests::setup().await?;
        let chat = commands::handle(&app, "thread.create", &json!({}), &uuid()).await?;
        let args = json!({"thread":chat["id"],"text":"Check"});
        let run = commands::handle(&app, "send", &args, &uuid()).await?;
        let run = s(&run["run"]);
        app.transaction(|db| {
            db.execute("UPDATE runs SET scheduled=1 WHERE id=?", [run])?;
            Ok(())
        })?;
        for (sql, folder) in [
            (
                r#"INSERT INTO events(run,kind,at,revision,text,data) VALUES(?,'status',1,1,'','{"schedule":"a"}')"#,
                json!("a"),
            ),
            (
                r#"UPDATE events SET data='{"schedule":"b"}' WHERE run=? AND data LIKE '%"a"%'"#,
                json!("b"),
            ),
            (
                "UPDATE events SET data='{}' WHERE run=? AND kind='status'",
                Value::Null,
            ),
            (
                r#"UPDATE events SET data='{"schedule":"c"}' WHERE run=? AND kind='status'"#,
                json!("c"),
            ),
            (
                "DELETE FROM events WHERE run=? AND kind='status'",
                Value::Null,
            ),
        ] {
            let cursor = app.cursor.load(Ordering::Acquire);
            app.transaction(|db| Ok(db.execute(sql, [run])?))?;
            let args = json!({"windowed":true,"lists_after":cursor});
            let delta = commands::handle(&app, "snapshot", &args, &uuid()).await?;
            assert_eq!(delta["threads"][0]["id"], chat["id"], "{sql}");
            assert_eq!(delta["threads"][0]["task_folder"], folder, "{sql}");
        }
        Ok(())
    }

    /// The single query that `page` replaces, as the reference for its result.
    fn reference(
        db: &Connection,
        thread: &str,
        before: i64,
        after: i64,
        previous: i64,
    ) -> Result<Vec<i64>> {
        Ok(db
            .prepare_cached(
                "SELECT e.id FROM events e JOIN runs r ON e.run=r.id
                 WHERE r.thread=?1 AND e.id<?2 AND e.id>?3
                 UNION ALL
                 SELECT e.id FROM event_edits d JOIN events e ON e.id=d.event JOIN runs r ON r.id=e.run
                 WHERE ?4>0 AND d.cursor>?4 AND e.id<=?3 AND r.thread=?1
                 ORDER BY 1 DESC LIMIT ?5",
            )?
            .query_map(
                params![thread, before, after, previous, MAX_EVENTS + 1],
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    #[tokio::test]
    async fn merged_runs_page_like_one_sorted_history() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let other = commands::handle(&app, "thread.create", &json!({}), &uuid()).await?;
        let mut dice = Dice(11);
        let mut runs = vec![run.id.clone()];
        for thread in [&run.thread, &run.thread, &run.thread, s(&other["id"])] {
            app.transaction(|db| {
                db.execute("UPDATE runs SET status='completed'", [])?;
                Ok(())
            })?;
            let sent = commands::handle(
                &app,
                "send",
                &json!({"thread":thread,"text":"More"}),
                &uuid(),
            )
            .await?;
            runs.push(s(&sent["run"]).to_owned());
        }
        let first = app.cursor.load(Ordering::Acquire);
        // Long stretches of one run alternate with interleaved runs, and there
        // are more events than the direct scan covers.
        app.transaction(|db| {
            let mut current = 0;
            for index in 0..6000 {
                if index % 700 > 350 || dice.roll(200) == 0 {
                    current = dice.roll(runs.len());
                }
                event(db, &runs[current], "assistant", "Text", json!({}))?;
            }
            Ok(())
        })?;
        app.transaction(|db| {
            for _ in 0..300 {
                db.execute(
                    "UPDATE events SET text='Edited' WHERE id=?",
                    [dice.roll(6000) as i64],
                )?;
            }
            db.execute("DELETE FROM events WHERE id%97=0", [])?;
            Ok(())
        })?;
        let db = app.db.lock();
        let last: i64 = db.query_row("SELECT max(id) FROM events", [], |row| row.get(0))?;
        for case in 0..400 {
            let before = if case % 2 == 0 {
                i64::MAX
            } else {
                dice.roll(last as usize + 2) as i64
            };
            let after = match case % 4 {
                0 => 0,
                1 => last - dice.roll(700) as i64,
                2 => last - dice.roll(3) as i64,
                _ => dice.roll(last as usize + 1) as i64,
            };
            let previous = if case % 3 == 0 {
                0
            } else {
                first + dice.roll(3) as i64
            };
            for thread in [run.thread.as_str(), s(&other["id"]), "missing"] {
                let mut expected = reference(&db, thread, before, after, previous)?;
                let page = page(&db, Some(thread), before, after, previous)?;
                let earlier = expected.len() > MAX_EVENTS;
                expected.truncate(MAX_EVENTS);
                expected.reverse();
                let found: Vec<i64> = page
                    .events
                    .iter()
                    .map(|e| e["id"].as_i64().unwrap())
                    .collect();
                assert_eq!(
                    (found, page.earlier),
                    (expected, earlier),
                    "case {case}: {before} {after} {previous}"
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_wait_ends_with_the_first_change() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let cursor = app.cursor.load(Ordering::Acquire);
        let wait = |cursor: i64| {
            let app = app.clone();
            tokio::spawn(async move {
                commands::dispatch(&app, "snapshot.wait", json!({"cursor":cursor}), &uuid()).await
            })
        };
        // An outdated cursor returns at once.
        tokio::time::timeout(Duration::from_secs(5), wait(cursor - 1)).await???;
        let waiting = wait(cursor);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        app.transaction(|db| event(db, &run.id, "assistant", "New", json!({})).map(|_| ()))?;
        tokio::time::timeout(Duration::from_secs(5), waiting).await???;
        // The timeout does not run while the Mac sleeps, so waking ends a wait.
        let waiting = wait(app.cursor.load(Ordering::Acquire));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        app.power.signal();
        tokio::time::timeout(Duration::from_secs(5), waiting).await???;
        Ok(())
    }

    #[tokio::test]
    async fn a_poll_ends_when_its_interface_quits() -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let (_tmp, app, _run) = crate::tests::setup().await?;
        for (cmd, args) in [
            ("broker.next", json!({"hold_ms":15_000})),
            (
                "snapshot.wait",
                json!({"cursor":app.cursor.load(Ordering::Acquire)}),
            ),
        ] {
            let (mut client, server) = tokio::net::UnixStream::pair()?;
            let poll = tokio::spawn(ipc::serve(app.clone(), server));
            let request = json!({"cmd":cmd,"args":args,"id":uuid()});
            client.write_all(format!("{request}\n").as_bytes()).await?;
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!poll.is_finished(), "{cmd} returned without work");
            drop(client);
            tokio::time::timeout(Duration::from_secs(5), poll).await???;
        }
        Ok(())
    }
}
