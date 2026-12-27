//! Schedules that start on new mail or a folder change. An older Helix knows
//! nothing about these tables. It reads the task itself as a one-time schedule
//! whose moment has passed and has no next run, so it never starts it.
use crate::{Task, rule::Rule};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use uuid::Uuid;

/// Everything a run is told about its arrivals. The rest is only counted.
const MAX_ITEMS: usize = 50;
const MAX_ITEM_BYTES: usize = 16 * 1024;

pub(crate) const LIMIT_REACHED: &str =
    "Daily run limit reached. New arrivals wait until the next day.";

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS calendar_triggers(
            schedule_id TEXT PRIMARY KEY REFERENCES calendar_tasks(id) ON DELETE CASCADE,
            watch TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS calendar_trigger_files(
            schedule_id TEXT NOT NULL REFERENCES calendar_triggers(schedule_id) ON DELETE CASCADE,
            path TEXT NOT NULL,
            size INTEGER NOT NULL,
            modified INTEGER NOT NULL,
            inode INTEGER NOT NULL,
            PRIMARY KEY(schedule_id,path)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS calendar_trigger_runs(
            run_id TEXT PRIMARY KEY REFERENCES calendar_history(run_id) ON DELETE CASCADE,
            type TEXT NOT NULL
        );",
    )?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Source {
    Mail { query: String },
    Folder { path: String },
}

impl Source {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Mail { .. } => "mail",
            Self::Folder { .. } => "folder",
        }
    }
}

