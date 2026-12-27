//! Return a chat, and optionally its folder, to the state before a message.
//! Nothing is deleted: the later turns move to a chat of their own.
use crate::*;
use serde::{Deserialize, Serialize};
use std::io::Write;

const LIVE: &str = "('ready','running','paused','waiting')";

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    thread: String,
    branch: String,
    /// Root runs that moved, oldest first.
    roots: Vec<String>,
    /// Snapshot before the write, the snapshot written and the paths changed.
    safety: Option<String>,
    target: Option<String>,
    paths: Vec<String>,
    conflicts: Vec<String>,
    at: i64,
    undone: bool,
}

struct Boundary {
    run: String,
    roots: Vec<String>,
    runs: Vec<String>,
}

fn records(app: &Service) -> Vec<Record> {
    let mut list: Vec<Record> = std::fs::read_dir(app.root.join("rewinds"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| serde_json::from_slice(&std::fs::read(path).ok()?).ok())
        .collect();
    list.sort_by_key(|r| r.at);
    list
}

async fn on_disk<T: Send + 'static>(
    app: &App,
    work: impl FnOnce(&Service) -> Result<T> + Send + 'static,
) -> Result<T> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _activity = app.updates.activity()?;
        work(&app)
    })
    .await?
}

// Serialize pin publication with the scan that decides which pins to release.
// Take this gate on a blocking worker, always before the database lock.
static PINS: Mutex<()> = parking_lot::const_mutex(());

struct Staged {
    temp: tempfile::TempPath,
    file: PathBuf,
}

impl Staged {
    fn new(app: &Service, record: &Record) -> Result<Self> {
        let folder = app.root.join("rewinds");
        std::fs::create_dir_all(&folder)?;
        let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
        temp.write_all(&serde_json::to_vec(record)?)?;
        Ok(Self {
            temp: temp.into_temp_path(),
            file: folder.join(format!("{}.json", record.id)),
        })
    }

    // Only the atomic rename is ordered with moving turns or pinning snapshots.
    fn publish(&self) -> Result<()> {
        Ok(std::fs::rename(&self.temp, &self.file)?)
    }
}

/// Chats that rewinds moved turns into, each with the chat they came from.
pub(crate) fn origins(app: &Service) -> std::collections::HashMap<String, String> {
    records(app)
        .into_iter()
        .filter(|r| !r.undone)
        .map(|r| (r.branch, r.thread))
        .collect()
}

/// The last rewind of this chat that can still be undone.
pub fn latest(app: &Service, thread: &str) -> Value {
    records(app)
        .into_iter()
        .rev()
        .find(|r| !r.undone && (r.thread == thread || r.branch == thread))
        .map(|r| {
            json!({"id":r.id,"thread":r.thread,"branch":r.branch,"at":r.at,"turns":r.roots.len(),
                "files":r.paths.len(),"conflicts":r.conflicts})
        })
        .unwrap_or(Value::Null)
}

/// Drop state of chats that no longer exist.
pub async fn prune(app: &App) -> Result<()> {
    on_disk(app, |app| {
        for record in records(app) {
            let missing = {
                let db = app.db.lock();
                let exists = |id: &str| -> Result<bool> {
                    Ok(find(&db, "SELECT id FROM threads WHERE id=?", [id])?.is_some())
                };
                !exists(&record.thread)? || !exists(&record.branch)?
            };
            if missing {
                let _ = std::fs::remove_file(
                    app.root.join("rewinds").join(format!("{}.json", record.id)),
                );
            }
        }
        // The chat is gone already. Its snapshots can wait for the next release.
        if let Err(error) = release(app) {
            eprintln!("Unable to release rewind snapshots: {error:#}");
        }
        Ok(())
    })
    .await
}

/// Snapshots that no rewind can restore any more follow the normal retention.
/// An unreadable record keeps every pin.
fn release(app: &Service) -> Result<()> {
    let _pins = PINS.lock();
    let mut needed = vec![];
    match std::fs::read_dir(app.root.join("rewinds")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        entries => {
            for entry in entries? {
                let path = entry?.path();
                if path.extension().is_some_and(|e| e == "json") {
                    let record: Record = serde_json::from_slice(&std::fs::read(path)?)?;
                    if !record.undone {
                        needed.extend([record.safety, record.target].into_iter().flatten());
                    }
                }
            }
        }
    }
    let ids = serde_json::to_string(&needed)?;
    app.db.lock().execute(
        "UPDATE workspace_snapshots SET pinned=0
         WHERE pinned=2 AND id NOT IN (SELECT value FROM json_each(?))",
        [ids],
    )?;
    Ok(())
}

