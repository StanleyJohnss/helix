//! Persistent local calendar. All times at this boundary are Unix seconds.
//! The service owns account bindings, the device clock, runs and physical wake requests.

mod rule;

pub use rule::next_local;

/// Provide the local IANA zone to the schedule tool without guessing from
/// today's numeric offset, which can change with daylight saving time.
pub fn local_zone() -> Option<String> {
    jiff::tz::TimeZone::try_system_with_tz_env(None)
        .ok()?
        .iana_name()
        .map(str::to_owned)
}

use anyhow::{Context, Result, bail, ensure};
use rule::{Repeat, Rule};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// Only fixed, user-facing reasons may cross from launch errors into task state.
/// Raw errors can include private paths, instructions or account information.
#[derive(Debug)]
pub struct Blocked(pub &'static str);

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Blocked {}

/// Initialize tables without changing the service's schema version.
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS calendar_tasks(
            id TEXT PRIMARY KEY,
            task TEXT NOT NULL,
            project TEXT AS (json_extract(task,'$.project')) STORED NOT NULL,
            status TEXT AS (json_extract(task,'$.status')) STORED NOT NULL,
            revision INTEGER AS (json_extract(task,'$.revision')) STORED NOT NULL,
            next_due INTEGER AS (json_extract(task,'$.next_due')) STORED,
            active_run TEXT AS (json_extract(task,'$.active_run')) STORED UNIQUE,
            pending INTEGER AS (json_extract(task,'$.pending.count')) STORED,
            wake INTEGER AS (json_extract(task,'$.wake')) STORED NOT NULL
        );
        CREATE INDEX IF NOT EXISTS calendar_due ON calendar_tasks(status,next_due);
        CREATE TABLE IF NOT EXISTS calendar_history(
            schedule_id TEXT NOT NULL REFERENCES calendar_tasks(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL,
            first_due INTEGER NOT NULL,
            latest_due INTEGER NOT NULL,
            count INTEGER NOT NULL CHECK(count > 0),
            actual INTEGER NOT NULL,
            zone TEXT NOT NULL,
            run_id TEXT NOT NULL UNIQUE,
            status TEXT NOT NULL,
            manual INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(schedule_id,revision,latest_due)
        );
        CREATE INDEX IF NOT EXISTS calendar_runs ON calendar_history(schedule_id);",
    )?;
    atomic(db, |db| {
        let has_manual: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('calendar_history') WHERE name='manual')",
            [],
            |row| row.get(0),
        )?;
        if !has_manual {
            db.execute(
                "ALTER TABLE calendar_history ADD COLUMN manual INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        migrate_instructions(db)
    })
}

// A separate search topic could carry user instructions missing from the
// original prompt. Preserve them without changing the revision of a live run.
fn migrate_instructions(db: &Connection) -> Result<()> {
    let legacy = db
        .prepare(
            "SELECT id,task FROM calendar_tasks
             WHERE json_type(task,'$.topic') IS NOT NULL OR json_type(task,'$.grants') IS NOT NULL",
        )?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, raw) in legacy {
        let mut fields: serde_json::Map<String, Value> = serde_json::from_str(&raw)?;
        fields.remove("grants");
        if let Some(Value::String(topic)) = fields.remove("topic")
            && !topic.trim().is_empty()
        {
            let Some(Value::String(prompt)) = fields.get_mut("prompt") else {
                bail!("Could not restore scheduled task instructions.");
            };
            if !prompt.contains(topic.trim()) {
                prompt.push_str("\n\nSearch topic\n");
                prompt.push_str(&topic);
            }
        }
        db.execute(
            "UPDATE calendar_tasks SET task=?1 WHERE id=?2",
            params![serde_json::to_string(&fields)?, id],
        )?;
    }
    Ok(())
}

