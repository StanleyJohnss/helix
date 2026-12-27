//! Pin the WAL end mark and the process-local cursors together. Only the
//! writer can see the startup transaction before the update health handshake.
use crate::*;
use rusqlite::OpenFlags;

#[derive(Default)]
pub struct Reader {
    db: Option<Connection>,
    lists: Lists,
    edits: (i64, i64),
}

#[derive(Default)]
struct Lists(HashMap<&'static str, (i64, Option<String>, i64, Value)>);

impl Lists {
    fn get(
        &mut self,
        db: &Connection,
        name: &'static str,
        thread: Option<&str>,
        time: i64,
        load: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        let version = db
            .prepare_cached("SELECT version FROM dirty WHERE name=?")?
            .query_row([name], |r| r.get(0))?;
        if let Some((old, selection, at, value)) = self.0.get(name)
            && *old == version
            && selection.as_deref() == thread
            && *at == time
        {
            return Ok(value.clone());
        }
        let value = load()?;
        self.0.insert(
            name,
            (version, thread.map(str::to_owned), time, value.clone()),
        );
        Ok(value)
    }
}

// These versions are transactional. A rollback cannot invalidate a later read.
pub fn track(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE dirty(name TEXT PRIMARY KEY, version INTEGER NOT NULL) WITHOUT ROWID;
         INSERT INTO dirty VALUES('deleted_edits',0);
         CREATE TEMP TRIGGER reset_edits AFTER DELETE ON event_edits BEGIN
             UPDATE dirty SET version=version+1 WHERE name='deleted_edits';
         END;",
    )?;
    // Each table needs only one trigger per operation, even when a run
    // invalidates several lists. Install them once after startup recovery.
    db.execute_batch(
        "INSERT INTO dirty VALUES ('questions',0),('followups',0),
                                  ('jobs',0),('subagents',0),('schedules',0);",
    )?;
    for (table, lists) in [
        ("questions", "'questions'"),
        ("inbox", "'followups'"),
        ("jobs", "'jobs'"),
        ("runs", "'questions','followups','jobs','subagents'"),
        ("events", "'jobs','subagents'"),
        ("stream_overlay", "'subagents'"),
        ("calendar_tasks", "'schedules'"),
        ("calendar_history", "'schedules'"),
        ("calendar_triggers", "'schedules'"),
        ("calendar_trigger_runs", "'schedules'"),
    ] {
        let schema = if table == "stream_overlay" {
            "temp"
        } else {
            "main"
        };
        for op in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER dirty_{table}_{op} AFTER {op} ON {schema}.{table}
                 BEGIN UPDATE dirty SET version=version+1 WHERE name IN ({lists}); END;"
            ))?;
        }
    }
    Ok(())
}

