//! Project working copies: tasks in a project folder outside Helix storage
//! run in a clone. The owner reviews the changes and applies them.

use crate::*;
use helix_worker::copy::{self, Layout};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Acquire before taking the database lock. A preparation holds the lease
/// until the new run is committed, including while its copies are on disk.
pub async fn lease(id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    type Gate = tokio::sync::Mutex<()>;
    static LOCKS: std::sync::LazyLock<Mutex<HashMap<String, std::sync::Weak<Gate>>>> =
        std::sync::LazyLock::new(Mutex::default);
    let gate = {
        let mut gates = LOCKS.lock();
        if let Some(gate) = gates.get(id).and_then(std::sync::Weak::upgrade) {
            gate
        } else {
            // The command IDs and deleted chat IDs are normally single-use.
            if gates.len() >= gates.capacity() {
                gates.retain(|_, gate| gate.strong_count() != 0);
            }
            let gate = Arc::new(Gate::default());
            gates.insert(id.to_owned(), Arc::downgrade(&gate));
            gate
        }
    };
    gate.lock_owned().await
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
fn uses_copy(app: &Service, path: &Path, trusted: bool) -> bool {
    !path.starts_with(&app.root) && !trusted
}

pub fn active(db: &Connection, id: &str) -> Result<bool> {
    Ok(find(
        db,
        "SELECT r.id FROM runs r JOIN threads t ON t.id=r.thread WHERE t.project=? AND r.status NOT IN ('completed','cancelled','failed') LIMIT 1",
        [id],
    )?
    .is_some())
}

#[cfg(test)]
pub fn cwd(app: &Service, db: &Connection, id: &str, path: &Path) -> Result<PathBuf> {
    folder_cwd(app, id, path, trusted(app, id), active(db, id)?)
}

/// The folder a new run in this project works in. Creates the copy on first
/// use. When it holds no changes and no other task uses it, files the owner
/// changed in the original are brought in; the copy's Git history stays.
pub fn folder_cwd(
    app: &Service,
    key: &str,
    path: &Path,
    trusted: bool,
    active: bool,
) -> Result<PathBuf> {
    if trusted || path.starts_with(&app.root) {
        return Ok(path.to_owned());
    }
    let layout = layout(app, key, path);
    match layout.work.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            copy::create(&layout).context("Cannot create the project's working copy")?;
        }
        // Any other failure must not replace a copy that may hold changes.
        Err(error) => return Err(error).context("Cannot open the project's working copy"),
        // A copy too large to compare is used as it is.
        Ok(meta) if meta.is_dir() && !active => {
            if copy::changes(&layout).is_ok_and(|(files, _)| files.is_empty())
                && let Err(error) = copy::refresh(&layout)
            {
                app.diagnostics.error("copy.refresh", &error);
            }
        }
        Ok(_) => {}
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
    let trusted = trusted(app, &id);
    project["trusted"] = json!(trusted);
    project["copy"] = json!(uses_copy(app, &path, trusted));
}

fn original(db: &Connection, id: &str) -> Result<PathBuf> {
    find(db, "SELECT path FROM projects WHERE id=?", [id])?
        .map(PathBuf::from)
        .context("Unknown project")
}

fn folder_layout(app: &Service, db: &Connection, id: &str, path: &Path) -> Result<Layout> {
    if path == original(db, id)? {
        return Ok(layout(app, id, path));
    }
    let path = path.to_str().context("Choose a UTF-8 path")?;
    ensure!(
        find(
            db,
            "SELECT path FROM project_folders WHERE project=? AND path=?",
            [id, path]
        )?
        .is_some(),
        "Project folder changed"
    );
    Ok(layout(app, &folders::key(id, path), Path::new(path)))
}

/// Stop servers before replacing their working folder. Recheck the project
/// after each await so a new task can never lose its working copy.
async fn retire_copy(app: &Service, id: &str, layout: &Layout, discard: bool) -> Result<()> {
    loop {
        let pending = {
            let retain = !discard && !trusted(app, id);
            let db = app.db.lock();
            folder_layout(app, &db, id, &layout.original)?;
            if active(&db, id)? {
                ensure!(
                    !discard,
                    "Stop the tasks in this project before discarding its changes"
                );
                return Ok(());
            }
            if retain {
                return Ok(());
            }
            let pending = app.extensions.lock().drain_project(&layout.work);
            let Some(pending) = pending else {
                drop(db);
                if discard {
                    copy::reset(layout)?;
                } else if copy::changes(layout).is_ok_and(|(files, _)| files.is_empty()) {
                    // A copy without changes would only go stale.
                    let _ = copy::remove(layout);
                }
                return Ok(());
            };
            pending
        };
        pending.await;
    }
}

/// Each file with the digest of the version the owner saw.
fn reviewed(a: &Value) -> Result<Vec<(String, String)>> {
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
    Ok(files)
}

