//! The chat ID owns the conversation. The optional project determines which
//! workspace a future run may see, never the destination of a running task.
use crate::*;

/// Every chat, or the one named by `thread`.
pub fn list(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    select(db, "?1 IS NULL OR t.id=?1", [thread])
}

/// Chats that differ from the snapshot at `previous`. Placing them among the
/// rest by `updated`, then `seq`, both descending, gives the order of `list`.
pub fn changed(db: &Connection, previous: i64) -> Result<Vec<Value>> {
    select(
        db,
        "t.id IN (SELECT id FROM list_edits WHERE kind='thread' AND cursor>?1)",
        [previous],
    )
}

fn select(db: &Connection, scope: &str, args: impl rusqlite::Params) -> Result<Vec<Value>> {
    let sql = format!(
        "SELECT json_object('id',t.id,'seq',t.rowid,'project',t.project,'title',t.title,'updated',t.updated,
          'empty',json(iif(EXISTS(SELECT 1 FROM runs r WHERE r.thread=t.id),'false','true')),
          'pinned_at',t.pinned_at,'pinned',json(iif(t.pinned_at IS NULL,'false','true')),
          'standalone',json(iif(t.project IS NULL,'true','false')),
          'task_folder',CASE WHEN t.project IS NULL THEN (
              SELECT json_extract(e.data,'$.schedule') FROM runs r JOIN events e ON e.run=r.id
              WHERE r.thread=t.id AND r.scheduled AND r.parent IS NULL
                AND e.kind='status' AND json_type(e.data,'$.schedule')='text' LIMIT 1
          ) END,
          'worktree',CASE WHEN w.id IS NOT NULL THEN json_object('id',w.id,'thread',w.thread,'project',w.project,
              'path',w.path,'cwd',w.cwd,'branch',w.branch,'base',w.base,'base_sha',w.base_sha,'pr_base',w.pr_base,'phase',w.phase) END,
          'can_assign',json(iif(w.id IS NOT NULL OR EXISTS(
              SELECT 1 FROM runs r WHERE r.thread=t.id AND r.scheduled
              UNION ALL
              SELECT 1 FROM runs r WHERE r.thread=t.id AND r.status IN ('ready','running','paused','waiting')
          ),'false','true')),
          'status',coalesce(last.status,'idle'),'last_run',last.id,
          'last_started',last.started,'last_ended',last.ended,
          'wake_at',iif(last.status='waiting',last.wake_at,NULL),
          -- Start order picks an agent's color, so it must not depend on who has finished.
          'agents',json(iif(last.status IN ('ready','running','paused','waiting'),(
              SELECT json_group_array(place) FROM (
                  SELECT r.status,row_number() OVER (ORDER BY r.rowid)-1 AS place
                  FROM runs r WHERE r.thread=t.id AND r.parent IS NOT NULL
              ) WHERE status='running'
          ),'[]')))
         FROM threads t LEFT JOIN chat_worktrees w ON w.thread=t.id
         LEFT JOIN runs last ON last.rowid=(
             SELECT r.rowid FROM runs r WHERE r.thread=t.id AND r.parent IS NULL
             ORDER BY r.rowid DESC LIMIT 1
         ) WHERE {scope} ORDER BY t.updated DESC,t.rowid DESC"
    );
    rows(db, &sql, args)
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