// Join the service's transaction if the caller is already handling an IPC command.
// In that case, the owner must propagate errors and roll back the entire command.
fn atomic<T>(db: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    if !db.is_autocommit() {
        return f(db);
    }
    let tx = db.unchecked_transaction()?;
    let result = f(&tx)?;
    tx.commit()?;
    Ok(result)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Local,
    Persistent,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Config {
    project: String,
    account: String,
    model: Option<String>,
    effort: Option<String>,
    title: String,
    prompt: String,
    #[serde(flatten)]
    rule: Rule,
    #[serde(default)]
    wake: bool,
    gmail: Option<String>,
    #[serde(default)]
    mode: Mode,
}

impl Config {
    fn parse(args: Value) -> Result<Self> {
        let config: Self = serde_json::from_value(args).context(
            "Check the task details, local date, time, repeat interval and IANA time zone.",
        )?;
        ensure!(
            !config.account.trim().is_empty() && !config.project.trim().is_empty(),
            "Choose a project and an account."
        );
        ensure!(
            !config.title.trim().is_empty() && config.title.chars().count() <= 120,
            "Enter a title of up to 120 characters."
        );
        ensure!(
            !config.prompt.trim().is_empty() && config.prompt.len() <= 256 * 1024,
            "Enter up to 256 KiB of task instructions."
        );
        ensure!(
            config
                .gmail
                .as_ref()
                .is_none_or(|name| !name.trim().is_empty()),
            "Use a valid Gmail account or leave it unset."
        );
        Ok(config)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Active,
    Paused,
    Cancelled,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Period {
    first_due: i64,
    latest_due: i64,
    count: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Task {
    id: String,
    revision: i64,
    status: Status,
    #[serde(flatten)]
    config: Config,
    next_due: Option<i64>,
    // Independent of deletable chat history, to prevent replay after a clock change.
    #[serde(default)]
    consumed_through: Option<i64>,
    active_run: Option<String>,
    pending: Option<Period>,
    blocked: Option<String>,
}

impl Task {
    fn new(args: Value, now: i64) -> Result<Self> {
        let config = Config::parse(args)?;
        let due = config.rule.first(now)?;
        ensure!(due >= now, "Choose a future time for a one-time task.");
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            revision: 1,
            status: Status::Active,
            config,
            next_due: Some(due),
            consumed_through: None,
            active_run: None,
            pending: None,
            blocked: None,
        })
    }

    fn load(db: &Connection, args: &Value) -> Result<Self> {
        let id = args["id"].as_str().context("Choose a scheduled task.")?;
        let raw = db
            .query_row(
                "SELECT task FROM calendar_tasks WHERE id = ?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .context("This task no longer exists.")?;
        let task: Self = serde_json::from_str(&raw)?;
        ensure!(
            args.get("project")
                .is_none_or(|p| *p == task.config.project),
            "This task belongs to a different project."
        );
        ensure!(
            args.get("account")
                .is_none_or(|a| *a == task.config.account),
            "This task belongs to a different account."
        );
        Ok(task)
    }

    fn save(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO calendar_tasks(id,task) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET task = excluded.task",
            params![self.id, serde_json::to_string(self)?],
        )?;
        Ok(())
    }

    fn view(&self, db: &Connection) -> Result<Value> {
        let mut view = serde_json::to_value(self)?;
        view["last"] = history(db, &self.id, 1, 0)?.pop().unwrap_or_default();
        Ok(view)
    }

    fn check_revision(&self, args: &Value) -> Result<()> {
        ensure!(
            args["revision"].as_i64() == Some(self.revision),
            "This task has changed. Reopen it before editing."
        );
        Ok(())
    }

    fn change(&mut self, cmd: &str, args: Value, now: i64) -> Result<()> {
        self.check_revision(&args)?;
        ensure!(
            matches!(self.status, Status::Active | Status::Paused),
            "This task is no longer active."
        );
        ensure!(
            cmd == "cancel" || self.active_run.is_none() || self.config.rule.repeat != Repeat::Once,
            "This one-time task is already running. You can cancel it."
        );
        let mut reset = false;
        match cmd {
            "update" => {
                let mut fields = serde_json::to_value(&self.config)?;
                for (key, value) in fields.as_object_mut().context("Invalid task data.")? {
                    if let Some(v) = args.get(key) {
                        *value = v.clone();
                    }
                }
                let config = Config::parse(fields)?;
                ensure!(
                    self.config.gmail.is_none() || self.config.gmail == config.gmail,
                    "This task belongs to a different Gmail account."
                );
                if config == self.config {
                    return Ok(());
                }
                if self.config.rule != config.rule {
                    ensure!(
                        config.rule.first(now)? >= now,
                        "Choose a future time for a one-time task."
                    );
                    reset = true;
                }
                self.config = config;
            }
            "pause" if self.status == Status::Active => self.status = Status::Paused,
            "resume" if self.status == Status::Paused => {
                self.status = Status::Active;
                reset = true;
            }
            "cancel" => self.status = Status::Cancelled,
            _ => bail!("This scheduled task cannot be changed that way."),
        }
        self.revision += 1;
        if self.status != Status::Active {
            self.pending = None;
            self.next_due = None;
            self.blocked = None;
        } else if reset {
            // The clock might have moved backwards while this task was paused.
            let last = self.consumed_through;
            let floor = last.map_or(now, |time| now.max(time + 1));
            let due = self.config.rule.first(floor)?;
            ensure!(
                last.is_none_or(|time| due > time),
                "This time has already run."
            );
            self.next_due = Some(due);
            self.pending = None;
            self.blocked = None;
        }
        Ok(())
    }

    fn collect_due(&mut self, now: i64) -> Result<()> {
        while let Some(due) = self.next_due.filter(|due| *due <= now) {
            let period = self.pending.get_or_insert(Period {
                first_due: due,
                latest_due: due,
                count: 0,
            });
            period.latest_due = due;
            period.count += 1;
            self.next_due = self.config.rule.after(due)?;
        }
        Ok(())
    }
}

fn history(db: &Connection, id: &str, limit: i64, offset: i64) -> Result<Vec<Value>> {
    let mut statement = db.prepare_cached(
        "SELECT run_id, status, revision, first_due, latest_due, count, actual, zone, manual
         FROM calendar_history WHERE schedule_id = ?1 ORDER BY rowid DESC LIMIT ?2 OFFSET ?3",
    )?;
    let rows = statement.query_map(params![id, limit, offset], |row| {
        let latest_due: i64 = row.get(4)?;
        let actual: i64 = row.get(6)?;
        Ok(json!({
            "run_id": row.get::<_, String>(0)?,
            "status": row.get::<_, String>(1)?,
            "revision": row.get::<_, i64>(2)?,
            "first_due": row.get::<_, i64>(3)?,
            "latest_due": latest_due,
            "count": row.get::<_, i64>(5)?,
            "actual": actual,
            "late_by": actual - latest_due,
            "zone": row.get::<_, String>(7)?,
            "manual": row.get::<_, bool>(8)?,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The service resolves the intended project, account and task before mutation.
pub fn command(db: &Connection, cmd: &str, args: Value, now: i64) -> Result<Value> {
    ensure!(args.is_object(), "Expected scheduled task details.");
    atomic(db, |db| {
        if cmd == "list" {
            let scope = |key: &str| -> Result<Option<&str>> {
                args.get(key)
                    .filter(|value| !value.is_null())
                    .map(|value| {
                        value
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .context("Choose a valid project or account.")
                    })
                    .transpose()
            };
            let mut statement = db.prepare_cached(
                "SELECT task FROM calendar_tasks WHERE (?1 IS NULL OR project = ?1)
                 AND (?2 IS NULL OR json_extract(task,'$.account') = ?2) ORDER BY rowid DESC",
            )?;
            let mut result = Vec::new();
            let rows = statement.query_map([scope("project")?, scope("account")?], |r| {
                r.get::<_, String>(0)
            })?;
            for row in rows {
                result.push(serde_json::from_str::<Task>(&row?)?.view(db)?);
            }
            return Ok(Value::Array(result));
        }
        let task = if cmd == "create" {
            Task::new(args, now)?
        } else {
            let mut task = Task::load(db, &args)?;
            match cmd {
                "history" => {
                    let limit = args["limit"].as_i64().unwrap_or(100).clamp(1, 1000);
                    let offset = args["offset"].as_i64().unwrap_or(0).max(0);
                    return Ok(Value::Array(history(db, &task.id, limit, offset)?));
                }
                "get" => return task.view(db),
                "delete" => {
                    task.check_revision(&args)?;
                    ensure!(
                        matches!(task.status, Status::Finished | Status::Cancelled)
                            && task.active_run.is_none(),
                        "Only past tasks with no active run can be deleted."
                    );
                    db.execute(
                        "DELETE FROM calendar_history WHERE schedule_id=?1",
                        [&task.id],
                    )?;
                    db.execute("DELETE FROM calendar_tasks WHERE id=?1", [&task.id])?;
                    return Ok(json!({"id":task.id}));
                }
                _ => task.change(cmd, args, now)?,
            }
            task
        };
        task.save(db)?;
        task.view(db)
    })
}

/// Earliest *future* timer after reconciliation. A pending entry is retried on
/// service events and local checks, never by polling a model.
pub fn next_due(db: &Connection) -> Result<Option<i64>> {
    Ok(db.query_row(
        "SELECT MIN(next_due) FROM calendar_tasks WHERE status = 'active'",
        [],
        |r| r.get(0),
    )?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Wake {
    pub id: String,
    pub at: i64,
    pub due: i64,
}

/// Compute the request. The wake helper separately confirms acceptance by macOS.
pub fn wake_plan(db: &Connection, now: i64) -> Result<Option<Wake>> {
    Ok(db
        .query_row(
            "SELECT id, next_due FROM calendar_tasks
         WHERE status = 'active' AND wake = 1 AND next_due > ?1 ORDER BY next_due, id LIMIT 1",
            [now],
            |row| {
                let due: i64 = row.get(1)?;
                Ok(Wake {
                    id: row.get(0)?,
                    at: if due - 60 > now { due - 60 } else { due },
                    due,
                })
            },
        )
        .optional()?)
}

impl Task {
    fn release_run(&mut self) {
        self.active_run = None;
        self.blocked = None;
        if self.status == Status::Active && self.next_due.is_none() && self.pending.is_none() {
            self.status = Status::Finished;
        }
    }

    fn refresh_run(
        &mut self,
        db: &Connection,
        status: &mut impl FnMut(&Connection, &str) -> Result<String>,
    ) -> Result<()> {
        let Some(run) = self.active_run.as_deref() else {
            return Ok(());
        };
        let latest = status(db, run)?;
        db.execute(
            "UPDATE calendar_history SET status = ?1 WHERE run_id = ?2 AND status <> ?1",
            params![latest, run],
        )?;
        // An unrecognized state, including an unresolved external effect, is not
        // permission to execute another copy.
        if matches!(latest.as_str(), "completed" | "failed" | "cancelled") {
            self.release_run();
        }
        Ok(())
    }

    fn enqueue(
        &mut self,
        db: &Connection,
        now: i64,
        launch: &mut impl FnMut(&Connection, &Value) -> Result<Option<String>>,
    ) -> Result<Option<String>> {
        self.collect_due(now)?;
        let Some(period) = self.pending else {
            return Ok(None);
        };
        if self.active_run.is_some() {
            self.blocked = Some("Waiting for the previous run to finish.".into());
            return Ok(None);
        }
        if now < period.latest_due {
            self.blocked = Some("The clock changed. Waiting for the scheduled time.".into());
            return Ok(None);
        }

        // Keep the pending period outside this savepoint for the next retry.
        db.execute_batch("SAVEPOINT calendar_launch")?;
        match self.launch(db, now, Some(period), launch) {
            Ok(run) => {
                db.execute_batch("RELEASE calendar_launch")?;
                Ok(Some(run))
            }
            Err(error) => {
                db.execute_batch("ROLLBACK TO calendar_launch; RELEASE calendar_launch")?;
                let reason = error
                    .downcast_ref::<Blocked>()
                    .map_or("Could not queue this task. Helix will retry.", |blocked| {
                        blocked.0
                    });
                self.blocked = Some(reason.into());
                Ok(None)
            }
        }
    }

    /// A manual run gets the same queue, ownership and history as a scheduled
    /// one. Only a real due period can consume an occurrence.
    fn launch(
        &mut self,
        db: &Connection,
        now: i64,
        due: Option<Period>,
        launch: &mut impl FnMut(&Connection, &Value) -> Result<Option<String>>,
    ) -> Result<String> {
        let period = due.unwrap_or(Period {
            first_due: now,
            latest_due: now,
            count: 1,
        });
        let mut job = serde_json::to_value(&self)?;
        job["manual"] = json!(due.is_none());
        for (key, value) in [
            ("first_due", period.first_due),
            ("latest_due", period.latest_due),
            ("count", period.count),
            ("actual", now),
            ("late_by", now - period.latest_due),
        ] {
            job[key] = value.into();
        }
        let run = launch(db, &job)?.context(Blocked("Waiting for the required account."))?;
        ensure!(!run.is_empty(), "A queued run needs an identifier.");
        db.execute(
            "INSERT INTO calendar_history(
                schedule_id, revision, first_due, latest_due, count, actual, zone, run_id, status, manual
            ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'ready',?9)",
            params![self.id, self.revision, period.first_due, period.latest_due,
                    period.count, now, self.config.rule.zone, run, due.is_none()],
        )?;
        self.active_run = Some(run.clone());
        if due.is_some() {
            self.consumed_through = Some(period.latest_due);
            self.pending = None;
        }
        self.blocked = None;
        Ok(run)
    }
}

/// Launch immediately without changing the next deadline, wake plan, or paused
/// state. If the timer is already due, one launch satisfies both requests.
pub fn run_now(
    db: &Connection,
    args: &Value,
    now: i64,
    mut launch: impl FnMut(&Connection, &Value) -> Result<Option<String>>,
) -> Result<String> {
    atomic(db, |db| {
        let mut task = Task::load(db, args)?;
        task.check_revision(args)?;
        ensure!(task.status != Status::Cancelled, "This task was cancelled.");
        ensure!(task.active_run.is_none(), "This task is already running.");
        if task.status == Status::Active {
            task.collect_due(now)?;
        }
        ensure!(
            task.pending.is_none_or(|period| period.latest_due <= now),
            "The clock changed. Wait for the scheduled time."
        );
        let started: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM calendar_history WHERE schedule_id=?1 AND actual=?2)",
            params![task.id, now],
            |row| row.get(0),
        )?;
        ensure!(!started, "This task just ran. Check its run history.");
        let run = task.launch(db, now, task.pending, &mut launch)?;
        task.save(db)?;
        Ok(run)
    })
}

/// Merge every eligible occurrence into a single period per task. Both closures
/// run inside the database transaction and must perform only local DB work.
/// `launch` verifies availability and enqueues a new run, returning its id, or
/// returns None to keep the period pending. Start the run only after commit.
pub fn reconcile(
    db: &Connection,
    now: i64,
    mut status: impl FnMut(&Connection, &str) -> Result<String>,
    mut launch: impl FnMut(&Connection, &Value) -> Result<Option<String>>,
) -> Result<Vec<String>> {
    atomic(db, |db| {
        let mut query = db.prepare_cached(
            "SELECT task FROM calendar_tasks WHERE active_run IS NOT NULL OR
             (status = 'active' AND (next_due <= ?1 OR pending IS NOT NULL))
             ORDER BY next_due, id",
        )?;
        // End the read before changing the indexed columns used to find work.
        let tasks = query
            .query_map([now], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut launched = Vec::new();
        for raw in tasks {
            let mut task: Task = serde_json::from_str(&raw)?;
            task.refresh_run(db, &mut status)?;
            if task.status == Status::Active
                && let Some(run) = task.enqueue(db, now, &mut launch)?
            {
                launched.push(run);
            }
            if serde_json::to_string(&task)? != raw {
                task.save(db)?;
            }
        }
        Ok(launched)
    })
}

/// Is this still the active run of the enabled revision? Computation may finish
/// while later occurrences accumulate behind it.
pub fn assigned(db: &Connection, run_id: &str) -> Result<bool> {
    owns_task(db, run_id, None)
}

/// Check the scheduled root run again before accepting an Ask reply or effect.
/// A newer period revokes that authority even if the timer is still in transit.
/// Missing and ordinary runs fail both checks.
pub fn current(db: &Connection, run_id: &str, now: i64) -> Result<bool> {
    owns_task(db, run_id, Some(now))
}

fn owns_task(db: &Connection, run_id: &str, effect_at: Option<i64>) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM calendar_history h JOIN calendar_tasks t ON t.id = h.schedule_id
            WHERE h.run_id = ?1 AND t.active_run = h.run_id
                AND (t.status = 'active' OR (h.manual = 1 AND t.status IN ('paused','finished')))
                AND t.revision = h.revision AND (
                    ?2 IS NULL OR (t.pending IS NULL AND (t.next_due IS NULL OR t.next_due > ?2))
                )
         )",
        params![run_id, effect_at],
        |r| r.get(0),
    )?)
}

/// Call when deleting a chat, after the service verifies that its runs stopped.
/// Removing the history link never reopens the consumed period.
pub fn delete_run(db: &Connection, run_id: &str) -> Result<()> {
    atomic(db, |db| {
        let active = db
            .query_row(
                "SELECT task FROM calendar_tasks WHERE active_run = ?1",
                [run_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if let Some(raw) = active {
            let mut task: Task = serde_json::from_str(&raw)?;
            task.release_run();
            task.save(db)?;
        }
        db.execute("DELETE FROM calendar_history WHERE run_id = ?1", [run_id])?;
        Ok(())
    })
}

/// Erase schedule text, account links and history with the project.
pub fn delete_project(db: &Connection, project: &str) -> Result<()> {
    atomic(db, |db| {
        db.execute(
            "DELETE FROM calendar_history WHERE schedule_id IN
             (SELECT id FROM calendar_tasks WHERE project = ?1)",
            [project],
        )?;
        db.execute("DELETE FROM calendar_tasks WHERE project = ?1", [project])?;
        Ok(())
    })
}
