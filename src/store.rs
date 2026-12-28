use crate::*;
use rusqlite::{OptionalExtension, Params, params};

#[cfg(test)]
mod migrations;

/// During a swap, only the replacement window may inspect this uncommitted
/// view. Closing the connection before activation rolls the entire upgrade back.
#[must_use]
pub struct Startup {
    archived: Vec<PathBuf>,
}

impl Startup {
    pub fn commit(&self, db: &Connection, root: &Path) -> Result<()> {
        // Recovery can unlink raw transcripts. Sync the references first.
        db.execute_batch("COMMIT; PRAGMA synchronous=NORMAL")?;
        if let Err(error) = db.execute_batch("PRAGMA optimize") {
            diagnostics::startup_error(root, "history.optimize", &error.into());
        }
        // Keep raw transcripts until every archive reference is durable.
        for path in &self.archived {
            let _ = std::fs::remove_file(path);
        }
        if let Err(error) = helix_memory::collect(db, root) {
            diagnostics::startup_error(root, "archive.collect", &error);
        }
        // Recovery scans cold archive pages. Use SQLite's small default cache
        // until those scans finish, then give interactive work room to grow.
        db.execute_batch("PRAGMA shrink_memory; PRAGMA cache_size=-32000")?;
        Ok(())
    }
}

pub fn init(db: &mut Connection, root: &Path) -> Result<Startup> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version <= 11, "This database needs a newer Helix version");
    if version == 0 {
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
    }
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON; PRAGMA busy_timeout=4000;")?;
    let mut tx = db.transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS disk_maintenance(day INTEGER NOT NULL)")?;
    // A brand-new database has nothing to reclaim. Avoid competing with
    // its first snapshot for the writer and forcing another WAL sync.
    tx.execute(
        "INSERT INTO disk_maintenance SELECT ? WHERE NOT EXISTS (SELECT 1 FROM disk_maintenance)",
        [if version == 0 { now() / 86400 } else { -1 }],
    )?;
    if version == 0 {
        tx.execute_batch(include_str!("schema.sql"))?;
    }
    if version < 2 {
        tx.execute_batch(include_str!("migration_002.sql"))?;
    }
    if version < 3 {
        tx.execute_batch(include_str!("migration_003.sql"))?;
    }
    if version < 4 {
        tx.execute_batch(include_str!("migration_004.sql"))?;
    }
    if version < 5 {
        tx.execute_batch(include_str!("migration_005.sql"))?;
    }
    if version < 6 {
        tx.execute_batch(include_str!("migration_006.sql"))?;
    }
    // Two pre-release builds used version 7. One already has workspace snapshots.
    let versioned = version == 7 && tx.table_exists(None, "workspace_snapshots")?;
    if version < 8 {
        tx.execute_batch(include_str!("migration_008.sql"))?;
    }
    if versioned {
        tx.execute_batch("PRAGMA user_version=9")?;
    } else if version < 9 {
        tx.execute_batch(include_str!("migration_009.sql"))?;
    }
    helix_memory::init(&tx)?;
    if let Err(error) = helix_memory::RecordSync::recover(&tx, root) {
        diagnostics::startup_error(root, "archive.recover", &error);
    }
    if (1..6).contains(&version) {
        tx.execute_batch(include_str!("migration_006_archive.sql"))?;
    }
    helix_calendar::init(&tx)?;
    if version < 10 {
        tx.execute_batch(include_str!("migration_010.sql"))?;
        ensure!(
            tx.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))? == "ok",
            "History integrity check failed"
        );
        ensure!(
            !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
            "Invalid history reference"
        );
    }
    tx.execute_batch(include_str!("reader.sql"))?;
    tx.execute_batch(include_str!("stream.sql"))?;
    find::init(&tx)?;
    folders::init(&tx)?;
    git::worktree::init(&tx)?;
    if !tx.column_exists(None, "workspace_snapshots", "result_revision")? {
        tx.execute_batch(
            "ALTER TABLE workspace_snapshots ADD COLUMN result_revision INTEGER NOT NULL DEFAULT 1;
             UPDATE workspace_snapshots AS s SET result_revision=r.revision FROM runs r
             WHERE s.kind='result' AND s.run=r.id AND r.revision<>1;
             DROP INDEX IF EXISTS one_fork_result;
             CREATE UNIQUE INDEX one_fork_result ON workspace_snapshots(run,result_revision) WHERE kind='result';"
        )?;
    }
    workspace::changes::init(&tx)?;
    fit::init(&tx)?;
    // A missing write count (including all historical requests) is unknown.
    if !tx.column_exists(None, "requests", "cache_write_tokens")? {
        tx.execute_batch(
            "ALTER TABLE requests ADD COLUMN cache_write_tokens INTEGER;
             ALTER TABLE requests ADD COLUMN cache_write_30m_tokens INTEGER;
             ALTER TABLE requests ADD COLUMN cache_write_12h_tokens INTEGER;",
        )?;
    }
    context_samples::init(&tx)?;
    uploads::init(&tx)?;
    scratch::init(&tx)?;
    titles::init(&tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_repetitions(
             run TEXT PRIMARY KEY REFERENCES runs ON DELETE CASCADE,
             revision INTEGER NOT NULL, state TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS calls_turn ON calls(turn);
         CREATE INDEX IF NOT EXISTS pending_fork_results ON runs(started) WHERE fork_pending;
         CREATE INDEX IF NOT EXISTS runs_parent ON runs(parent);
         CREATE INDEX IF NOT EXISTS inbox_run ON inbox(run);
         CREATE INDEX IF NOT EXISTS inbox_pending ON inbox(run) WHERE consumed=0;
         CREATE INDEX IF NOT EXISTS run_roots ON runs(thread) WHERE parent IS NULL;
         CREATE INDEX IF NOT EXISTS run_live ON runs(thread) WHERE status IN ('ready','running','paused','waiting');
         CREATE INDEX IF NOT EXISTS scheduled_threads ON runs(thread) WHERE scheduled;
         CREATE INDEX IF NOT EXISTS status_events ON events(run) WHERE kind='status';
         CREATE INDEX IF NOT EXISTS request_inputs ON requests(run) WHERE kind='model' AND input IS NOT NULL;
         CREATE INDEX IF NOT EXISTS active_requests ON requests(run) WHERE status='pending';
         CREATE INDEX IF NOT EXISTS active_calls ON calls(run) WHERE status='executing';
         CREATE INDEX IF NOT EXISTS active_jobs ON jobs(run) WHERE status IN ('queued','running');
         DROP INDEX IF EXISTS outstanding_jobs;
         CREATE INDEX IF NOT EXISTS active_questions ON questions(run) WHERE status='open';",
    )?;
    let archived = recover(&tx, root)?;
    if version < 11 {
        retire_offline_settings(&tx)?;
    }
    snapshot::track(&tx)?;
    history::init(&tx)?;
    notes::forget_legacy_conflicts(&tx)?;
    hooks::init(&tx)?;
    // Defer posting the change until the independently launched UI has read
    // its first snapshot. Ordinary launches commit immediately in Updates::new.
    tx.set_drop_behavior(rusqlite::DropBehavior::Ignore);
    Ok(Startup { archived })
}