/// The latest task of a chat in a few fields, for callers without a window.
/// The answer is the last finished assistant message of the lead agent.
pub fn result(db: &Connection, thread: &str) -> Result<Value> {
    one(
        db,
        "SELECT json_object('thread',t.id,'title',t.title,'run',r.id,'revision',r.revision,'account',r.account,'mode',r.mode,'effort',r.effort,
          'speed',(SELECT coalesce(json_extract(e.data,'$.speed'),if(json_extract(e.data,'$.fast'),'priority')) FROM events e
                   WHERE e.run=r.id AND e.kind='user' ORDER BY e.id LIMIT 1),
          'status',coalesce(r.status,'idle'),
          'error',r.error,'wake_at',iif(r.status='waiting',r.wake_at,NULL),
          'text',(SELECT e.text FROM events e WHERE e.run=r.id AND e.kind='assistant'
                  AND json_extract(e.data,'$.streaming') IS NOT 1 ORDER BY e.id DESC LIMIT 1),
          'followups',json((SELECT json_group_array(json_object(
              'id',json_extract(payload,'$.id'),'status',json_extract(payload,'$.status'),
              'delivery',coalesce(json_extract(payload,'$.delivery'),'next_safe')) ORDER BY seq)
              FROM inbox WHERE run=r.id AND kind='followup' AND consumed=0)),
          'questions',json((SELECT json_group_array(json_extract(item.value,'$.title'))
              FROM questions q JOIN runs a ON a.id=q.run JOIN json_each(q.items) item
              WHERE a.thread=t.id AND q.status='open')),
          'approvals',(SELECT count(*) FROM approvals p JOIN runs a ON a.id=p.run
              WHERE a.thread=t.id AND p.status='pending'))
         FROM threads t LEFT JOIN runs r ON r.rowid=(
             SELECT rowid FROM runs WHERE thread=t.id AND parent IS NULL ORDER BY rowid DESC LIMIT 1
         ) WHERE t.id=?",
        [thread],
    )
    .context("Chat no longer exists")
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
        thread["worktree"].is_null(),
        "Remove this chat's worktree before changing projects."
    );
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
    let (category, key) = binding(db, thread, new_task)?;
    managed(root, category, &key)
}

pub fn binding(
    db: &Connection,
    thread: &str,
    task: Option<&str>,
) -> Result<(&'static str, String)> {
    if let Some(id) = task {
        return Ok(("schedules", id.to_owned()));
    }
    Ok(match get(db, thread)?["task_folder"].as_str() {
        Some(id) => ("schedules", id.to_owned()),
        None => ("chats", thread.to_owned()),
    })
}

pub fn managed(root: &Path, category: &str, key: &str) -> Result<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_keeps_agent_start_positions_and_exposes_wake_only_while_waiting() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch(include_str!("migration_002.sql"))?;
        db.execute_batch(include_str!("migration_003.sql"))?;
        db.execute_batch(include_str!("migration_004.sql"))?;
        git::worktree::init(&db)?;
        db.execute_batch(
            "INSERT INTO projects VALUES('p','Example','/test',0);
             INSERT INTO threads(id,project,title,updated) VALUES('a','p','One',0),('b','p','Two',0);
             INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,wake_at,started,budget,instructions)
             VALUES ('lead','a',NULL,'lead','/test','test','local','[]','running',42,0,1,''),
                    ('other','b',NULL,'other','/test','test','local','[]','running',NULL,0,1,''),
                    ('elsewhere','b','other','other','/test','test','local','[]','running',NULL,0,1,''),
                    ('first','a','lead','lead','/test','test','local','[]','completed',NULL,0,1,''),
                    ('second','a','lead','lead','/test','test','local','[]','running',NULL,0,1,''),
                    ('third','a','lead','lead','/test','test','local','[]','waiting',NULL,0,1,''),
                    ('fourth','a','lead','lead','/test','test','local','[]','running',NULL,0,1,'');",
        )?;
        let running = get(&db, "a")?;
        assert_eq!(running["agents"], json!([1, 3]));
        assert_eq!(running["wake_at"], Value::Null);

        db.execute("UPDATE runs SET status='waiting' WHERE id='lead'", [])?;
        let waiting = get(&db, "a")?;
        assert_eq!(waiting["agents"], json!([1, 3]));
        assert_eq!(waiting["wake_at"], 42);

        db.execute(
            "UPDATE runs SET status='completed',ended=90 WHERE id='lead'",
            [],
        )?;
        let completed = get(&db, "a")?;
        assert_eq!(completed["agents"], json!([]));
        assert_eq!(completed["wake_at"], Value::Null);
        assert_eq!(
            (&completed["last_started"], &completed["last_ended"]),
            (&json!(0), &json!(90))
        );
        Ok(())
    }
}