fn texts(db: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Vec<String>> {
    Ok(rows(db, sql, params)?
        .iter()
        .map(|v| s(v).to_owned())
        .collect())
}

fn boundary(db: &Connection, thread: &str, event: i64) -> Result<Boundary> {
    let run = find(
        db,
        "SELECT r.id FROM events e JOIN runs r ON r.id=e.run
         WHERE e.id=?1 AND r.thread=?2 AND r.parent IS NULL AND e.kind='user'
           AND e.id=(SELECT min(id) FROM events WHERE run=r.id AND kind='user')",
        params![event, thread],
    )?
    .context("Rewind starts from a message that began a turn of this chat.")?;
    ensure!(
        find(
            db,
            "SELECT id FROM runs WHERE thread=? AND scheduled LIMIT 1",
            [thread]
        )?
        .is_none(),
        "Scheduled chats cannot be rewound."
    );
    let roots = texts(
        db,
        "SELECT json_quote(id) FROM runs WHERE thread=?1 AND parent IS NULL
         AND rowid>=(SELECT rowid FROM runs WHERE id=?2) ORDER BY rowid",
        params![thread, run],
    )?;
    let runs = members(db, thread, &roots)?;
    Ok(Boundary { run, roots, runs })
}

fn members(db: &Connection, thread: &str, roots: &[String]) -> Result<Vec<String>> {
    texts(
        db,
        "SELECT json_quote(id) FROM runs WHERE thread=?1
         AND root_run IN (SELECT value FROM json_each(?2)) ORDER BY rowid",
        params![thread, serde_json::to_string(roots)?],
    )
}

fn idle(app: &Service, db: &Connection, thread: &str) -> Result<()> {
    let busy = find(
        db,
        &format!(
            "SELECT id FROM runs WHERE thread=? AND (status IN {LIVE} OR fork_pending) LIMIT 1"
        ),
        [thread],
    )?;
    let runs = texts(
        db,
        "SELECT json_quote(id) FROM runs WHERE thread=?",
        [thread],
    )?;
    let active = app.active.lock();
    let jobs = app.jobs.lock();
    ensure!(
        busy.is_none()
            && !runs.iter().any(|id| {
                let prefix = format!("{id}:");
                active.contains_key(id) || jobs.keys().any(|key| key.starts_with(&prefix))
            }),
        "Stop active work in this chat first."
    );
    Ok(())
}

pub(crate) fn folder_idle(db: &Connection, run: &str) -> Result<()> {
    ensure!(
        find(
            db,
            &format!(
                "SELECT id FROM runs WHERE cwd=(SELECT cwd FROM runs WHERE id=?) AND status IN {LIVE} LIMIT 1"
            ),
            [run],
        )?
        .is_none(),
        "Another task is working in this folder. Stop it before restoring files."
    );
    Ok(())
}

/// The first state Helix recorded before the moved turns touched the folder.
fn target(db: &Connection, runs: &[String]) -> Result<Option<String>> {
    find(
        db,
        "SELECT id FROM workspace_snapshots WHERE kind='baseline' AND fork IS NULL
         AND run IN (SELECT value FROM json_each(?)) ORDER BY rowid LIMIT 1",
        [serde_json::to_string(runs)?],
    )
}

/// Snapshots of finished turns expire, so the oldest one left can be later
/// than the chosen message.
fn expired(db: &Connection, run: &str, snapshot: &str) -> Result<bool> {
    Ok(find(
        db,
        "SELECT r.id FROM runs r, workspace_snapshots w WHERE r.id=?1 AND w.id=?2
         AND w.run<>r.id AND r.ended<?3",
        params![run, snapshot, now() - 30 * 24 * 3600],
    )?
    .is_some())
}

/// Effects that moving the chat and restoring files leaves in place.
fn effects(db: &Connection, runs: &[String]) -> Result<Vec<Value>> {
    let ids = serde_json::to_string(runs)?;
    let mut list = rows(
        db,
        "SELECT json_object('kind',coalesce(json_extract(request,'$.action'),'external action'),
                'count',count(*),'outcome',status)
         FROM effects WHERE run IN (SELECT value FROM json_each(?)) AND status<>'rejected'
         GROUP BY json_extract(request,'$.action'),status",
        [&ids],
    )?;
    list.extend(rows(
        db,
        "SELECT json_object('kind',step,'count',count(*),'outcome','done') FROM (
           SELECT CASE json_extract(data,'$.tool') WHEN 'screen' THEN 'browser or Mac control step'
             WHEN 'schedule' THEN 'scheduled task change' WHEN 'extensions' THEN 'extension call'
             WHEN 'document' THEN 'reply to a document comment'
             WHEN 'web_search' THEN 'web search' ELSE 'shell command' END AS step
           FROM events WHERE run IN (SELECT value FROM json_each(?))
             AND ((kind='tool' AND json_extract(data,'$.tool') IN ('screen','schedule','extensions'))
               OR (kind='tool' AND json_extract(data,'$.tool')='workspace' AND json_extract(data,'$.command') IS NOT NULL)
               OR (kind='tool' AND json_extract(data,'$.tool')='document' AND json_extract(data,'$.op')='reply')
               OR (kind='activity' AND json_extract(data,'$.tool')='web_search'))
         ) GROUP BY step",
        [&ids],
    )?);
    Ok(list)
}