// Version 5 allowed a task to run without a working folder or to wait on
// a tool permission. Upgrade live work in the startup transaction. Keep the
// original history and completed child folders available after the update.
fn upgrade_active_tasks(db: &Connection, root: &Path) -> Result<()> {
    for row in rows(db,
        "SELECT json_array(r.thread,r.id) FROM runs r JOIN threads t ON t.id=r.thread
         WHERE t.project IS NULL AND r.parent IS NULL AND r.status IN ('ready','running','waiting','paused')", [])? {
        // A missing or inaccessible folder in one chat cannot prevent startup.
        if let Err(err) = chats::workspace(db, root, s(&row[0]), None) {
            event_once(db, s(&row[1]), "error", &format!("Chat folder unavailable. {err}"), json!({}), Some("workspace:unavailable"))?;
        }
    }
    db.execute(
        "UPDATE runs AS child SET cwd=owner.cwd,gmail=owner.gmail
         FROM runs AS owner WHERE owner.id=child.root_run AND child.parent IS NOT NULL AND child.fork IS NULL
         AND child.status IN ('ready','running','waiting','paused') AND child.cwd<>owner.cwd",
        [],
    )?;
    for row in rows(db,
        "SELECT json_array(q.id,q.run) FROM questions q
         WHERE q.status='open' AND (q.approval IS NOT NULL OR q.id IN (SELECT question FROM research))", [])? {
        let (id,run) = (s(&row[0]),s(&row[1]));
        db.execute("UPDATE questions SET status='obsolete' WHERE id=?", [id])?;
        db.execute("UPDATE runs SET wait_for='any' WHERE id=?1 AND wait_for='answer'
                    AND NOT EXISTS(SELECT 1 FROM questions WHERE run=?1 AND status='open')", [run])?;
        notify(db, run, &format!("question:{id}"), "tool_update", &json!({
            "question":id, "note":"The previous tool prompt is obsolete. No reply was given or action performed. Continue according to the owner's instructions using the current tools."
        }))?;
    }
    Ok(())
}

fn recover(tx: &Connection, root: &Path) -> Result<Vec<PathBuf>> {
    let mut archived = vec![];
    upgrade_active_tasks(tx, root)?;
    inference::interrupt(tx, None, None)?;
    tx.execute_batch(
        "UPDATE workspace_forks SET agent=NULL WHERE agent IS NOT NULL AND NOT EXISTS(SELECT 1 FROM runs WHERE id=workspace_forks.agent);
        UPDATE runs SET status='ready' WHERE status='running';
        UPDATE inbox SET payload=json_set(payload,'$.status','queued')
          WHERE consumed=0 AND kind='followup' AND (
            json_extract(payload,'$.status')='steering' OR
            (json_extract(payload,'$.status')='accepted' AND NOT EXISTS(SELECT 1 FROM turns WHERE run=inbox.run)));
        UPDATE runs SET missing=missing+(SELECT count(*) FROM requests q WHERE q.run=runs.id AND q.status='pending')
          WHERE id IN (SELECT run FROM requests WHERE status='pending');
        UPDATE requests SET status='interrupted',stage=NULL WHERE status='pending';
        UPDATE effects SET status='unknown' WHERE status='executing';
        UPDATE calls SET status='unknown',result=json_object('operation_id',id,'error','Outcome unknown after interruption. Inspect the saved result before continuing. Do not repeat the operation.') WHERE status='executing';",
    )?;
    for turn in rows(
        tx,
        "SELECT DISTINCT json_quote(turn) FROM calls WHERE status='unknown' AND turn IN (SELECT id FROM turns)",
        [],
    )? {
        skip_remaining(tx, s(&turn))?;
    }
    for row in rows(
        tx,
        "SELECT json_array(run,id) FROM effects WHERE status='unknown'",
        [],
    )? {
        let (run, id) = (s(&row[0]), s(&row[1]));
        event_once(
            tx,
            run,
            "error",
            "Outcome unknown. Check the external result before retrying.",
            json!({"operation_id":id}),
            Some(&format!("unknown:{id}")),
        )?;
    }
    for row in rows(
        tx,
        "SELECT json_array(run,id,'job',json_extract(args,'$.op')) FROM jobs WHERE status IN ('running','queued')
         UNION ALL SELECT json_array(run,id,'call',json_extract(args,'$.op')) FROM calls
         WHERE name='workspace' AND status='unknown' AND result IS NOT NULL AND json_valid(args)
         AND NOT EXISTS(SELECT 1 FROM jobs WHERE jobs.id=calls.id)
         AND NOT EXISTS(SELECT 1 FROM events WHERE events.run=calls.run AND source='partial:'||calls.id)",
        [],
    )? {
        let (run, id) = (s(&row[0]), s(&row[1]));
        let mut data = json!({"operation_id":id,"status":"failed","incomplete":true,"error":"Interrupted by service restart. Check the workspace before retrying."});
        // A spool may have been fsynced without a committed row, or the archive
        // may be complete even though the tool acknowledgement never committed.
        if let Ok(parsed) = uuid::Uuid::parse_str(id) {
            let path = root.join("spool").join(parsed.to_string());
            let previous = find(tx, "SELECT id FROM memory_blocks WHERE run=? AND event_key=?", params![run, id])?;
            if previous.is_some() || path.is_file() {
                let owner = Run::get(tx, run)?;
                let memory = owner.history(tx, root);
                let source = if let Some(previous) = previous {
                    Ok(previous)
                } else if row[3] == "image" {
                    memory.attachment(id, &path, "Incomplete image")
                } else {
                    memory.archive_file(id, &path, "Interrupted output", false)
                };
                match source {
                    Ok(source) => {
                        data["source_id"] = json!(source);
                        data["output"] = json!(memory.preview(&source).ok());
                        archived.push(path);
                    }
                    Err(_) => data["error"] = json!("Interrupted output is incomplete. Check disk space and the private spool."),
                }
            }
        }
        if row[2] == "call" {
            tx.execute("UPDATE calls SET result=? WHERE id=?", params![data.to_string(), id])?;
            event_once(tx, run, "result", "Command interrupted", data, Some(&format!("partial:{id}")))?;
            continue;
        }
        data["job"] = json!(id);
        tx.execute("UPDATE jobs SET status='interrupted',result=? WHERE id=?", params![data.to_string(), id])?;
        event(tx, run, "job", "Background job interrupted", data.clone())?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs j JOIN runs r ON j.run=r.id AND j.revision=r.revision
             WHERE j.id=? AND r.status IN ('ready','waiting','paused'))", [id], |row| row.get(0))?;
        if current {
            notify(tx, run, &format!("job:{id}"), "job", &data)?;
        }
    }
    // Close the timeline rows of other interrupted tools. Workspace output was
    // recovered above. Calls of ended runs may date from an earlier restart.
    tx.execute(
        "INSERT INTO events(run,kind,at,revision,text,data,source)
         SELECT run,'result',?1,revision,'Tool interrupted',
                json_set(result,'$.tool',name,'$.status','failed','$.incomplete',json('true')),
                'partial:'||id
         FROM calls WHERE status='unknown' AND result IS NOT NULL
           AND name<>'workspace' AND (turn GLOB 'code:*'
             OR run IN (SELECT id FROM runs WHERE status IN ('ready','waiting','paused')))
         ON CONFLICT(run,source) DO NOTHING",
        [now()],
    )?;
    tx.execute(
        "UPDATE calls SET args='{}',result=NULL
         WHERE status='unknown' AND result IS NOT NULL AND turn GLOB 'code:*'",
        [],
    )?;
    Ok(archived)
}