pub async fn read(app: &App, args: Value) -> Result<Value> {
    let cursor = app.cursor.load(Ordering::Acquire);
    if args["cursor"] == cursor {
        return Ok(json!({"cursor":cursor,"unchanged":true}));
    }
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let mut reader = app.snapshots.lock();
        let Reader { db, lists, edits } = &mut *reader;
        let reader = if let Some(reader) = db {
            reader
        } else {
            let conn = Connection::open_with_flags(
                app.root.join("history.sqlite3"),
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            conn.busy_timeout(Duration::from_secs(4))?;
            conn.execute_batch(
                "PRAGMA temp_store=MEMORY;
                CREATE TEMP TABLE run_edits(run TEXT PRIMARY KEY,cursor INTEGER);
                CREATE TEMP TABLE list_edits(kind TEXT,id TEXT,cursor INTEGER);
                CREATE TEMP TABLE archive_size(bytes INTEGER);
                CREATE TEMP TABLE dirty(name TEXT PRIMARY KEY,version INTEGER);",
            )?;
            conn.execute_batch(include_str!("reader.sql"))?;
            db.insert(conn)
        };
        let (publication, settings) = config::snapshot(&app.root);
        let writer = app.db.lock();
        drop(publication);
        let cursor = app.cursor.load(Ordering::Acquire);
        if !writer.is_autocommit() {
            let result = build(
                &app,
                &args,
                &writer,
                cursor,
                &mut Lists::default(),
                &settings,
            )?;
            drop(writer);
            return with_files(&app, result);
        }
        let tx = reader.transaction()?;
        tx.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        // TEMP tables belong to one connection. Copy only relevant deltas and
        // active tails while the writer is locked, then decode on the reader.
        let after = |key: &str| {
            args[key]
                .as_i64()
                .filter(|n| (app.instance..=cursor).contains(n))
                .unwrap_or(i64::MAX)
        };
        // Mirror edits since the last successful read. A deletion can make
        // SQLite reuse an event ID, so rebuild the mirror in that case.
        let removed: i64 = writer.query_row(
            "SELECT version FROM dirty WHERE name='deleted_edits'",
            [],
            |row| row.get(0),
        )?;
        let reset = removed != edits.1;
        let mut data = Vec::new();
        for (table, columns, cut) in [
            ("archive_size", "bytes", None),
            ("dirty", "name,version", None),
            ("stream_overlay", "event,tail", None),
            (
                "event_edits",
                "event,cursor",
                Some(if reset { 0 } else { edits.0 }),
            ),
            ("run_edits", "run,cursor", Some(after("cursor"))),
            ("list_edits", "kind,id,cursor", Some(after("lists_after"))),
        ] {
            let predicate = if cut.is_some() {
                "cursor>?1"
            } else {
                "?1 IS NULL"
            };
            let query = format!(
                "SELECT json_group_array(json_array({columns})) FROM {table} WHERE {predicate}"
            );
            let rows: String = writer
                .prepare_cached(&query)?
                .query_row([cut], |r| r.get(0))?;
            data.push((table, columns, rows));
        }
        drop(writer);
        for (table, columns, rows) in data {
            if table != "event_edits" || reset {
                tx.prepare_cached(&format!("DELETE FROM {table}"))?
                    .execute([])?;
            }
            if rows != "[]" {
                let values = columns
                    .split(',')
                    .enumerate()
                    .map(|(i, _)| format!("value->>{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                tx.prepare_cached(&format!(
                    "INSERT OR REPLACE INTO {table} SELECT {values} FROM json_each(?)"
                ))?
                .execute([rows])?;
            }
        }
        let result = build(&app, &args, &tx, cursor, lists, &settings)?;
        tx.commit()?;
        *edits = (cursor, removed);
        with_files(&app, result)
    })
    .await?
}