/// The chat may have saved notes under the numbers the moved versions carry.
/// Put those after them, so both histories stay and the moved notes are current.
/// Returns the first number that changed and by how much.
fn renumber(
    db: &Connection,
    from: (&str, &str),
    to: (&str, &str),
    runs: &str,
) -> Result<Option<(i64, i64)>> {
    let first: Option<i64> = db.query_row(
        "SELECT min(revision) FROM memory_revisions WHERE project=? AND thread=?
         AND run IN (SELECT value FROM json_each(?))",
        [from.0, from.1, runs],
        |row| row.get(0),
    )?;
    let last: Option<i64> = db.query_row(
        "SELECT max(revision) FROM memory_revisions WHERE project=? AND thread=?",
        [to.0, to.1],
        |row| row.get(0),
    )?;
    let Some(first) = first else {
        return Ok(None);
    };
    let shift = last.map_or(0, |last| (last + 1 - first).max(0));
    // Sources that a project move retired stay retired under the new numbers.
    db.execute(
        "INSERT INTO memory_scope_limits(project,thread,through_revision)
         SELECT ?3,?4,max(revision)+?6 FROM memory_revisions JOIN memory_scope_limits
           USING(project,thread)
         WHERE project=?1 AND thread=?2 AND revision<=through_revision
           AND run IN (SELECT value FROM json_each(?5))
         HAVING count(*)>0
         ON CONFLICT(project,thread) DO UPDATE SET
           through_revision=max(through_revision,excluded.through_revision)",
        params![from.0, from.1, to.0, to.1, runs, shift],
    )?;
    // The numbers above the versions that stay are free for new selections.
    db.execute(
        "UPDATE memory_scope_limits SET through_revision=min(through_revision,
           (SELECT coalesce(max(revision),0) FROM memory_revisions WHERE project=?1
            AND thread=?2 AND run NOT IN (SELECT value FROM json_each(?3))))
         WHERE project=?1 AND thread=?2",
        params![from.0, from.1, runs],
    )?;
    if shift > 0 {
        // Negative first: a plain addition would meet the next row's number.
        db.execute(
            "UPDATE memory_revisions SET revision=-revision-?4,parent=parent+iif(parent>=?5,?4,0),
             restored_from=restored_from+iif(restored_from>=?5,?4,0)
             WHERE project=?1 AND thread=?2 AND run IN (SELECT value FROM json_each(?3))",
            params![from.0, from.1, runs, shift, first],
        )?;
        db.execute(
            "UPDATE memory_revisions SET revision=-revision
             WHERE project=? AND thread=? AND revision<0",
            [from.0, from.1],
        )?;
    }
    Ok((shift > 0).then_some((first, shift)))
}

