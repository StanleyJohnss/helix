//! Project working copies: tasks in a project folder outside Helix storage
//! run in a clone. The owner reviews the changes and applies them.

use crate::*;
use helix_worker::copy::{self, Layout};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// One lock per project serializes creating, refreshing, applying and
/// discarding its copy. Take the database lock first when both are needed.
fn project_lock(id: &str) -> Arc<Mutex<()>> {
    static LOCKS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>> =
        std::sync::LazyLock::new(Mutex::default);
    LOCKS.lock().entry(id.to_owned()).or_default().clone()
}

fn project_dir(app: &Service, id: &str) -> PathBuf {
    app.root.join("projects").join(id)
}

fn layout(app: &Service, id: &str, original: &Path) -> Layout {
    let dir = project_dir(app, id);
    Layout {
        original: original.to_owned(),
        base: dir.join("base"),
        work: dir.join("workspace"),
    }
}

/// The owner chose to let tasks work in the original folder.
pub fn trusted(app: &Service, id: &str) -> bool {
    project_dir(app, id).join("trusted").is_file()
}

/// Folders inside Helix storage are already private to Helix.
fn uses_copy(app: &Service, id: &str, path: &Path) -> bool {
    !path.starts_with(&app.root) && !trusted(app, id)
}

fn active(db: &Connection, id: &str) -> Result<bool> {
    Ok(find(
        db,
        "SELECT r.id FROM runs r JOIN threads t ON t.id=r.thread WHERE t.project=? AND r.status NOT IN ('completed','cancelled','failed') LIMIT 1",
        [id],
    )?
    .is_some())
}

/// The folder a new run in this project works in. Creates the copy on first
/// use. When it holds no changes and no other task uses it, files the owner
/// changed in the original are brought in; the copy's Git history stays.
pub fn cwd(app: &Service, db: &Connection, id: &str, path: &Path) -> Result<PathBuf> {
    if !uses_copy(app, id, path) {
        return Ok(path.to_owned());
    }
    let layout = layout(app, id, path);
    let lock = project_lock(id);
    let _guard = lock.lock();
    if !layout.work.exists() {
        copy::create(&layout).context("Cannot create the project's working copy")?;
    } else if !active(db, id)? {
        // A copy too large to compare is used as it is.
        if copy::changes(&layout).is_ok_and(|(files, _)| files.is_empty())
            && let Err(error) = copy::refresh(&layout)
        {
            eprintln!("Unable to refresh a working copy: {error:#}");
        }
    }
    // A task of an older version could put a link here.
    ensure!(
        layout.work.symlink_metadata()?.is_dir(),
        "The project's working copy was replaced. Discard its changes to start again"
    );
    Ok(layout.work.canonicalize()?)
}

/// The unmodified starting state of the working copy at `cwd`.
pub fn base(app: &Service, cwd: &Path) -> Option<PathBuf> {
    let dir = cwd.parent()?;
    let base = dir.join("base");
    (cwd.ends_with("workspace")
        && dir.parent() == Some(&app.root.join("projects"))
        && base.is_dir())
    .then_some(base)
}

/// Snapshot fields for one project row.
pub fn describe(app: &Service, project: &mut Value) {
    let id = s(&project["id"]).to_owned();
    let path = PathBuf::from(s(&project["path"]));
    project["trusted"] = json!(trusted(app, &id));
    project["copy"] = json!(uses_copy(app, &id, &path));
}

fn original(db: &Connection, id: &str) -> Result<PathBuf> {
    find(db, "SELECT path FROM projects WHERE id=?", [id])?
        .map(PathBuf::from)
        .context("Unknown project")
}

