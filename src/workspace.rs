//! The service owns workspace history. A canonical project and all of its
//! forks share one private Git object store and one serialization point.
//! File walks, subprocesses and merges never hold the SQLite writer.
use crate::*;
use rusqlite::OptionalExtension;
use shadow::{Capture, Entry, Shadow};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    os::unix::ffi::OsStrExt,
    sync::Weak,
};

use tokio::sync::Mutex as ProjectGate;

mod apfs;
pub(crate) mod changes;
mod edits;
mod forks;
mod merge;
mod retention;
mod rewind;
mod shadow;
mod snapshots;

pub use edits::Observation;
pub use forks::{Selection, publish};
pub use retention::collect;
pub use rewind::{differences, revert};

#[cfg(test)]
#[path = "../benches/hot_paths/service.rs"]
mod benchmarks;
#[cfg(test)]
mod tests;

pub(super) const BUILD_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "venv",
    ".build",
    "DerivedData",
    "__pycache__",
];

#[derive(Default)]
pub struct Workspaces {
    projects: Mutex<HashMap<String, Weak<ProjectGate<()>>>>,
}

impl Workspaces {
    pub(crate) fn gate(&self, project: &str) -> Arc<ProjectGate<()>> {
        let mut projects = self.projects.lock();
        if let Some(gate) = projects.get(project).and_then(Weak::upgrade) {
            return gate;
        }
        projects.retain(|_, gate| gate.strong_count() > 0);
        let gate = Arc::new(ProjectGate::new(()));
        projects.insert(project.to_owned(), Arc::downgrade(&gate));
        gate
    }
}

fn check_root(path: &Path) -> Result<()> {
    let home = std::env::home_dir().context("Unknown home directory")?;
    let home = home.canonicalize().unwrap_or(home);
    ensure!(
        path != Path::new("/") && !home.starts_with(path),
        "Snapshots and forks are disabled for $HOME and /"
    );
    Ok(())
}

fn project(db: &Connection, r: &Run) -> Result<String> {
    Ok(
        db.query_row("SELECT cwd FROM runs WHERE id=?", [&r.root_run], |row| {
            row.get(0)
        })?,
    )
}

fn repository(app: &Service, project: &str) -> PathBuf {
    app.root
        .join("workspaces")
        .join(format!("{}.git", digest(project)))
}

struct Workspace<'a> {
    app: &'a App,
    run: &'a Run,
    project: &'a str,
    git: Shadow,
    cancel: &'a CancellationToken,
    /// Set for an owner action on runs that already ended.
    detached: bool,
}

impl Workspace<'_> {
    fn current(&self) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "Cancelled");
        if self.detached {
            return Ok(());
        }
        self.run.check_effect(&self.app.db.lock())
    }

    fn main(&self) -> &Path {
        Path::new(self.project)
    }

    fn action(&self, a: &Value) -> Result<Value> {
        self.current()?;
        self.baseline()?;
        let action = required(a, "action")?;
        match (s(&a["op"]), action) {
            ("snapshot", "create") => self.create_snapshot(a),
            ("snapshot", "list") => self.snapshots(a),
            ("snapshot", "pin" | "metadata") => self.update_snapshot(a),
            ("snapshot", "diff") if a["from"].is_string() || a["to"].is_string() => {
                let from = self.snapshot(required(a, "from")?)?;
                let to = self.snapshot(required(a, "to")?)?;
                self.diff(&from.tree, &to.tree, a)
            }
            ("snapshot" | "fork", "diff") => self.fork_diff(a),
            ("snapshot", "restore") => {
                let id = required(a, "id")?;
                match optional(a, "mode")?.unwrap_or("project") {
                    "fork" => self.create_fork(Some(id), None, true, |_, receipt, _| Ok(receipt)),
                    "project" => self.restore(id, a),
                    _ => bail!("Use mode project or fork"),
                }
            }
            ("fork", "create") => {
                self.create_fork(optional(a, "from")?, None, false, |_, receipt, _| {
                    Ok(receipt)
                })
            }
            ("fork", "list") => self.forks(),
            ("fork", "apply") => self.apply(a),
            ("fork", "discard") => self.discard(required(a, "fork")?),
            _ => bail!("Unknown workspace action. See help for workspace."),
        }
    }

    fn diff(&self, from: &str, to: &str, a: &Value) -> Result<Value> {
        let patch = match optional(a, "format")?.unwrap_or("summary") {
            "summary" => false,
            "patch" => true,
            _ => bail!("Use format summary or patch"),
        };
        self.git.diff(Some(from), to, &files(a)?, patch)
    }
}

fn optional<'a>(a: &'a Value, key: &str) -> Result<Option<&'a str>> {
    if a[key].is_null() {
        Ok(None)
    } else {
        Ok(Some(required(a, key)?))
    }
}

fn files(a: &Value) -> Result<Vec<String>> {
    if a["files"].is_null() {
        return Ok(vec![]);
    }
    let list = a["files"]
        .as_array()
        .filter(|v| !v.is_empty())
        .context("Use a nonempty array of relative file names or omit files")?;
    list.iter()
        .map(|v| {
            let name = v.as_str().context("Expected a relative file name")?;
            merge::validate(Path::new(name))?;
            Ok(name.to_owned())
        })
        .collect()
}

async fn serialized<T: Send + 'static>(
    app: &App,
    run: &Run,
    cancel: &CancellationToken,
    operation: impl FnOnce(&Workspace<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    // Do not consume a blocking thread while another scan or merge is active.
    let project = project(&app.db.lock(), run)?;
    let gate = app.workspaces.gate(&project);
    let guard = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("Cancelled"),
        guard = gate.lock_owned() => guard,
    };
    let (app, run, cancel) = (app.clone(), run.clone(), cancel.clone());
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let _activity = app.updates.activity()?;
        ensure!(!cancel.is_cancelled(), "Cancelled");
        let path = Path::new(&project);
        git::worktree::verify_run(&app.db.lock(), &run)?;
        check_root(path)?;
        ensure!(
            helix_worker::project_root(path, &app.root)? == path,
            "Project folder changed"
        );
        let git = Shadow::open(&repository(&app, &project))?;
        operation(&Workspace {
            app: &app,
            run: &run,
            project: &project,
            git,
            cancel: &cancel,
            detached: false,
        })
    })
    .await?
}

pub async fn execute(app: &App, r: &Run, args: Value, cancel: &CancellationToken) -> Result<Value> {
    serialized(app, r, cancel, move |ws| ws.action(&args)).await
}

pub async fn agent_fork(
    app: &App,
    r: &Run,
    child: &str,
    config: &Value,
    cancel: &CancellationToken,
    publish: impl FnOnce(&Connection, Value, usize) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    let from = optional(config, "from")?.map(str::to_owned);
    let child = child.to_owned();
    serialized(app, r, cancel, move |ws| {
        ws.current()?;
        ws.baseline()?;
        ws.create_fork(
            from.as_deref(),
            Some(&child),
            false,
            |db, receipt, limit| publish(db, receipt, limit.context("Missing agent limit")?),
        )
    })
    .await
}

pub async fn baseline(app: &App, r: &Run, cancel: &CancellationToken) -> Result<()> {
    if baseline_id(&app.db.lock(), &r.id)?.is_some() {
        return Ok(());
    }
    serialized(app, r, cancel, |ws| ws.baseline()).await
}

fn baseline_id(db: &Connection, run: &str) -> Result<Option<String>> {
    find(
        db,
        "SELECT id FROM workspace_snapshots WHERE run=? AND kind='baseline'",
        [run],
    )
}