/// Move whole runs, with their memory, to another chat of the same project.
/// Returns the change of revision numbers from `renumber`.
fn transfer(db: &Connection, from: &str, to: &str, runs: &[String]) -> Result<Option<(i64, i64)>> {
    let project = |thread: &str| {
        one(
            db,
            "SELECT json_quote(project) FROM threads WHERE id=?",
            [thread],
        )
    };
    let (old, new) = (project(from)?, project(to)?);
    let ids = serde_json::to_string(runs)?;
    db.execute(
        "UPDATE runs SET thread=?1 WHERE thread=?2 AND id IN (SELECT value FROM json_each(?3))",
        params![to, from, ids],
    )?;
    let renumbered = renumber(
        db,
        (&chats::scope(from, &old), from),
        (&chats::scope(to, &new), to),
        &ids,
    )?;
    for table in ["memory_blocks", "memory_revisions"] {
        db.execute(
            &format!(
                "UPDATE {table} SET thread=iif(thread=?1,?2,thread),project=?3
                 WHERE project=?4 AND run IN (SELECT value FROM json_each(?5))"
            ),
            params![
                from,
                to,
                chats::scope(to, &new),
                chats::scope(from, &old),
                ids
            ],
        )?;
    }
    db.execute(
        "UPDATE threads SET updated=? WHERE id IN (?,?)",
        params![now(), from, to],
    )?;
    Ok(renumbered)
}

fn branch(db: &Connection, thread: &str, id: &str) -> Result<()> {
    let row = one(
        db,
        "SELECT json_array(project,title) FROM threads WHERE id=?",
        [thread],
    )?;
    let title = format!("{} (before rewind)", clip(s(&row[1]), 100));
    chats::insert(db, id, &row[0], &title)
}

pub(crate) struct Hold<'a>(&'a Service, Vec<String>);

impl<'a> Hold<'a> {
    pub(crate) fn new(app: &'a Service, threads: Vec<String>) -> Result<Self> {
        let mut held = app.rewinding.lock();
        ensure!(
            !threads.iter().any(|t| held.contains(t)),
            "This chat is already being rewound."
        );
        held.extend(threads.iter().cloned());
        drop(held);
        Ok(Self(app, threads))
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let mut held = self.0.rewinding.lock();
        for thread in &self.1 {
            held.remove(thread);
        }
    }
}

fn moved(app: &Service) {
    app.rewound
        .store(app.cursor.load(Ordering::Acquire) + 1, Ordering::Release);
}

async fn preview(app: &App, a: &Value) -> Result<Value> {
    let thread = required(a, "thread")?;
    let event = a["event"].as_i64().context("Choose a message")?;
    let (found, snapshot, effects, blocked, run, older) = {
        let db = app.db.lock();
        let found = boundary(&db, thread, event)?;
        let blocked = idle(app, &db, thread).err().map(|e| e.to_string());
        let folder = folder_idle(&db, &found.run).err().map(|e| e.to_string());
        let run = Run::get(&db, &found.run)?;
        let snapshot = target(&db, &found.runs)?;
        let effects = effects(&db, &found.runs)?;
        let older = match &snapshot {
            Some(snapshot) => expired(&db, &found.run, snapshot)?,
            None => false,
        };
        (found, snapshot, effects, blocked.or(folder), run, older)
    };
    let (files, note) = match snapshot {
        None => (
            vec![],
            "Helix recorded no snapshot for these turns, so no files can be restored.".to_owned(),
        ),
        Some(snapshot) => match workspace::differences(app, &run, snapshot).await {
            Ok(files) => (
                files,
                if older {
                    "Older snapshots expired: files may only return to a later point than this message."
                        .to_owned()
                } else {
                    String::new()
                },
            ),
            Err(e) => (vec![], format!("Files cannot be restored. {e}")),
        },
    };
    Ok(
        json!({"turns":found.roots.len(),"files":files,"files_note":note,"effects":effects,
        "blocked":blocked}),
    )
}