/// Calls after an interrupted one were planned for its normal result. Return
/// the whole batch to the model instead of running them.
pub fn skip_remaining(db: &Connection, turn: &str) -> Result<()> {
    db.execute(
        "UPDATE calls SET status='skipped',result=json_object('operation_id',id,'error',
            'Not run. A service restart interrupted an earlier call in this batch. Check its outcome before deciding whether to run this one.')
         WHERE turn=? AND status='pending'",
        [turn],
    )?;
    Ok(())
}

pub fn rows(db: &Connection, sql: &str, args: impl Params) -> Result<Vec<Value>> {
    let mut stmt = db.prepare_cached(sql)?;
    let mut cursor = stmt.query(args)?;
    let mut out = Vec::new();
    while let Some(row) = cursor.next()? {
        out.push(serde_json::from_str(row.get_ref(0)?.as_str()?)?);
    }
    Ok(out)
}
pub fn one(db: &Connection, sql: &str, args: impl Params) -> Result<Value> {
    rows(db, sql, args)?
        .into_iter()
        .next()
        .context("Record no longer available")
}
pub fn find(db: &Connection, sql: &str, args: impl Params) -> Result<Option<String>> {
    Ok(db.query_row(sql, args, |r| r.get(0)).optional()?)
}

pub fn owner_instructions(db: &Connection) -> Result<String> {
    Ok(find(
        db,
        "SELECT text FROM owner_instructions WHERE singleton=1",
        [],
    )?
    .unwrap_or_default())
}

