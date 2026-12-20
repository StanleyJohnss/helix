//! The chat ID owns the conversation. The optional project determines which
//! workspace a future run may see, never the destination of a running task.
use crate::*;

pub fn list(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_object('id',t.id,'project',t.project,'title',t.title,'updated',t.updated,
          'empty',json(iif(EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id),'false','true')),
          'pinned_at',t.pinned_at,'pinned',json(iif(t.pinned_at IS NULL,'false','true')),
          'standalone',json(iif(t.project IS NULL,'true','false')),
          'task_folder',CASE WHEN t.project IS NULL THEN (
              SELECT json_extract(e.data,'$.schedule') FROM runs r JOIN events e ON e.run=r.id
              WHERE r.thread=t.id AND r.scheduled AND r.parent IS NULL
                AND e.kind='status' AND json_type(e.data,'$.schedule')='text' LIMIT 1
          ) END,
          'can_assign',json(iif(EXISTS(
              SELECT 1 FROM runs r WHERE r.thread=t.id
              AND (r.scheduled OR r.status IN ('ready','running','paused','waiting'))
          ),'false','true')),
          'status',coalesce(last.status,'idle'),'last_run',last.id)
         FROM threads t LEFT JOIN runs last ON last.rowid=(
             SELECT r.rowid FROM runs r WHERE r.thread=t.id AND r.parent IS NULL
             ORDER BY r.rowid DESC LIMIT 1
         ) WHERE (?1 IS NULL OR t.id=?1) ORDER BY t.updated DESC,t.rowid DESC",
        [thread],
    )
}

fn get(db: &Connection, thread: &str) -> Result<Value> {
    list(db, Some(thread))?
        .pop()
        .context("Chat no longer exists")
}

fn project<'a>(db: &Connection, id: &'a Value) -> Result<Option<&'a str>> {
    if id.is_null() {
        return Ok(None);
    }
    let id = id.as_str().context("Choose a valid project")?;
    ensure!(
        find(db, "SELECT id FROM projects WHERE id=?", [id])?.is_some(),
        "Project no longer exists"
    );
    Ok(Some(id))
}

pub fn create(db: &Connection, scope: &Value, title: &str) -> Result<Value> {
    let id = uuid();
    insert(db, &id, scope, title)?;
    get(db, &id)
}

/// A manual name always wins, even when the first response is still arriving.
pub fn rename(db: &Connection, args: &Value) -> Result<Value> {
    let id = required(args, "thread")?;
    let title = required(args, "title")?.trim();
    ensure!(
        title.chars().count() <= 120 && !title.contains(char::is_control),
        "Use a single line of up to 120 characters."
    );
    ensure!(
        db.execute("UPDATE threads SET title=? WHERE id=?", params![title, id])? == 1,
        "Chat no longer exists"
    );
    db.execute("DELETE FROM title_intents WHERE thread=?", [id])?;
    Ok(json!({"id":id}))
}

pub fn insert(db: &Connection, id: &str, scope: &Value, title: &str) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "Invalid chat identifier"
    );
    ensure!(
        find(db, "SELECT id FROM threads WHERE id=?", [id])?.is_none(),
        "This chat was already started. Reopen it before sending another message."
    );
    db.execute(
        "INSERT INTO threads(id,project,title,updated) VALUES(?,?,?,?)",
        params![id, project(db, scope)?, clip(title, 200), now()],
    )?;
    Ok(())
}

/// Pinning changes only sidebar placement. Preserve recency, ownership and
/// ordering on a repeated click, including when two pins share a clock tick.
pub fn pin(db: &Connection, args: &Value) -> Result<Value> {
    let id = required(args, "thread")?;
    let pinned = args["pinned"].as_bool().context("Choose Pin or Unpin")?;
    if pinned {
        db.execute(
            "UPDATE threads SET pinned_at=max(?1,coalesce((SELECT max(pinned_at)+1 FROM threads),0))
             WHERE id=?2 AND pinned_at IS NULL",
            params![chrono::Utc::now().timestamp_millis(), id],
        )?;
    } else {
        db.execute("UPDATE threads SET pinned_at=NULL WHERE id=?", [id])?;
    }
    get(db, id)
}

// The memory store needs a stable, nonempty namespace. A private chat uses
// neither a visible project nor a shared catch-all folder.
pub fn scope(thread: &str, project: &Value) -> String {
    project
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("chat:{thread}"))
}

pub fn assign(app: &Service, db: &Connection, args: &Value) -> Result<Value> {
    let id = required(args, "thread")?;
    let thread = get(db, id)?;
    let new = args
        .get("project")
        .context("Specify a project or clear the selection")?;
    let target = project(db, new)?;
    ensure!(
        args.get("from_project")
            .is_none_or(|previous| previous == &thread["project"]),
        "The selected project changed. Check this chat and try again."
    );
    if &thread["project"] == new {
        return Ok(thread);
    }
    ensure!(
        thread["can_assign"] == true,
        "Finish the task first. Scheduled chats stay with their project."
    );
    let from = scope(id, &thread["project"]);
    let to = scope(id, new);
    let runs = rows(
        db,
        "SELECT json_array(id,parent) FROM runs WHERE thread=?",
        [id],
    )?;
    for run in &runs {
        let run_id = s(&run[0]);
        ensure!(
            !app.active.lock().contains_key(run_id)
                && !app
                    .jobs
                    .lock()
                    .keys()
                    .any(|key| key.starts_with(&format!("{run_id}:"))),
            "This task is still stopping. Try again in a moment."
        );
        if !run[1].is_null() {
            helix_memory::reassign_thread(db, &from, &to, run_id)?;
        }
    }
    helix_memory::reassign_thread(db, &from, &to, id)?;
    db.execute(
        "UPDATE threads SET project=?,updated=? WHERE id=?",
        params![target, now(), id],
    )?;
    get(db, id)
}

// After the first enqueue, the chat's own launch event keeps the folder
// binding even if the owner removes the task from calendar history.
pub fn workspace(
    db: &Connection,
    root: &Path,
    thread: &str,
    new_task: Option<&str>,
) -> Result<PathBuf> {
    let existing;
    let (category, key) = if let Some(id) = new_task {
        ("schedules", id)
    } else {
        existing = get(db, thread)?;
        match existing["task_folder"].as_str() {
            Some(id) => ("schedules", id),
            None => ("chats", thread),
        }
    };
    let id = uuid::Uuid::parse_str(key)?;
    ensure!(id.to_string() == key, "Invalid workspace identifier");
    // Never follow a replaced parent to create files outside Helix data.
    let mut part = root.to_path_buf();
    for component in [category, key, "workspace"] {
        part.push(component);
        if let Err(e) = std::fs::create_dir(&part)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        ensure!(
            part.symlink_metadata()?.is_dir(),
            "Chat workspace is unavailable"
        );
    }
    Ok(part)
}