fn default_limit() -> u32 {
    20
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Spec {
    #[serde(flatten)]
    pub source: Source,
    #[serde(default = "default_limit")]
    pub daily_limit: u32,
}

impl Spec {
    /// The trigger named in a command. Absent and null both mean a time.
    pub fn requested(args: &Value) -> Result<Option<Self>> {
        args.get("trigger")
            .filter(|value| !value.is_null())
            .map(Self::parse)
            .transpose()
    }

    fn parse(value: &Value) -> Result<Self> {
        let mut spec: Self = serde_json::from_value(value.clone())
            .context("Choose new mail with a Gmail search or a folder to watch.")?;
        match &mut spec.source {
            Source::Mail { query } => {
                *query = query.trim().to_owned();
                ensure!(
                    !query.is_empty() && query.chars().count() <= 500,
                    "Enter a Gmail search of up to 500 characters."
                );
            }
            Source::Folder { path } => {
                ensure!(path.starts_with('/'), "Choose a folder to watch.");
            }
        }
        ensure!(
            (1..=200).contains(&spec.daily_limit),
            "Choose a daily limit between 1 and 200 runs."
        );
        Ok(spec)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Arrivals {
    first: i64,
    count: i64,
    items: Vec<Value>,
}

impl Arrivals {
    /// Several changes to one file before a run starts are one arrival.
    fn add(&mut self, found: &Found) -> Result<()> {
        ensure!(self.count >= 0, "Invalid number of waiting arrivals.");
        self.count = self
            .count
            .checked_add(found.count)
            .context("The number of waiting arrivals is out of range.")?;
        let mut bytes: usize = self.items.iter().map(|item| item.to_string().len()).sum();
        for item in &found.items {
            if let Some(path) = item["path"].as_str()
                && let Some(known) = self.items.iter_mut().find(|known| known["path"] == path)
            {
                self.count -= 1;
                if item["change"] != "changed" {
                    *known = item.clone();
                }
                continue;
            }
            let size = item.to_string().len();
            if self.items.len() < MAX_ITEMS && bytes + size <= MAX_ITEM_BYTES {
                bytes += size;
                self.items.push(item.clone());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Watch {
    pub spec: Spec,
    /// The spent one-time rule stored with the task. If an older Helix saved
    /// another time there, that choice replaces the trigger.
    pub rule: Rule,
    /// Identifies one period of watching. A result of a check started before
    /// the owner paused or changed the trigger no longer matches.
    arm: String,
    cursor: Option<Value>,
    day: String,
    used: u32,
    arrivals: Option<Arrivals>,
    problem: Option<String>,
}

impl Watch {
    pub fn new(spec: Spec, rule: Rule) -> Self {
        Self {
            spec,
            rule,
            arm: Uuid::new_v4().to_string(),
            cursor: None,
            day: String::new(),
            used: 0,
            arrivals: None,
            problem: None,
        }
    }

    /// Ignore a trigger once the task has a time of its own.
    pub fn load(db: &Connection, task: &Task) -> Result<Option<Self>> {
        let raw: Option<String> = db
            .query_row(
                "SELECT watch FROM calendar_triggers WHERE schedule_id=?1",
                [&task.id],
                |row| row.get(0),
            )
            .optional()?;
        let watch: Option<Self> = raw.map(|raw| serde_json::from_str(&raw)).transpose()?;
        Ok(watch.filter(|watch| {
            watch.rule == task.config.rule && task.next_due.is_none() && task.pending.is_none()
        }))
    }

    pub fn save(&self, db: &Connection, id: &str) -> Result<()> {
        db.execute(
            "INSERT INTO calendar_triggers(schedule_id,watch) VALUES(?1,?2)
             ON CONFLICT(schedule_id) DO UPDATE SET watch=excluded.watch WHERE watch<>excluded.watch",
            params![id, serde_json::to_string(self)?],
        )?;
        if self.cursor.is_none() {
            db.execute(
                "DELETE FROM calendar_trigger_files WHERE schedule_id=?1",
                [id],
            )?;
        }
        Ok(())
    }

    /// Forget the position and anything not yet handed to a run. The next
    /// check starts from what exists at that moment.
    pub fn rearm(&mut self) {
        self.arm = Uuid::new_v4().to_string();
        self.cursor = None;
        self.arrivals = None;
        self.problem = None;
    }

    pub fn inherit(&mut self, old: &Self) {
        self.day.clone_from(&old.day);
        self.used = old.used;
    }

    pub fn waiting(&self) -> bool {
        self.arrivals.is_some()
    }

    /// The first detection and the number of arrivals for run history.
    pub fn span(&self) -> Option<(i64, i64)> {
        self.arrivals.as_ref().map(|a| (a.first, a.count.max(1)))
    }

    /// What the run gets besides its usual prompt.
    pub fn arrived(&self) -> Result<Option<Value>> {
        let Some(arrivals) = &self.arrivals else {
            return Ok(None);
        };
        let mut value = serde_json::to_value(&self.spec.source)?;
        value["count"] = json!(arrivals.count);
        value["items"] = json!(arrivals.items);
        Ok(Some(value))
    }

    /// The day the count belongs to and its runs so far. A slightly older time,
    /// such as one read just before midnight, stays on the day already begun.
    /// A clock that was wrong by more than a day starts over.
    fn today(&self, now: i64) -> Result<(String, u32)> {
        let day = self.rule.day(now)?;
        let ahead = self.day > day && self.day <= self.rule.day(now + 26 * 3600)?;
        Ok(if ahead || self.day == day {
            (self.day.clone(), self.used)
        } else {
            (day, 0)
        })
    }

    /// Whether an automatic run is left today in the task's time zone.
    pub fn allowed(&mut self, now: i64) -> Result<bool> {
        (self.day, self.used) = self.today(now)?;
        Ok(self.used < self.spec.daily_limit)
    }

    pub fn consume(&mut self, automatic: bool) {
        self.arrivals = None;
        if automatic {
            self.used += 1;
        }
    }

    pub fn view(&self, view: &mut Value, now: i64) -> Result<()> {
        let mut trigger = serde_json::to_value(&self.spec)?;
        trigger["used_today"] = json!(self.today(now)?.1);
        trigger["watching"] = json!(self.cursor.is_some());
        trigger["waiting"] = json!(self.arrivals.as_ref().map_or(0, |a| a.count));
        view["trigger"] = trigger;
        if view["blocked"].is_null() && view["status"] == "active" {
            view["blocked"] = json!(self.problem);
        }
        Ok(())
    }
}

/// The size and times that tell one version of a file from another. The inode
/// only pairs a removed name with an added one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub size: i64,
    pub modified: i64,
    pub inode: i64,
}

/// One active trigger, as the service must check it.
#[derive(Debug, Clone)]
pub struct Watched {
    pub id: String,
    pub source: Source,
    pub gmail: Option<String>,
    pub cursor: Option<Value>,
    pub problem: Option<String>,
    arm: String,
}

impl Watched {
    /// Changes whenever the trigger starts over with a new position.
    pub fn key(&self) -> &str {
        &self.arm
    }
}

/// The result of one check. `files` holds changed fingerprints, or None for a
/// file that is gone.
#[derive(Debug, Default)]
pub struct Found {
    pub cursor: Value,
    pub count: i64,
    pub items: Vec<Value>,
    pub files: Vec<(String, Option<Stamp>)>,
}

/// Active triggers in the order they were created.
pub fn watched(db: &Connection) -> Result<Vec<Watched>> {
    let tasks = db
        .prepare_cached(
            "SELECT t.id,t.task FROM calendar_triggers w JOIN calendar_tasks t ON t.id=w.schedule_id
             WHERE t.status='active' ORDER BY t.rowid",
        )?
        .query_map([], crate::stored_task)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut result = vec![];
    for (id, raw) in tasks {
        let task = Task::decode(&id, &raw)?;
        if let Some(watch) = Watch::load(db, &task)? {
            result.push(Watched {
                id: task.id,
                source: watch.spec.source,
                gmail: task.config.gmail,
                cursor: watch.cursor,
                problem: watch.problem,
                arm: watch.arm,
            });
        }
    }
    Ok(result)
}

/// Fingerprints from the last folder check.
pub fn files(db: &Connection, id: &str) -> Result<HashMap<String, Stamp>> {
    let mut statement = db.prepare_cached(
        "SELECT path,size,modified,inode FROM calendar_trigger_files WHERE schedule_id=?1",
    )?;
    let rows = statement.query_map([id], |row| {
        Ok((
            row.get(0)?,
            Stamp {
                size: row.get(1)?,
                modified: row.get(2)?,
                inode: row.get(3)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn current(db: &Connection, seen: &Watched) -> Result<Option<Watch>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT task FROM calendar_tasks WHERE id=?1 AND status='active'",
            [&seen.id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(None) };
    Ok(Watch::load(db, &Task::decode(&seen.id, &raw)?)?
        .filter(|watch| watch.arm == seen.arm && watch.cursor == seen.cursor))
}

/// Move the cursor and keep the arrivals for the next run. Call `reconcile` in
/// the same transaction to start it. Returns false if the trigger changed since
/// `watched`, in which case nothing is stored and the next check starts again.
pub fn observe(db: &Connection, seen: &Watched, found: &Found, now: i64) -> Result<bool> {
    crate::atomic(db, |db| {
        let Some(mut watch) = current(db, seen)? else {
            return Ok(false);
        };
        watch.cursor = Some(found.cursor.clone());
        watch.problem = None;
        if found.count > 0 {
            watch
                .arrivals
                .get_or_insert(Arrivals {
                    first: now,
                    count: 0,
                    items: vec![],
                })
                .add(found)?;
        }
        watch.save(db, &seen.id)?;
        let mut put = db.prepare_cached(
            "INSERT OR REPLACE INTO calendar_trigger_files VALUES(?1,?2,?3,?4,?5)",
        )?;
        let mut remove = db.prepare_cached(
            "DELETE FROM calendar_trigger_files WHERE schedule_id=?1 AND path=?2",
        )?;
        for (path, stamp) in &found.files {
            match stamp {
                Some(stamp) => put.execute(params![
                    seen.id,
                    path,
                    stamp.size,
                    stamp.modified,
                    stamp.inode
                ])?,
                None => remove.execute(params![seen.id, path])?,
            };
        }
        Ok(true)
    })
}

/// Show why a trigger cannot be checked, or clear the notice. The cursor stays.
pub fn trouble(db: &Connection, seen: &Watched, problem: Option<&'static str>) -> Result<()> {
    crate::atomic(db, |db| {
        if let Some(mut watch) = current(db, seen)? {
            watch.problem = problem.map(str::to_owned);
            watch.save(db, &seen.id)?;
        }
        Ok(())
    })
}