/// Never let an update run previously restricted work with broader access.
/// Preserve the task, schedule and decision history in the startup transaction.
fn retire_offline_settings(db: &Connection) -> Result<()> {
    for row in rows(
        db,
        "SELECT json_array(run,id) FROM jobs WHERE status='approval'",
        [],
    )? {
        let (run, id) = (s(&row[0]), s(&row[1]));
        let message = "This download request expired during the update. Nothing was downloaded.";
        let result = json!({"job":id,"status":"failed","error":message,"executed":false});
        db.execute(
            "UPDATE jobs SET status='failed',result=?,args='{}' WHERE id=?",
            params![result.to_string(), id],
        )?;
        event(db, run, "job", message, result.clone())?;
        notify(db, run, &format!("job:{id}"), "job", &result)?;
    }
    db.execute(
        "UPDATE approvals SET status='revoked',decided=?,args='{}',detail=''
                WHERE status IN ('pending','approved') OR (status='consumed' AND scope='task')",
        [now()],
    )?;
    db.execute(
        "UPDATE approvals SET args='{}',detail='' WHERE args<>'{}' OR detail<>''",
        [],
    )?;
    if db.table_exists(None, "service_settings")?
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_settings WHERE singleton=1 AND protected=0)",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        for root in rows(
            db,
            "SELECT DISTINCT json_quote(root_run) FROM runs WHERE status IN ('ready','running','waiting')",
            [],
        )? {
            commands::pause_tree(db, s(&root))?;
        }
        // A running one-time schedule has no next occurrence. Its run was paused above.
        for task in rows(
            db,
            "SELECT json_object('id',id,'revision',revision) FROM calendar_tasks
            WHERE status='active' AND (active_run IS NULL OR json_extract(task,'$.repeat')<>'once'
              OR EXISTS(SELECT 1 FROM calendar_triggers WHERE schedule_id=calendar_tasks.id))",
            [],
        )? {
            helix_calendar::command(db, "pause", task, now())?;
        }
    }
    db.execute_batch("DROP TABLE IF EXISTS service_settings; PRAGMA user_version=11;")?;
    Ok(())
}

