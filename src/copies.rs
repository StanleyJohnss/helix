//! Project working copies: tasks in a project folder outside Helix storage
//! run in a clone. The owner reviews the changes and applies them.

use crate::*;
use helix_worker::copy::{self, Layout};
use std::{
    fs,
    path::{Path, PathBuf},
};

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
/// use and refreshes it from the original when it holds no changes and no
/// other task is using it.
pub fn cwd(app: &Service, db: &Connection, id: &str, path: &Path) -> Result<PathBuf> {
    if !uses_copy(app, id, path) {
        return Ok(path.to_owned());
    }
    let layout = layout(app, id, path);
    if !layout.work.exists() {
        copy::create(&layout).context("Cannot create the project's working copy")?;
    } else if !active(db, id)? && copy::changes(&layout)?.0.is_empty() {
        copy::reset(&layout).context("Cannot refresh the project's working copy")?;
    }
    Ok(layout.work.canonicalize()?)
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
            let done = tokio::task::spawn_blocking(move || copy::apply(&layout, &files)).await??;
            let skipped: Vec<Value> = done
                .skipped
                .into_iter()
                .map(|(path, reason)| json!({"path":path,"reason":reason}))
                .collect();
            json!({"applied":done.applied,"skipped":skipped})
        }
        "project.discard" => {
            ensure!(
                !active(&app.db.lock(), &id)?,
                "Stop the tasks in this project before discarding its changes"
            );
            tokio::task::spawn_blocking(move || copy::reset(&layout)).await??;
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
                // A copy without changes would only go stale.
                if has_copy && !active(&app.db.lock(), &id)? && copy::changes(&layout)?.0.is_empty()
                {
                    let _ = fs::remove_dir_all(&layout.work);
                    let _ = fs::remove_dir_all(&layout.base);
                }
            } else if marker.exists() {
                fs::remove_file(&marker)?;
            }
            json!({"trusted":on})
        }
        _ => bail!("Unknown project command"),
    };
    app.changed();
    Ok(result)
}
