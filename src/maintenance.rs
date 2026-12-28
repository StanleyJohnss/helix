//! Retire only names allocated by Helix. A project path or a run's cwd is
//! never itself a deletion target.
use crate::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

#[derive(Default)]
pub struct Retired {
    targets: Vec<(&'static str, String, String)>,
    leases: Vec<tokio::sync::OwnedMutexGuard<()>>,
}

fn canonical_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id)
}

impl Retired {
    fn add(&mut self, category: &'static str, id: &str) {
        if canonical_id(id) {
            self.targets.push((category, id.to_owned(), id.to_owned()));
        }
    }

    fn schedule(&mut self, id: &str) {
        self.add("schedules", id);
    }

    /// Take local folder leases in the same order as schedule preparation.
    /// Project deletion already holds the project lease. Never await a lease
    /// under SQLite or drop it before detaching the retired directories.
    pub async fn reserve(app: &App, id: &str, project: bool) -> Result<Self> {
        let mut plan = Self::default();
        plan.capture(&app.db.lock(), id, project)?;
        for (category, key, _) in &plan.targets {
            if *category != "projects" {
                plan.leases
                    .push(copies::lease(&format!("{category}:{key}")).await);
            }
        }
        Ok(plan)
    }

    pub fn validate(&self, db: &Connection, id: &str, project: bool) -> Result<()> {
        let mut current = Self::default();
        current.capture(db, id, project)?;
        ensure!(
            current.targets == self.targets,
            "Project or chat folders changed. Try again."
        );
        Ok(())
    }

    fn capture(&mut self, db: &Connection, id: &str, project: bool) -> Result<()> {
        if project && find(db, "SELECT id FROM projects WHERE id=?", [id])?.is_some() {
            self.add("projects", id);
            for path in folders::paths(db, id)? {
                self.targets
                    .push(("projects", folders::key(id, s(&path)), id.to_owned()));
            }
            for task in rows(
                db,
                "SELECT json_quote(id) FROM calendar_tasks WHERE project=?",
                [id],
            )? {
                self.schedule(s(&task));
            }
        }
        let column = if project { "project" } else { "id" };
        for thread in rows(
            db,
            &format!("SELECT json_quote(id) FROM threads WHERE {column}=?"),
            [id],
        )? {
            let thread = s(&thread);
            self.add("chats", thread);
            if let Some(task) = find(
                db,
                "SELECT json_extract(e.data,'$.schedule') FROM runs r JOIN events e ON e.run=r.id WHERE r.thread=? AND r.scheduled AND r.parent IS NULL AND e.kind='status' AND json_type(e.data,'$.schedule')='text' LIMIT 1",
                [thread],
            )? {
                self.schedule(&task);
            }
        }
        self.targets.sort_unstable();
        self.targets.dedup();
        Ok(())
    }

    pub async fn clean(self, app: &App) {
        if self.targets.is_empty() {
            return;
        }
        let app = app.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _leases = self.leases;
            for (category, key, owner) in self.targets {
                let parent = app.root.join(category).join(key);
                for leaf in if category == "projects" {
                    &["base", "workspace"][..]
                } else {
                    &["workspace"][..]
                } {
                    if let Err(error) = retire(&app, category, &owner, &parent, leaf) {
                        app.diagnostics.error("workspace.retire", &error);
                    }
                }
            }
        })
        .await;
    }
}

fn direct_dir(parent: &Path, child: &Path) -> bool {
    child.parent() == Some(parent)
        && child.symlink_metadata().is_ok_and(|m| {
            m.is_dir()
                && parent
                    .symlink_metadata()
                    .is_ok_and(|p| p.is_dir() && p.dev() == m.dev())
        })
}

fn directory(path: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)?)
}

fn clear(dir: &fs::File, path: &Path) -> Result<()> {
    let original = dir.metadata()?;
    let verify = || -> Result<()> {
        let current = directory(path)?.metadata()?;
        ensure!(
            current.dev() == original.dev() && current.ino() == original.ino(),
            "Managed directory changed"
        );
        Ok(())
    };
    verify()?;
    scratch::clear_directory(dir)?;
    verify()?;
    Ok(fs::remove_dir(path)?)
}

pub fn clear_cache(root: &Path, path: &Path) -> Result<()> {
    let file = directory(path)?;
    ensure!(
        file.metadata()?.dev() == root.metadata()?.dev(),
        "Cache volume changed"
    );
    clear(&file, path)
}