pub fn event(db: &Connection, run: &str, kind: &str, text: &str, data: Value) -> Result<()> {
    event_once(db, run, kind, text, data, None)
}
pub fn event_once(
    db: &Connection,
    run: &str,
    kind: &str,
    text: &str,
    data: Value,
    source: Option<&str>,
) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO events(run,kind,at,revision,text,data,source)
         SELECT id,?,?,revision,?,?,? FROM runs WHERE id=? ON CONFLICT(run,source) DO NOTHING",
    )?
    .execute(params![kind, now(), text, data.to_string(), source, run])?;
    Ok(())
}

pub fn notify(db: &Connection, run: &str, source: &str, kind: &str, payload: &Value) -> Result<()> {
    if db.execute(
        "INSERT OR IGNORE INTO inbox(run,source,kind,payload) VALUES(?,?,?,?)",
        params![run, source, kind, payload.to_string()],
    )? == 1
        && !(kind == "followup" && payload["delivery"] == "after_turn")
    {
        db.execute("UPDATE runs SET status='ready' WHERE id=? AND status='waiting' AND (wait_for IS NULL OR wait_for='any' OR wait_for=? OR wait_for=? OR ? IN ('answer','steer','approval','followup','wake'))", params![run, source, kind, kind])?;
    }
    Ok(())
}

pub fn pending(db: &Connection, run: &str) -> Result<bool> {
    Ok(pending_signal(db, run)?.is_some())
}

pub fn pending_signal(db: &Connection, run: &str) -> Result<Option<String>> {
    // Older inbox rows can still carry an owner's answer as "approval".
    find(
        db,
        "SELECT i.kind
         FROM inbox i JOIN runs r ON i.run=r.id WHERE i.run=? AND consumed=0
        AND (i.kind != 'followup' OR json_extract(i.payload,'$.delivery') IS NOT 'after_turn')
        AND (r.wait_for IS NULL OR r.wait_for='any' OR r.wait_for=i.source OR r.wait_for=i.kind OR i.kind IN ('answer','steer','approval','followup','wake'))
        ORDER BY i.seq LIMIT 1",
        [run],
    )
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Run {
    pub id: String,
    pub thread: String,
    pub project: String,
    pub root_run: String,
    pub parent: Option<String>,
    pub cwd: PathBuf,
    // Set for a workspace invocation, inherited by nested Code Mode calls.
    #[serde(skip)]
    pub folder: Option<String>,
    #[serde(default)]
    pub fork: Option<String>,
    pub account: String,
    pub model: Option<String>,
    pub context_window: Option<u64>,
    pub gmail: Option<String>,
    pub mode: String,
    pub effort: Option<String>,
    /// Inherited from the first message unless the owner set the agent's speed.
    #[serde(default)]
    pub speed: Option<String>,
    pub status: String,
    pub revision: i64,
    pub deadline: Option<i64>,
    pub instructions: String,
    pub turns: i64,
    pub budget: i64,
    pub scheduled: bool,
    // Supplied only by the service for an executing background script.
    #[serde(skip)]
    pub job: Option<String>,
}

impl Run {
    /// Scheduled tasks and subagents must settle their work with their owner.
    pub fn can_leave_shell_running(&self) -> bool {
        self.parent.is_none() && !self.scheduled
    }

    pub fn get(db: &Connection, id: &str) -> Result<Self> {
        // Instructions can be long and are needed intact, including newlines.
        // Avoid JSON encoding and decoding the whole record on each state check.
        db.prepare_cached(
            "SELECT r.id,r.thread,coalesce(t.project,'chat:'||t.id),r.root_run,r.parent,
                    r.cwd,r.account,r.model,r.context_window,r.gmail,r.mode,r.effort,r.status,
                    r.revision,r.deadline,r.instructions,r.turns,r.budget,r.scheduled,
                    (SELECT speed FROM run_speeds WHERE id=r.id),
                    r.fork
             FROM runs r JOIN threads t ON r.thread=t.id WHERE r.id=?",
        )?
        .query_row([id], |row| {
            Ok(Self {
                id: row.get(0)?,
                thread: row.get(1)?,
                project: row.get(2)?,
                root_run: row.get(3)?,
                parent: row.get(4)?,
                cwd: PathBuf::from(row.get::<_, String>(5)?),
                folder: None,
                account: row.get(6)?,
                model: row.get(7)?,
                context_window: row.get(8)?,
                gmail: row.get(9)?,
                mode: row.get(10)?,
                effort: row.get(11)?,
                status: row.get(12)?,
                revision: row.get(13)?,
                deadline: row.get(14)?,
                instructions: row.get(15)?,
                turns: row.get(16)?,
                budget: row.get(17)?,
                scheduled: row.get(18)?,
                speed: row.get(19)?,
                fork: row.get(20)?,
                job: None,
            })
        })
        .optional()?
        .context("Record no longer available")
    }
    pub fn standalone(&self) -> bool {
        self.project.starts_with("chat:")
    }
    pub fn check(&self, db: &Connection) -> Result<()> {
        let current: bool = db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN runs owner ON r.root_run=owner.id
                 WHERE r.id=?1 AND r.revision=?2 AND owner.status IN ('running','ready','waiting')
                   AND ((?3 IS NULL AND r.status='running')
                     OR (r.status IN ('running','waiting','ready') AND EXISTS(
                        SELECT 1 FROM jobs j WHERE j.id=?3 AND j.run=r.id
                          AND j.revision=r.revision AND j.status='running'))))",
            )?
            .query_row(params![self.id, self.revision, self.job], |r| r.get(0))?;
        ensure!(current, "Task is no longer current");
        ensure!(
            !self.scheduled || helix_calendar::assigned(db, &self.root_run)?,
            "Schedule changed"
        );
        Ok(())
    }
    pub fn check_effect(&self, db: &Connection) -> Result<()> {
        self.check(db)?;
        ensure!(
            !self.scheduled || helix_calendar::current(db, &self.root_run, now())?,
            "This scheduled task has been superseded"
        );
        Ok(())
    }
    /// Follow-ups can refer to earlier agents' files. A child can also look up
    /// its ancestors' sources, without replaying their histories or a sibling's.
    pub fn context<'a>(
        &'a self,
        db: &'a Connection,
        root: &'a Path,
    ) -> Result<helix_memory::Memory<'a>> {
        let memory = self.history(db, root).with_family_lookup(self);
        if self.model.as_deref() == Some("gpt-6.3-astra") && self.mode != "persistent" {
            return Ok(memory.with_tool_meter());
        }
        Ok(memory)
    }

    /// Root runs share a chat history. Each agent keeps its own across restarts.
    pub fn history_scope(&self) -> &str {
        if self.parent.is_some() {
            &self.id
        } else {
            &self.thread
        }
    }

    pub fn history<'a>(&'a self, db: &'a Connection, root: &'a Path) -> helix_memory::Memory<'a> {
        helix_memory::Memory::new(db, root, &self.project, self.history_scope(), &self.id)
            .defer_record_sync()
    }
}