async fn apply(app: &App, a: &Value) -> Result<Value> {
    let thread = required(a, "thread")?.to_owned();
    let event = a["event"].as_i64().context("Choose a message")?;
    let restore = a["files"].as_bool().unwrap_or(false);
    let _hold = Hold::new(app, vec![thread.clone()])?;
    let (found, snapshot, run) = {
        let db = app.db.lock();
        let found = boundary(&db, &thread, event)?;
        idle(app, &db, &thread)?;
        if restore {
            folder_idle(&db, &found.run)?;
        }
        let snapshot = if restore {
            target(&db, &found.runs)?
        } else {
            None
        };
        let run = Run::get(&db, &found.run)?;
        (found, snapshot, run)
    };
    let mut record = Record {
        id: uuid(),
        thread: thread.clone(),
        branch: uuid(),
        roots: found.roots.clone(),
        safety: None,
        target: snapshot.clone(),
        paths: vec![],
        conflicts: vec![],
        at: now(),
        undone: false,
    };
    if let Some(snapshot) = snapshot.clone() {
        let differences = workspace::differences(app, &run, snapshot).await?;
        record.paths = differences.into_iter().map(|d| d.path).collect();
    }
    let saved = record.clone();
    let staged = on_disk(app, move |app| Staged::new(app, &saved)).await?;
    // The chat moves and the record is saved before any file changes, so an
    // interrupted restore can still be undone.
    app.transaction(|db| {
        idle(app, db, &thread)?;
        branch(db, &thread, &record.branch)?;
        transfer(db, &thread, &record.branch, &found.runs)?;
        moved(app);
        staged.publish()
    })?;
    let mut errors = json!([]);
    if let Some(snapshot) = snapshot.filter(|_| !record.paths.is_empty()) {
        let paths = record.paths.clone();
        let (service, mut saved, folder) = (app.clone(), record.clone(), found.run.clone());
        let before = move |to: &str, safety: &str| {
            saved.safety = Some(safety.to_owned());
            let staged = Staged::new(&service, &saved)?;
            pin(&service, &folder, to, safety, Some(&staged))
        };
        match workspace::revert(app, &run, None, snapshot, paths, before).await {
            Ok(result) => {
                record.safety = result["safety"].as_str().map(str::to_owned);
                record.paths = serde_json::from_value(result["files"].clone())?;
                record.conflicts = serde_json::from_value(result["conflicts"].clone())?;
                errors = result["errors"].clone();
            }
            Err(error) => {
                record = on_disk(app, |app| Ok(records(app)))
                    .await?
                    .into_iter()
                    .find(|r| r.id == record.id)
                    .context("Missing rewind record")?;
                if record.safety.is_none() {
                    record.paths.clear();
                }
                errors = json!([{"error":error.to_string()}]);
            }
        }
        let saved = record.clone();
        on_disk(app, move |app| Staged::new(app, &saved)?.publish()).await?;
    }
    app.dispatch.notify_one();
    Ok(
        json!({"id":record.id,"branch":record.branch,"files":record.paths,
            "conflicts":record.conflicts,"errors":errors}),
    )
}

// Keep both ends until the owner undoes or deletes the chat. Hand pins
// stay independent. Record the safety snapshot before changing any file.
fn pin(app: &Service, folder: &str, to: &str, safety: &str, staged: Option<&Staged>) -> Result<()> {
    let _pins = PINS.lock();
    app.transaction(|db| {
        folder_idle(db, folder)?;
        db.execute(
            "UPDATE workspace_snapshots SET pinned=2 WHERE id IN (?1,?2) AND NOT pinned",
            params![safety, to],
        )?;
        if let Some(staged) = staged {
            staged.publish()?;
        }
        Ok(())
    })
}

/// The database already holds the outcome. A record that cannot be written
/// only leaves an Undo that finds nothing to do.
async fn complete(app: &App, record: &Record) {
    let mut saved = record.clone();
    saved.undone = true;
    if let Err(error) = on_disk(app, move |app| {
        Staged::new(app, &saved)?.publish()?;
        release(app)
    })
    .await
    {
        eprintln!("Unable to finish rewind cleanup: {error:#}");
    }
}