fn retire(app: &Service, category: &str, owner: &str, parent: &Path, leaf: &str) -> Result<()> {
    let base = app.root.join(category);
    let target = parent.join(leaf);
    let trash = app.root.join(format!(".retired-{}", uuid()));
    let dir;
    {
        // The matching lease excludes a new workspace at this UUID.
        let db = app.db.lock();
        let retained = match category {
            "chats" => "SELECT id FROM threads WHERE id=?",
            "projects" => "SELECT id FROM projects WHERE id=?",
            _ => {
                "SELECT id FROM calendar_tasks WHERE id=?1 UNION ALL SELECT e.run FROM events e WHERE e.kind='status' AND json_extract(e.data,'$.schedule')=?1 LIMIT 1"
            }
        };
        let referenced = find(&db, retained, [owner])?.is_some();
        drop(db);
        if referenced
            || !direct_dir(&app.root, &base)
            || !direct_dir(&base, parent)
            || !direct_dir(parent, &target)
        {
            return Ok(());
        }
        dir = directory(&target)?;
        fs::rename(&target, &trash)?;
    }
    clear(&dir, &trash)?;
    Ok(())
}

const DAY: i64 = 86400;

pub fn daily(app: &App) -> Result<()> {
    let day = now() / DAY;
    // A second writer can invalidate a deferred service transaction between
    // its first read and write (SQLITE_BUSY_SNAPSHOT). Use the same writer.
    let db = app.db.lock();
    let last: i64 = db.query_row("SELECT day FROM disk_maintenance", [], |r| r.get(0))?;
    if last == day {
        return Ok(());
    }
    if db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))? != 2 {
        // Existing files need a one-time rebuild outside the update transaction.
        if db
            .prepare("SELECT 1 FROM runs WHERE status IN ('ready','running')")?
            .exists([])?
        {
            return Ok(());
        }
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM")?;
    }
    drop(db);
    documents::sweep(app);
    retire_update_markers(&app.root, now())?;
    for category in ["spool", "working-memory"] {
        let base = app.root.join(category);
        if !direct_dir(&app.root, &base) {
            continue;
        }
        for entry in fs::read_dir(&base)?.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.mtime() > now() - 30 * DAY {
                continue;
            }
            if category == "spool" && canonical_id(name) && meta.is_file() {
                // An interrupted command may still need its only transcript.
                if !app
                    .db
                    .lock()
                    .prepare(
                        "SELECT 1 FROM jobs WHERE id=?1 UNION ALL SELECT 1 FROM calls WHERE id=?1",
                    )?
                    .exists([name])?
                {
                    fs::remove_file(path)?;
                }
            } else if category == "working-memory"
                && name.starts_with(".tmp")
                && direct_dir(&base, &path)
            {
                let file = directory(&path)?;
                if file.try_lock().is_ok() {
                    clear(&file, &path)?;
                }
            }
        }
    }
    let db = app.db.lock();
    db.execute_batch("PRAGMA incremental_vacuum(2048); PRAGMA optimize")?;
    db.execute("UPDATE disk_maintenance SET day=?", [day])?;
    // An open reader can pin the WAL. Never wait on it holding the writer.
    db.busy_timeout(Duration::ZERO)?;
    let checkpoint = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    db.busy_timeout(Duration::from_secs(4))?;
    checkpoint?;
    Ok(())
}

// The installer waits up to 20 seconds for the two process IDs. A day
// leaves the current startup handshake alone, including after a rollback.
fn retire_update_markers(root: &Path, at: i64) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(build) = name.to_str().and_then(|s| s.strip_prefix("update-ready-")) else {
            continue;
        };
        if build.is_empty() || !build.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let path = entry.path();
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.mtime() > at - DAY || meta.len() > 22 {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if text.lines().count() == 2 && text.lines().all(|line| line.parse::<u32>().is_ok()) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[test]
fn only_expired_update_receipts_are_retired() -> Result<()> {
    let root = tempfile::tempdir()?;
    for name in ["update-ready-42", "update-ready-notes", "update-ready-43"] {
        fs::write(
            root.path().join(name),
            if name.ends_with("43") {
                "Notes"
            } else {
                "87\n32\n"
            },
        )?;
    }
    let marker = root.path().join("update-ready-42");
    let written = marker.metadata()?.mtime();
    retire_update_markers(root.path(), written)?;
    assert!(marker.exists());
    retire_update_markers(root.path(), written + DAY)?;
    assert!(!marker.exists());
    assert_eq!(fs::read_dir(root.path())?.count(), 2);
    Ok(())
}