impl helix_memory::FamilyLookup for Run {
    fn family(&self, db: &Connection) -> Result<helix_memory::Family> {
        let descendants = if self.parent.is_none() {
            db.prepare_cached("SELECT id FROM runs WHERE thread=? AND parent IS NOT NULL")?
                .query_map([&self.thread], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            db.prepare_cached(
                "WITH RECURSIVE descendants(id) AS (
                    SELECT id FROM runs WHERE thread=?1 AND parent=?2
                    UNION
                    SELECT r.id FROM runs r JOIN descendants d ON r.parent=d.id WHERE r.thread=?1
                 ) SELECT id FROM descendants",
            )?
            .query_map(params![self.thread, self.id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let ancestors = if let Some(parent) = self.parent.as_deref() {
            let mut statement = db.prepare_cached(
                "WITH RECURSIVE ancestors(id,parent) AS (
                    SELECT id,parent FROM runs WHERE thread=?1 AND id=?2
                    UNION
                    SELECT r.id,r.parent FROM runs r JOIN ancestors a ON r.id=a.parent WHERE r.thread=?1
                 ) SELECT CASE WHEN parent IS NULL THEN ?1 ELSE id END,id FROM ancestors",
            )?;
            statement
                .query_map(params![self.thread, parent], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![]
        };
        Ok(helix_memory::Family {
            descendants,
            ancestors,
        })
    }
}

pub fn finish(db: &Connection, run: &str, state: &str, error: Option<&str>) -> Result<()> {
    let changed = db.execute("UPDATE runs SET status=?,ended=?,error=?,wait_for=NULL,wake_at=NULL WHERE id=? AND status IN ('running','waiting','paused','ready')", params![state, now(), error, run])?;
    if changed == 0 {
        return Ok(());
    }
    refund(db, run)?;
    // A failed owner is already terminal when cancel_tree visits its descendants.
    // Close its jobs and mark unresolved effects in the same transaction.
    if matches!(state, "failed" | "cancelled") {
        inference::interrupt(db, Some(run), None)?;
        db.execute(
            "UPDATE jobs SET status='cancelled' WHERE run=? AND status IN ('running','queued')",
            [run],
        )?;
        db.execute(
            "UPDATE effects SET status='unknown' WHERE run=? AND status='executing'",
            [run],
        )?;
    }
    followups::close(db, run, "undelivered")?;
    db.execute("DELETE FROM pending_uploads WHERE run=?", [run])?;
    db.execute(
        "UPDATE questions SET status='obsolete' WHERE run=? AND status='open'",
        [run],
    )?;
    db.execute(
        "UPDATE threads SET updated=? WHERE id=(SELECT thread FROM runs WHERE id=?)",
        params![now(), run],
    )?;
    if let Some(e) = error {
        event(db, run, "error", e, json!({}))?;
    }
    // Snapshotting an agent's tree can take time. Keep its result pending
    // across restarts without walking files under the database lock.
    if db.execute(
        "UPDATE runs SET fork_pending=1 WHERE id=? AND parent IS NOT NULL AND fork IS NOT NULL",
        [run],
    )? == 0
    {
        child_result(db, run, json!({}))?;
    }
    Ok(())
}

/// Bytes of an agent's answer that its result includes.
pub const SUMMARY: usize = 8192;

/// The last answer and the key of its archived copy, if it is a long one.
pub fn last_answer(db: &Connection, run: &str) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT text,'answer:' || coalesce(source,id) FROM events
             WHERE run=?1 AND revision=(SELECT revision FROM runs WHERE id=?1)
               AND kind='assistant' ORDER BY id DESC LIMIT 1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn child_result(db: &Connection, run: &str, mut result: Value) -> Result<()> {
    let row = one(
        db,
        "SELECT json_array(parent,status,error,revision) FROM runs WHERE id=?",
        [run],
    )?;
    if let Some(parent) = row[0].as_str() {
        let answer = last_answer(db, run)?;
        result["child"] = json!(run);
        result["status"] = row[1].clone();
        result["error"] = row[2].clone();
        result["revision"] = row[3].clone();
        if let Some((text, key)) = &answer
            && text.len() > SUMMARY
        {
            result["source_id"] = json!(find(
                db,
                "SELECT id FROM memory_blocks WHERE run=? AND event_key=? AND kind='file'",
                params![run, key],
            )?);
        }
        result["summary"] = json!(answer.map(|(text, _)| clip(&text, SUMMARY)));
        event(db, parent, "job", "Agent finished", result.clone())?;
        notify(db, parent, &format!("child:{run}"), "child", &result)?;
    }
    Ok(())
}

/// Return an agent's unused requests to its parent. The caller has just made
/// the agent terminal, which happens once. Its own budget shrinks by the same
/// amount, so the tree's total never changes. A request that was interrupted
/// or failed counts as used.
fn refund(db: &Connection, run: &str) -> Result<()> {
    let spare: i64 = db.query_row(
        "SELECT budget-max(turns,(SELECT count(*) FROM requests WHERE run=runs.id AND kind='model'))
         FROM runs WHERE id=?",
        [run],
        |row| row.get(0),
    )?;
    if spare > 0
        && db.execute(
            "UPDATE runs SET budget=budget+?1 WHERE id=(SELECT parent FROM runs WHERE id=?2)",
            params![spare, run],
        )? == 1
    {
        db.execute(
            "UPDATE runs SET budget=budget-? WHERE id=?",
            params![spare, run],
        )?;
    }
    Ok(())
}

pub fn invalidate(db: &Connection, run: &str) -> Result<()> {
    inference::interrupt(db, Some(run), None)?;
    followups::close(db, run, "superseded")?;
    db.execute("UPDATE runs SET revision=revision+1 WHERE id=?", [run])?;
    db.execute(
        "UPDATE questions SET status='obsolete' WHERE run=? AND status='open'",
        [run],
    )?;
    db.execute("DELETE FROM interface_waits WHERE run=?", [run])?;
    Ok(())
}

pub fn ask(db: &Connection, r: &Run, items: &Value) -> Result<String> {
    r.check(db)?;
    let questions = items.as_array().context("Supply a questions array")?;
    ensure!(
        (1..=12).contains(&questions.len()) && items.to_string().len() <= 32768,
        "Invalid question count or size"
    );
    let mut ids = std::collections::HashSet::new();
    for q in questions {
        ensure!(ids.insert(required(q, "id")?), "Duplicate question id");
        required(q, "title")?;
        if let Some(choice) = q.get("recommended").filter(|v| !v.is_null()) {
            ensure!(
                choice.is_string()
                    && q["options"]
                        .as_array()
                        .is_some_and(|options| options.contains(choice)),
                "Use an exact option for recommended, or omit it"
            );
        }
        if let Some(options) = q.get("options").filter(|v| !v.is_null()) {
            ensure!(
                options
                    .as_array()
                    .is_some_and(|o| o.len() <= 16 && o.iter().all(|x| !s(x).is_empty())),
                "Invalid question options"
            );
        }
    }
    let id = uuid();
    db.execute(
        "INSERT INTO questions(id,run,revision,items,status) VALUES(?,?,?,?,'open')",
        params![id, r.id, r.revision, items.to_string()],
    )?;
    event(
        db,
        &r.id,
        "ask",
        s(&items[0]["title"]),
        json!({"question":id}),
    )?;
    Ok(id)
}

pub fn answer(db: &Connection, a: &Value) -> Result<()> {
    let id = required(a, "question")?;
    let q = one(
        db,
        "SELECT json_object('run',q.run,'items',json(items),'revision',q.revision)
        FROM questions q JOIN runs r ON r.id=q.run WHERE q.id=? AND r.status IN ('running','ready','waiting','paused')
        AND q.status='open' AND r.revision=q.revision",
        [id],
    )
    .context("No longer needed")?;
    let run = s(&q["run"]);
    let r = Run::get(db, run)?;
    ensure!(
        !r.scheduled || helix_calendar::current(db, &r.root_run, now())?,
        "No longer needed"
    );
    let answers = a["answers"].as_object().context("Answers required")?;
    let items = q["items"].as_array().context("Missing question")?;
    ensure!(
        answers.len() == items.len()
            && items.iter().all(|item| answers
                .get(s(&item["id"]))
                .is_some_and(|v| v.is_null() || !s(v).trim().is_empty()))
            && a["answers"].to_string().len() <= 65536,
        "Answer or skip each question"
    );
    db.execute(
        "UPDATE questions SET status='answered',answers=? WHERE id=?",
        params![a["answers"].to_string(), id],
    )?;
    // Record the owner's actual answers separately from the agent's question.
    let mut info = json!({"question":id,"answers":answers});
    let mut skipped = Vec::new();
    let mut text = Vec::with_capacity(items.len());
    for item in items {
        let key = s(&item["id"]);
        if let Some(value) = answers[key].as_str() {
            text.push(value);
        } else {
            skipped.push(key);
            text.push("Skipped");
        }
    }
    if !skipped.is_empty() {
        info["skipped"] = json!(skipped);
    }
    event(db, run, "answer", &text.join("\n"), info.clone())?;
    notify(db, run, &format!("question:{id}"), "answer", &info)?;
    Ok(())
}

pub fn discard_copy(file: tempfile::TempPath, ticket: tempfile::TempPath) {
    // If shutdown interrupts removal, the ticket also covers startup cleanup.
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn_blocking(move || drop((file, ticket)));
    }
}

/// Serialize deletion with copying pending records. Both take archive_io
/// before inspecting current ownership and release the DB before disk I/O.
pub fn collect_archive(app: &App) -> Result<()> {
    let _archive = app.archive_io.lock();
    let plan = helix_memory::Collection::plan(&app.db.lock())?;
    plan.remove(&app.root, |id| {
        helix_memory::Collection::retained(&app.db.lock(), id)
    })?;
    plan.finish(&app.db.lock())
}

pub async fn sweep_archive(app: &App) -> Result<()> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _activity = app.updates.activity()?;
        collect_archive(&app)
    })
    .await?
}

/// Drain committed text copies on demand. A failed sync stays queued for
/// the next write or startup. Bookkeeping must not advance the UI cursor.
pub async fn sync_records(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    loop {
        let service = app.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            let _activity = service.updates.activity()?;
            let records = helix_memory::RecordSync::batch(&service.db.lock())?;
            let mut saved = Vec::new();
            for record in records {
                let _archive = service.archive_io.lock();
                if service.shutdown.is_cancelled() || service.updates.draining() {
                    break;
                }
                let Some((items, digest)) = record.load(&service.db.lock())? else {
                    continue;
                };
                match record.sync(&service.root, &items, &digest) {
                    Ok(()) => saved.push(record),
                    Err(error) => service.diagnostics.error("archive.sync", &error),
                }
            }
            if !saved.is_empty() {
                helix_memory::RecordSync::finish_batch(&service.db.lock(), &saved)?;
            }
            Ok(())
        })
        .await;
        if let Err(error) = result.map_err(anyhow::Error::from).and_then(|r| r) {
            app.diagnostics.error("archive.sync", &error);
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = app.record_sync.notified() => {}
        }
    }
}