async fn undo(app: &App, a: &Value) -> Result<Value> {
    let id = required(a, "id")?;
    let record = on_disk(app, |app| Ok(records(app)))
        .await?
        .into_iter()
        .find(|r| r.id == id && !r.undone)
        .context("This rewind can no longer be undone.")?;
    let _hold = Hold::new(app, vec![record.thread.clone(), record.branch.clone()])?;
    // A later rewind can move some of the turns, so look at every one.
    let chats = {
        let db = app.db.lock();
        (record.roots.iter())
            .map(|id| find(&db, "SELECT thread FROM runs WHERE id=?", [id]))
            .collect::<Result<Vec<_>>>()?
    };
    let all_in = |chat: &str| chats.iter().all(|c| c.as_deref() == Some(chat));
    if !chats.is_empty() && all_in(&record.thread) {
        // An earlier Undo finished, but the service stopped before noting it.
        complete(app, &record).await;
        return Ok(json!({"thread":record.thread,"conflicts":[],"kept":null}));
    }
    let run = {
        let db = app.db.lock();
        idle(app, &db, &record.thread)?;
        idle(app, &db, &record.branch)?;
        let run = Run::get(&db, record.roots.first().context("Empty rewind")?)
            .context("The rewound turns were deleted.")?;
        ensure!(
            all_in(&record.branch),
            "The rewound turns have moved. Undo is no longer possible."
        );
        ensure!(
            find(
                &db,
                "SELECT a.id FROM threads a, threads b WHERE a.id=?1 AND b.id=?2 AND a.project IS NOT b.project",
                params![record.thread, record.branch],
            )?
            .is_none(),
            "Move both chats back into one project before undoing."
        );
        if record.safety.is_some() {
            folder_idle(&db, &run.id)?;
        }
        run
    };
    let mut conflicts: Vec<String> = vec![];
    if let (Some(target), Some(safety)) = (&record.target, &record.safety) {
        let result = workspace::revert(
            app,
            &run,
            Some(target.clone()),
            safety.clone(),
            record.paths.clone(),
            {
                let folder = run.id.clone();
                let service = app.clone();
                move |to: &str, safety: &str| pin(&service, &folder, to, safety, None)
            },
        )
        .await?;
        conflicts = serde_json::from_value(result["conflicts"].clone())?;
        let failed = result["errors"].as_array().filter(|e| !e.is_empty());
        ensure!(
            failed.is_none(),
            "Some files could not be restored, so the rewind stays. Try Undo again. {}",
            clip(&result["errors"].to_string(), 1024)
        );
    }
    let mut kept = None;
    app.transaction(|db| {
        idle(app, db, &record.thread)?;
        // Turns made since the rewind move aside, so nothing is overwritten.
        let newer = texts(
            db,
            "SELECT json_quote(id) FROM runs WHERE thread=?1 AND parent IS NULL
             AND rowid>(SELECT rowid FROM runs WHERE id=?2) ORDER BY rowid",
            params![record.thread, run.id],
        )?;
        if !newer.is_empty() {
            let aside = uuid();
            branch(db, &record.thread, &aside)?;
            let runs = members(db, &record.thread, &newer)?;
            transfer(db, &record.thread, &aside, &runs)?;
            kept = Some(aside);
        }
        let runs = members(db, &record.branch, &record.roots)?;
        let renumbered = transfer(db, &record.branch, &record.thread, &runs)?;
        if let Some((first, shift)) = renumbered {
            // Results and events in the returned turns still name the old numbers.
            // Under the first of them, so a later rewind moves both or none.
            let owner = record.roots.first().context("Empty rewind")?;
            Run::get(db, owner)?.history(db, &app.root).signal(
                &format!("renumbered:{}", record.id),
                &json!({
                    "event":"note_revisions_renumbered","from":first,"added":shift,
                    "note":format!("The user undid a rewind, so your memory revisions have new numbers: revision {first} is now {}. Add {shift} to every number from {first} up that appears above. memory history lists the present numbers.", first + shift)
                }),
            )?;
        }
        db.execute(
            "DELETE FROM threads WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM runs WHERE thread=?1)",
            [&record.branch],
        )?;
        moved(app);
        Ok(())
    })?;
    complete(app, &record).await;
    app.dispatch.notify_one();
    Ok(json!({"thread":record.thread,"conflicts":conflicts,"kept":kept}))
}

pub async fn command(app: &App, cmd: &str, a: &Value) -> Result<Value> {
    match cmd {
        "rewind.preview" => preview(app, a).await,
        "rewind.apply" => apply(app, a).await,
        "rewind.undo" => undo(app, a).await,
        _ => bail!("Unknown rewind command"),
    }
}