fn skipped(list: Vec<(String, String)>) -> Vec<Value> {
    list.into_iter()
        .map(|(path, reason)| json!({"path":path,"reason":reason}))
        .collect()
}

pub async fn command(app: &App, cmd: &str, a: &Value) -> Result<Value> {
    if let Some(changes) = git::worktree::changes(app, cmd, a).await? {
        return Ok(changes);
    }
    let id = required(a, "project")?.to_owned();
    let _lease = lease(&id).await;
    let path = match a["folder"].as_str() {
        Some(path) => PathBuf::from(path),
        None => original(&app.db.lock(), &id)?,
    };
    ensure!(
        !path.starts_with(&app.root)
            || (cmd == "project.trust"
                && (trusted(app, &id) || !folders::paths(&app.db.lock(), &id)?.is_empty())),
        "This project lives in Helix storage and has no working copy"
    );
    let layout = folder_layout(app, &app.db.lock(), &id, &path)?;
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
            let trusted = trusted(app, &id);
            json!({"project":id,"copy":uses_copy(app, &path, trusted),"trusted":trusted,
                   "original":path,"workspace":has_copy.then_some(layout.work),"files":files,"truncated":truncated})
        }
        "project.apply" => {
            ensure!(has_copy, "This project has no working copy");
            let files = reviewed(a)?;
            let done = tokio::task::spawn_blocking(move || {
                let _lease = _lease;
                copy::apply(&layout, &files)
            })
            .await??;
            json!({"applied":done.applied,"skipped":skipped(done.skipped)})
        }
        "project.discard" if a["files"].is_array() => {
            ensure!(has_copy, "This project has no working copy");
            let files = reviewed(a)?;
            let (service, project) = (app.clone(), id.clone());
            let done = tokio::task::spawn_blocking(move || {
                let db = service.db.lock();
                ensure!(
                    !active(&db, &project)?,
                    "Stop the tasks in this project before discarding its changes"
                );
                let _lease = _lease;
                drop(db);
                copy::discard(&layout, &files)
            })
            .await??;
            json!({"discarded":done.applied,"skipped":skipped(done.skipped)})
        }
        "project.discard" => {
            retire_copy(app, &id, &layout, true).await?;
            json!({})
        }
        "project.trust" => {
            ensure!(a["folder"].is_null(), "Trust applies to the whole project");
            let mut layouts = vec![];
            if !path.starts_with(&app.root) {
                layouts.push(layout);
            }
            for folder in folders::paths(&app.db.lock(), &id)? {
                let path = s(&folder);
                layouts.push(self::layout(app, &folders::key(&id, path), Path::new(path)));
            }
            let on = a["trusted"]
                .as_bool()
                .context("Expected trusted as a boolean")?;
            let marker = project_dir(app, &id).join("trusted");
            let before = marker.exists();
            // The lists read this marker, which no database trigger sees.
            let changed = || app.transaction(|db| history::touch(db, "project", &id));
            if on {
                fs::create_dir_all(project_dir(app, &id))?;
                fs::write(&marker, b"")?;
                changed()?;
                for folder in &layouts {
                    if folder.work.exists() {
                        retire_copy(app, &id, folder, false).await?;
                    }
                }
            } else if before {
                fs::remove_file(&marker)?;
                changed()?;
            }
            // The marker is already changed, so a task that starts now gets
            // the right folder. Without trust, stop tasks in the original.
            let mut cancel = vec![];
            let stopped = app.transaction(|db| {
                approvals::revoke_project(db, &id)?;
                if !on {
                    for run in rows(
                        db,
                        "SELECT json_quote(r.id) FROM runs r JOIN threads t ON t.id=r.thread
                         WHERE t.project=?1 AND r.parent IS NULL
                           AND ((r.cwd=?2 AND ?3) OR EXISTS(SELECT 1 FROM run_folders f WHERE f.run=r.id AND f.cwd=f.path))
                           AND r.status IN ('ready','running','waiting','paused')",
                        params![id, path.to_str(), !path.starts_with(&app.root)],
                    )? {
                        commands::cancel_tree(db, s(&run), &mut cancel)?;
                    }
                }
                Ok(())
            });
            if let Err(error) = stopped {
                // Tasks still work in the original, so keep saying so.
                if !on && before {
                    fs::write(&marker, b"")?;
                    changed()?;
                }
                return Err(error);
            }
            for run in cancel {
                app.cancel_tasks(&run);
            }
            if !on {
                for folder in layouts {
                    let closing = app.extensions.lock().release_project(&folder.original);
                    closing.await;
                }
            }
            app.dispatch.notify_one();
            json!({"trusted":on})
        }
        _ => bail!("Unknown project command"),
    };
    app.changed();
    Ok(result)
}