/// Stop servers before replacing their working folder. Recheck the project
/// after each await so a new task can never lose its working copy.
async fn retire_copy(app: &Service, id: &str, layout: &Layout, discard: bool) -> Result<()> {
    loop {
        let pending = {
            let db = app.db.lock();
            ensure!(original(&db, id)? == layout.original, "Project changed");
            if active(&db, id)? {
                ensure!(
                    !discard,
                    "Stop the tasks in this project before discarding its changes"
                );
                return Ok(());
            }
            if !discard && !trusted(app, id) {
                return Ok(());
            }
            let pending = app.extensions.lock().drain_project(&layout.work);
            let Some(pending) = pending else {
                // Hold the project lock before releasing the database so no
                // task can start in the copy while it is replaced.
                let lock = project_lock(id);
                let _guard = lock.lock();
                drop(db);
                if discard {
                    copy::reset(layout)?;
                } else if copy::changes(layout).is_ok_and(|(files, _)| files.is_empty()) {
                    // A copy without changes would only go stale.
                    let _ = fs::remove_dir_all(&layout.work);
                    let _ = fs::remove_dir_all(&layout.base);
                }
                return Ok(());
            };
            pending
        };
        pending.await;
    }
}

pub async fn command(app: &App, cmd: &str, a: &Value) -> Result<Value> {
    let id = required(a, "project")?.to_owned();
    let path = original(&app.db.lock(), &id)?;
    ensure!(
        !path.starts_with(&app.root),
        "This project lives in Helix storage and has no working copy"
    );
    let layout = layout(app, &id, &path);
    let has_copy = layout.work.exists();
    let result = match cmd {
        "project.changes" => {
            let (files, truncated) = if has_copy {
                let layout = layout.clone();
                tokio::task::spawn_blocking(move || copy::changes(&layout)).await??
            } else {
                (vec![], false)
            };
            let files: Vec<Value> = files
                .into_iter()
                .map(|c| {
                    json!({"path":c.path,"status":c.status,"conflict":c.conflict,
                           "runs_code":c.runs_code,"applicable":c.applicable,
                           "diff":c.diff,"note":c.note,"digest":c.digest})
                })
                .collect();
            json!({"project":id,"copy":uses_copy(app, &id, &path),"trusted":trusted(app, &id),
                   "original":path,"files":files,"truncated":truncated})
        }
        "project.apply" => {
            ensure!(has_copy, "This project has no working copy");
            let files = a["files"]
                .as_array()
                .context("Expected files")?
                .iter()
                .map(|f| {
                    Ok((
                        required(f, "path")?.to_owned(),
                        required(f, "digest")?.to_owned(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            ensure!(files.len() <= 5000, "Too many files");
            let lock = project_lock(&id);
            let done = tokio::task::spawn_blocking(move || {
                let _guard = lock.lock();
                copy::apply(&layout, &files)
            })
            .await??;
            let skipped: Vec<Value> = done
                .skipped
                .into_iter()
                .map(|(path, reason)| json!({"path":path,"reason":reason}))
                .collect();
            json!({"applied":done.applied,"skipped":skipped})
        }
        "project.discard" => {
            retire_copy(app, &id, &layout, true).await?;
            json!({})
        }
        "project.trust" => {
            let on = a["trusted"]
                .as_bool()
                .context("Expected trusted as a boolean")?;
            let marker = project_dir(app, &id).join("trusted");
            if on {
                fs::create_dir_all(project_dir(app, &id))?;
                fs::write(&marker, b"")?;
                if has_copy {
                    retire_copy(app, &id, &layout, false).await?;
                }
            } else if marker.exists() {
                fs::remove_file(&marker)?;
            }
            // The marker is already changed, so a task that starts now gets
            // the right folder. Without trust, stop tasks in the original.
            let mut cancel = vec![];
            app.transaction(|db| {
                approvals::revoke_project(db, &id)?;
                if !on {
                    for run in rows(
                        db,
                        "SELECT json_quote(r.id) FROM runs r JOIN threads t ON t.id=r.thread
                         WHERE t.project=?1 AND r.parent IS NULL AND r.cwd=?2
                           AND r.status IN ('ready','running','waiting','paused')",
                        params![id, path.to_str()],
                    )? {
                        commands::cancel_tree(db, s(&run), &mut cancel)?;
                    }
                }
                Ok(())
            })?;
            for run in cancel {
                app.cancel_tasks(&run);
            }
            if !on {
                let closing = app.extensions.lock().release_project(&layout.original);
                closing.await;
            }
            json!({"trusted":on})
        }
        _ => bail!("Unknown project command"),
    };
    app.changed();
    Ok(result)
}