fn build(
    app: &App,
    a: &Value,
    db: &Connection,
    cursor: i64,
    lists: &mut Lists,
    settings: &Result<config::Config>,
) -> Result<Value> {
    if a["cursor"] == cursor {
        return Ok(json!({"cursor":cursor,"unchanged":true}));
    }
    // The interface already has both lists as of `lists_after`, whichever chat
    // it shows. Send the rows that changed and the IDs that are gone.
    let lists_after = a["lists_after"]
        .as_i64()
        .filter(|after| (app.instance..=cursor).contains(after));
    let projects = rows(
        db,
        "SELECT json_object('id',id,'seq',rowid,'name',name,'path',path,'created',created,
                'folders',json((SELECT json_group_array(path ORDER BY rowid) FROM project_folders WHERE project=projects.id)))
         FROM projects WHERE ?1 IS NULL OR id IN (SELECT id FROM list_edits WHERE kind='project' AND cursor>?1)
         ORDER BY created,rowid",
        [lists_after],
    )?;
    let threads = match lists_after {
        Some(previous) => chats::changed(db, previous)?,
        None => chats::list(db, None)?,
    };
    let mut thread = match a["thread"].as_str() {
        Some(id) => find(db, "SELECT id FROM threads WHERE id=?", [id])?,
        None => None,
    };
    if thread.is_none() && a["draft"] != true {
        thread = find(
            db,
            "SELECT id FROM threads ORDER BY updated DESC,rowid DESC LIMIT 1",
            [],
        )?;
    }
    let thread = thread.as_deref();
    let previous = a["cursor"].as_i64().unwrap_or_default();
    // Rewinding removes rows, which a delta cannot express.
    let mut after = a["after_event"].as_i64().filter(|n| {
        *n > 0
            && thread == a["thread"].as_str()
            && (app.instance..cursor).contains(&previous)
            && previous >= app.rewound.load(Ordering::Acquire)
    });
    let page = history::snapshot(db, thread, &mut after, previous, a["windowed"] == true)?;
    // Only the native window opts in. A page reset or a service restart
    // always sends the complete run list along with the fresh history.
    let runs_after = (after.is_some() && a["run_deltas"] == true).then_some(previous);
    let selection = if runs_after.is_some() {
        // Stages of live runs also depend on calls, jobs and open questions.
        "rowid IN (
            SELECT rowid FROM runs WHERE thread=?1 AND status IN ('ready','running','paused','waiting')
            UNION ALL
            SELECT r.rowid FROM run_edits d CROSS JOIN runs r ON r.id=d.run
            WHERE d.cursor>?2 AND r.thread=?1
        )"
    } else {
        "thread=?1"
    };
    // A child result can outlive both its assignment page and the recent activity list.
    let query = format!(
        "SELECT json_object('id',id,'thread',thread,'parent',parent,'root_run',root_run,'status',status,'revision',revision,
        'name',CASE WHEN parent IS NOT NULL THEN (
            SELECT json_extract(e.data,'$.name') FROM events e WHERE e.run=runs.id AND e.kind='activity'
            AND json_extract(e.data,'$.tool')='agent' ORDER BY e.id LIMIT 1
        ) END,
        'model',model,'context_window',context_window,
        'started',started,'ended',ended,'mode',mode,'effort',effort,
        'changes',json((SELECT preview FROM workspace_changes WHERE run=runs.id)),
        'speed',(SELECT coalesce(json_extract(e.data,'$.speed'),if(json_extract(e.data,'$.fast'),'priority')) FROM events e
            WHERE e.run=runs.root_run AND e.kind='user' ORDER BY e.id LIMIT 1),'account',account,'gmail',gmail,'cwd',cwd,
        'wait_for',CASE WHEN status='waiting' THEN wait_for END,'wake_at',CASE WHEN status='waiting' THEN wake_at END,
        'wait_id',CASE WHEN status='waiting' THEN (SELECT max(e.id) FROM events e WHERE e.run=runs.id
            AND e.revision=runs.revision AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting') END,
        'wait_note',CASE WHEN status='waiting' THEN (
            SELECT json_extract(e.data,'$.wait_note') FROM events e WHERE e.run=runs.id AND e.revision=runs.revision
            AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting' ORDER BY e.id DESC LIMIT 1
        ) END,
        'error',error,'deadline',deadline,'usage',json_object('input',input,'output',output,'cached',cached,'missing',missing))
        FROM runs WHERE {selection} ORDER BY rowid"
    );
    let mut runs = if let Some(previous) = runs_after {
        rows(db, &query, params![thread, previous])?
    } else {
        rows(db, &query, [thread])?
    };
    usage::measure(db, &mut runs)?;
    for run in &mut runs {
        if let Some(stage) = activity::stage(db, run)? {
            run["stage"] = json!(stage);
        }
    }
    // The most recent measured model can belong to an older, unchanged
    // root. Do not derive the context ring from a partial run list.
    let root = find(
        db,
        "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
        [thread],
    )?;
    let context = if let Some(root) = root {
        let (id, model, window): (String, Option<String>, Option<u64>) = db.prepare_cached(
            "SELECT id,model,context_window FROM runs WHERE id=coalesce((
                 SELECT id FROM runs r WHERE thread=?1 AND parent IS NULL
                 AND EXISTS(SELECT 1 FROM requests WHERE run=r.id AND kind='model' AND status='completed' AND attempts=1 AND input IS NOT NULL)
                 ORDER BY rowid DESC LIMIT 1
             ),?2)"
        )?.query_row(params![thread, root], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let last = inference::last_request(db, &id, model.as_deref(), window, settings)?;
        let revision: i64 = db.query_row(
            "SELECT coalesce(max(revision),0) FROM memory_revisions
             WHERE thread=?1 AND project=(SELECT coalesce(project,'chat:'||id) FROM threads WHERE id=?1)",
            [thread], |row| row.get(0))?;
        json!({"run":root,"revision":revision,"last_request":last})
    } else {
        Value::Null
    };
    let subagents = lists.get(db, "subagents", thread, 0, || {
        Ok(Value::Array(activity::subagents(db, thread)?))
    })?;
    let followups = lists.get(db, "followups", thread, 0, || {
        Ok(Value::Array(followups::list(db, thread)?))
    })?;
    let pending_pastes = rows(
        db,
        "SELECT DISTINCT json_quote(path) FROM pending_uploads WHERE path LIKE '%/draft-images/%/Pasted image.png' OR path LIKE '%/draft-attachments/%/%'",
        [],
    )?;
    let background_commands = lists.get(db, "jobs", thread, 0, || {
        Ok(Value::Array(activity::commands(db, thread)?))
    })?;
    let questions = lists.get(db,"questions",thread,0,||Ok(Value::Array(rows(
        db,
        "SELECT json_object('id',q.id,'run',q.run,'thread',r.thread,'status',q.status,'items',json(items),
        'answers',json(answers))
        FROM questions q JOIN runs r ON r.id=q.run WHERE r.thread=? OR q.status='open' ORDER BY q.rowid",
        [thread],
    )?)))?;
    let at = now();
    let schedules = lists.get(db, "schedules", None, at, || {
        helix_calendar::command(db, "list", json!({}), at)
    })?;
    let bytes: i64 = db.query_row("SELECT bytes FROM archive_size", [], |r| r.get(0))?;
    let profiles = app.profiles.lock();
    let mut reply = json!({"instance":app.instance,"cursor":cursor,"update":app.updates.state(),"events_after":after,
        "runs_after":runs_after,"lists_after":lists_after,"page_events":history::MAX_EVENTS,"has_earlier":after.is_none().then_some(page.earlier),
        "thread":thread,"wake":*app.wake.lock(),"provider":profiles["provider"],
        "gmail":profiles["gmail"],"bytes":bytes,"fixture":app.fixture});
    // Move large arrays into the reply. json! on an existing Value tree
    // serializes every string and map into a second allocation.
    if let Some(previous) = lists_after {
        reply["projects_removed"] = Value::Array(history::removed(db, "project", previous)?);
        reply["threads_removed"] = Value::Array(history::removed(db, "thread", previous)?);
    }
    reply["projects"] = Value::Array(projects);
    reply["threads"] = Value::Array(threads);
    reply["runs"] = Value::Array(runs);
    reply["events"] = Value::Array(page.events);
    reply["kept"] = Value::Array(page.kept);
    reply["context_state"] = context;
    if let Ok(config) = settings {
        reply["appearance"] = config.appearance();
    }
    reply["subagents"] = subagents;
    reply["background_commands"] = background_commands;
    reply["followups"] = followups;
    reply["pending_pastes"] = Value::Array(pending_pastes);
    reply["questions"] = questions;
    reply["artifacts"] = Value::Array(page.artifacts);
    reply["schedules"] = schedules;
    Ok(reply)
}

// Even the replacement window, which reads uncommitted startup state,
// must release the writer before checking trust markers and rewind files.
fn with_files(app: &Service, mut reply: Value) -> Result<Value> {
    if reply["unchanged"] == true {
        return Ok(reply);
    }
    for project in reply["projects"]
        .as_array_mut()
        .context("Missing projects")?
    {
        copies::describe(app, project);
    }
    let bytes = reply["bytes"].as_i64().context("Missing archive size")?;
    let bytes = bytes
        + ["history.sqlite3", "history.sqlite3-wal"]
            .iter()
            .filter_map(|file| app.root.join(file).metadata().ok())
            .map(|m| m.len() as i64)
            .sum::<i64>();
    reply["bytes"] = json!(bytes);
    reply["rewind"] = reply["thread"]
        .as_str()
        .map_or(Value::Null, |id| rewind::latest(app, id));
    Ok(reply)
}
