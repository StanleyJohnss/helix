//! A completed task owns one comparison, independent of subsequent edits to
//! the same folder or Git index. Ordinary snapshots read only its short preview.
use super::*;
use std::os::unix::fs::MetadataExt;

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_changes(
             run TEXT PRIMARY KEY REFERENCES runs ON DELETE CASCADE,
             baseline TEXT UNIQUE NOT NULL REFERENCES workspace_snapshots ON DELETE CASCADE,
             tree TEXT NOT NULL, identity TEXT NOT NULL,
             preview TEXT NOT NULL, files TEXT NOT NULL,
             remaining TEXT, safety TEXT
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

fn identity(root: &Path) -> Result<String> {
    let metadata = fs::metadata(root)?;
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

/// Prepared off the writer. Insert only when the final reply commits, so a
/// queued follow-up or a wait can still extend the same task.
pub(crate) struct Prepared {
    baseline: String,
    tree: String,
    identity: String,
    preview: String,
    files: String,
}

impl Prepared {
    pub(crate) fn commit(self, db: &Connection, run: &str) -> Result<()> {
        db.execute(
            "INSERT INTO workspace_changes(run,baseline,tree,identity,preview,files)
             VALUES(?,?,?,?,?,?)",
            params![
                run,
                self.baseline,
                self.tree,
                self.identity,
                self.preview,
                self.files
            ],
        )?;
        Ok(())
    }
}

pub(crate) async fn prepare(
    app: &App,
    run: &Run,
    cancel: &CancellationToken,
) -> Result<Option<Prepared>> {
    let baseline = {
        let db = app.db.lock();
        let Some(baseline) = baseline_id(&db, &run.id)? else {
            return Ok(None);
        };
        if !db
            .prepare_cached("SELECT 1 FROM workspace_edits WHERE owner=? AND safety=?")?
            .exists(params![run.id, edits::TURN])?
        {
            return Ok(None);
        }
        baseline
    };
    serialized(app, run, cancel, move |ws| {
        let base = ws.snapshot(&baseline)?;
        let before = ws.git.entries(&base.tree)?;
        let after = ws.overlay_edits(before.clone(), edits::TURN, edits::TURN)?;
        if before == after {
            return Ok(None);
        }
        let tree = ws.git.write_tree(&after)?;
        let stats = ws.git.turn_diff(&base.tree, &tree, &[])?;
        let mut files = vec![];
        let (mut added, mut removed) = (0, 0);
        git::stats::parse(std::str::from_utf8(&stats)?, |stat| {
            let path = Path::new(stat.path);
            let status = if stat.from.is_some() {
                "renamed"
            } else if !before.contains_key(path) {
                "added"
            } else if !after.contains_key(path) {
                "deleted"
            } else {
                "modified"
            };
            added += stat.counts.added;
            removed += stat.counts.removed;
            let mut file = json!(stat.counts);
            file["status"] = json!(status);
            file["path"] = json!(stat.path);
            file["from"] = json!(stat.from);
            files.push(file);
        })?;
        let preview = json!({"count":files.len(), "added":added, "removed":removed,
            "files":&files[..files.len().min(3)],"undone":false});
        ws.git.keep(&format!("turn-{baseline}"), &tree)?;
        Ok(Some(Prepared {
            baseline,
            tree,
            identity: identity(ws.main())?,
            preview: preview.to_string(),
            files: serde_json::to_string(&files)?,
        }))
    })
    .await
}

struct Review {
    baseline: String,
    tree: String,
    identity: String,
    summary: Value,
    remaining: Option<Vec<String>>,
    safety: Option<String>,
}

impl Review {
    fn load(app: &Service, run: &Run) -> Result<Self> {
        // Fetch the stored strings under the writer, then decode the file
        // list after releasing it. A task can edit an entire source tree.
        let (baseline, tree, identity, preview, files, remaining, safety) = app
            .db
            .lock()
            .query_row(
                "SELECT c.baseline,c.tree,c.identity,c.preview,c.files,c.remaining,c.safety
             FROM workspace_changes c JOIN workspace_snapshots s ON s.id=c.baseline
             JOIN runs r ON r.id=c.run AND r.cwd=s.project AND r.thread=?
             WHERE c.run=?",
                params![run.thread, run.id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .context("These task changes are no longer available.")?;
        let mut summary: serde_json::Map<String, Value> = serde_json::from_str(&preview)?;
        summary.insert("root".into(), json!(run.cwd));
        summary.insert("files".into(), serde_json::from_str(&files)?);
        Ok(Self {
            baseline,
            tree,
            identity,
            safety,
            summary: Value::Object(summary),
            remaining: remaining.as_deref().map(serde_json::from_str).transpose()?,
        })
    }

    fn check_folder(&self, root: &Path) -> Result<()> {
        ensure!(
            identity(root)? == self.identity,
            "The original project folder was replaced."
        );
        Ok(())
    }

    fn paths(&self) -> impl Iterator<Item = &str> {
        self.summary["files"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|file| [file["from"].as_str(), file["path"].as_str()])
            .flatten()
    }
}

pub(crate) async fn command(app: &App, cmd: &str, args: &Value) -> Result<Value> {
    let run = Run::get(&app.db.lock(), required(args, "run")?)?;
    ensure!(
        optional(args, "thread")?.is_none_or(|id| id == run.thread),
        "This task moved to another chat. Reopen Changes to review it."
    );
    match cmd {
        "turn.changes" => Ok(Review::load(app, &run)?.summary),
        "turn.diff" => {
            let path = args["path"]
                .as_str()
                .context("Select a changed file")?
                .to_owned();
            rewind::detached(app, &run, move |ws| {
                let review = Review::load(ws.app, ws.run)?;
                let file = review.summary["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|f| f["path"] == path)
                    .context("This file was not changed by this task")?;
                let mut paths = vec![path.as_str()];
                if let Some(old) = file["from"].as_str() {
                    paths.push(old);
                }
                let before = ws.snapshot(&review.baseline)?;
                let diff = ws.git.turn_diff(&before.tree, &review.tree, &paths)?;
                Ok(json!({"diff":String::from_utf8_lossy(&diff),"binary":file["binary"]}))
            })
            .await
        }
        "turn.undo" => {
            let _hold = crate::rewind::Hold::new(app, vec![run.thread.clone()])?;
            rewind::detached(app, &run, undo).await
        }
        _ => bail!("Unknown task change command"),
    }
}

fn undo(ws: &Workspace<'_>) -> Result<Value> {
    let mut review = Review::load(ws.app, ws.run)?;
    if review.summary["undone"] == true {
        return Ok(
            json!({"safety":review.safety, "files":[], "conflicts":[], "errors":[], "undone":true}),
        );
    }
    review.check_folder(ws.main())?;
    let paths = review
        .remaining
        .take()
        .unwrap_or_else(|| review.paths().map(str::to_owned).collect());
    let run = &ws.run.id;
    crate::rewind::folder_idle(&ws.app.db.lock(), run)?;
    let mut result = ws.revert(
        Some(&review.tree),
        &review.baseline,
        &paths,
        "Before undoing task edits",
        |_, safety| {
            review.check_folder(ws.main())?;
            ws.app.transaction(|db| {
                crate::rewind::folder_idle(db, run)?;
                ensure!(
                    db.execute(
                        "UPDATE workspace_changes SET safety=? WHERE run=?",
                        params![safety, run]
                    )? == 1,
                    "The task was deleted."
                );
                Ok(())
            })
        },
    )?;
    // Only failures are retryable. The owner may already have restored
    // some paths before the first attempt and edited them again since.
    let mut remaining: BTreeSet<String> = serde_json::from_value(result["conflicts"].clone())?;
    for error in result["errors"].as_array().into_iter().flatten() {
        if let Some(path) = error["file"].as_str() {
            remaining.insert(path.to_owned());
        } else {
            // Cancellation stopped the transfer before it reached all paths.
            let applied: BTreeSet<String> = serde_json::from_value(result["files"].clone())?;
            remaining.extend(paths.into_iter().filter(|p| !applied.contains(p)));
            break;
        }
    }
    let complete = remaining.is_empty();
    let remaining = serde_json::to_string(&remaining)?;
    ws.app.transaction(|db| {
        db.execute(
            "UPDATE workspace_changes SET preview=json_set(preview,'$.undone',json(?)),
             remaining=? WHERE run=?",
            params![complete.to_string(), remaining, run],
        )?;
        Ok(())
    })?;
    result["undone"] = json!(complete);
    Ok(result)
}
