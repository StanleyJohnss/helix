//! Projects keep their original primary path. Extra roots have independent
//! working copies and are bound to a task once, including across restarts.
use crate::*;
use std::fs;

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_folders(
            project TEXT NOT NULL REFERENCES projects ON DELETE CASCADE,
            path TEXT NOT NULL UNIQUE
         );
         CREATE INDEX IF NOT EXISTS folders_by_project ON project_folders(project);
         CREATE TABLE IF NOT EXISTS run_folders(
            run TEXT NOT NULL REFERENCES runs ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
            path TEXT NOT NULL, cwd TEXT NOT NULL, guidance TEXT NOT NULL,
            PRIMARY KEY(run,path)
         );",
    )?;
    Ok(())
}

fn external(app: &Service, dir: &str) -> Result<PathBuf> {
    let path = Path::new(dir)
        .canonicalize()
        .context("Cannot open this project folder")?;
    ensure!(
        path.is_dir() && !app.root.starts_with(&path) && !path.starts_with(&app.root),
        "Select a separate project folder"
    );
    if app.fixture {
        ensure!(
            path.starts_with("/private/tmp")
                || path.starts_with(std::env::temp_dir().canonicalize()?),
            "Test projects must be temporary"
        );
    }
    helix_worker::project_root(&path, &app.root)
}

fn check_overlap(db: &Connection, path: &Path) -> Result<()> {
    for other in rows(
        db,
        "SELECT json_quote(path) FROM projects UNION ALL SELECT json_quote(path) FROM project_folders",
        [],
    )? {
        let other = Path::new(s(&other));
        ensure!(
            !path.starts_with(other) && !other.starts_with(path),
            "This folder overlaps an existing project folder. Choose separate folders."
        );
    }
    Ok(())
}

pub fn create(app: &Service, db: &Connection, a: &Value) -> Result<Value> {
    let name = required(a, "name")?.trim();
    ensure!(name.chars().count() <= 120, "Choose a shorter project name");
    let id = uuid();
    let path = if let Some(dir) = a["path"].as_str().filter(|v| !v.is_empty()) {
        let path = external(app, dir)?;
        check_overlap(db, &path)?;
        path
    } else {
        let path = app.root.join("projects").join(&id).join("workspace");
        fs::create_dir_all(&path)?;
        path.canonicalize()?
    };
    let path = path.to_str().context("Choose a UTF-8 path")?;
    let at = now();
    db.execute(
        "INSERT INTO projects VALUES(?,?,?,?)",
        params![id, name, path, at],
    )?;
    if let Some(folders) = a.get("folders") {
        attach(app, db, &id, folders)?;
    }
    Ok(json!({"id":id,"name":name,"path":path,"created":at}))
}

fn attach(app: &Service, db: &Connection, id: &str, folders: &Value) -> Result<()> {
    for dir in folders.as_array().context("Expected a list of folders")? {
        let path = external(app, dir.as_str().context("Expected a folder path")?)?;
        check_overlap(db, &path)?;
        db.execute(
            "INSERT INTO project_folders(project,path) VALUES(?,?)",
            params![id, path.to_str().context("Choose a UTF-8 path")?],
        )?;
    }
    Ok(())
}

pub fn paths(db: &Connection, id: &str) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_quote(path) FROM project_folders WHERE project=? ORDER BY rowid",
        [id],
    )
}

// Reattaching a folder to the same project recovers its previous edits.
pub fn key(id: &str, path: &str) -> String {
    digest(format!("{id}\0{path}"))
}

pub fn edit(
    app: &Service,
    db: &Connection,
    a: &Value,
    retired: &mut Vec<PathBuf>,
) -> Result<Value> {
    let id = required(a, "project")?;
    ensure!(
        find(db, "SELECT id FROM projects WHERE id=?", [id])?.is_some(),
        "Unknown project"
    );
    let previous = paths(db, id)?;
    ensure!(
        a["previous"].as_array() == Some(&previous),
        "Project folders changed. Reopen the folder list and try again."
    );
    let requested = a["folders"]
        .as_array()
        .context("Expected a list of folders")?;
    for folder in previous.iter().filter(|v| !requested.contains(v)) {
        ensure!(
            !copies::active(db, id)?,
            "Finish or stop the project’s tasks before removing folders."
        );
        let path = s(folder);
        db.execute(
            "DELETE FROM project_folders WHERE project=? AND path=?",
            [id, path],
        )?;
        retire(app, id, path, retired);
    }
    let new = requested
        .iter()
        .filter(|v| !previous.contains(v))
        .cloned()
        .collect();
    attach(app, db, id, &Value::Array(new))?;
    Ok(json!({}))
}

pub fn retire(app: &Service, id: &str, path: &str, retired: &mut Vec<PathBuf>) {
    retired.push(
        app.root
            .join("projects")
            .join(key(id, path))
            .join("workspace"),
    );
    retired.push(PathBuf::from(path));
}

/// Snapshot only the inputs needed by the blocking file work.
struct Plan {
    id: String,
    path: String,
    links: Vec<Value>,
    names: Vec<&'static str>,
    active: bool,
}

impl Plan {
    fn read(db: &Connection, id: &str) -> Result<Self> {
        Ok(Self {
            id: id.to_owned(),
            path: find(db, "SELECT path FROM projects WHERE id=?", [id])?
                .context("Project no longer exists")?,
            links: paths(db, id)?,
            names: guidance::names(db)?,
            active: copies::active(db, id)?,
        })
    }

    fn load(
        self,
        app: &Service,
        lease: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<Prepared> {
        let trusted = copies::trusted(app, &self.id);
        let open = |key: &str, path: &str| -> Result<(PathBuf, String)> {
            let original = Path::new(path);
            ensure!(
                original.is_dir() && original.canonicalize()?.as_path() == original,
                "Project folder has moved: {path}"
            );
            let cwd = copies::folder_cwd(app, key, original, trusted, self.active)?;
            helix_worker::project_root(&cwd, &app.root)?;
            let rules = guidance::read_project(app, original, &cwd, &self.names);
            Ok((cwd, rules))
        };
        let (cwd, instructions) = open(&self.id, &self.path)?;
        let mut extra = Vec::new();
        for path in self.links.iter().map(s) {
            extra.push(
                open(&key(&self.id, path), path)
                    .with_context(|| format!("Cannot prepare project folder {path}"))?,
            );
        }
        Ok(Prepared {
            plan: self,
            trusted,
            cwd,
            instructions,
            extra,
            _lease: lease,
        })
    }
}

pub struct Prepared {
    plan: Plan,
    trusted: bool,
    cwd: PathBuf,
    instructions: String,
    extra: Vec<(PathBuf, String)>,
    _lease: Option<tokio::sync::OwnedMutexGuard<()>>,
}

pub async fn prepare(app: &App, id: &str) -> Result<Prepared> {
    let lease = copies::lease(id).await;
    let plan = Plan::read(&app.db.lock(), id)?;
    let service = app.clone();
    tokio::task::spawn_blocking(move || plan.load(&service, Some(lease))).await?
}

pub async fn for_command(
    app: &App,
    cmd: &str,
    a: &Value,
    request: &str,
) -> Result<Option<Prepared>> {
    if !matches!(cmd, "send" | "chat.start" | "schedule.run_now") {
        return Ok(None);
    }
    let project = {
        let db = app.db.lock();
        if find(&db, "SELECT id FROM receipts WHERE id=?", [request])?.is_some() {
            return Ok(None);
        }
        match cmd {
            "chat.start" => a["project"].as_str().map(str::to_owned),
            "send" => find(
                &db,
                "SELECT project FROM threads WHERE id=? AND project IS NOT NULL",
                [required(a, "thread")?],
            )?,
            _ => find(
                &db,
                "SELECT project FROM calendar_tasks WHERE id=? AND revision=?",
                params![required(a, "id")?, a["revision"].as_i64()],
            )?
            .filter(|id| id != calendar::TASK_FOLDER),
        }
    };
    match project {
        Some(id) => Ok(Some(prepare(app, &id).await?)),
        None => Ok(None),
    }
}

#[cfg(test)]
pub fn fixture(app: &Service, db: &Connection, a: &Value) -> Result<Option<Prepared>> {
    find(
        db,
        "SELECT project FROM threads WHERE id=? AND project IS NOT NULL",
        [required(a, "thread")?],
    )?
    .map(|id| Plan::read(db, &id)?.load(app, None))
    .transpose()
}

impl Prepared {
    pub fn bind(
        &self,
        app: &Service,
        db: &Connection,
        project: &str,
        original: &str,
        run: &str,
    ) -> Result<(PathBuf, String)> {
        ensure!(
            project == self.plan.id
                && original == self.plan.path
                && paths(db, project)? == self.plan.links
                && guidance::names(db)? == self.plan.names
                && copies::trusted(app, project) == self.trusted,
            "Project folders or instructions changed. Check the project and try again."
        );
        for (folder, (cwd, rules)) in self.plan.links.iter().zip(&self.extra) {
            db.execute(
                "INSERT INTO run_folders(run,path,cwd,guidance) VALUES(?,?,?,?)",
                params![
                    run,
                    s(folder),
                    cwd.to_str().context("Choose a UTF-8 path")?,
                    rules
                ],
            )?;
        }
        Ok((self.cwd.clone(), self.instructions.clone()))
    }
}

pub fn resolve(db: &Connection, run: &Run, folder: &str) -> Result<PathBuf> {
    find(
        db,
        "SELECT cwd FROM run_folders WHERE run=? AND path=?",
        [&run.root_run, folder],
    )?
    .map(PathBuf::from)
    .context("Choose a linked folder from this task’s project")
}

pub fn context(db: &Connection, run: &Run, input: &mut Vec<Value>) -> Result<()> {
    let folders = rows(
        db,
        "SELECT json_object('folder',path,'cwd',cwd) FROM run_folders WHERE run=? ORDER BY rowid",
        [&run.root_run],
    )?;
    if !folders.is_empty() {
        let primary = find(db, "SELECT path FROM projects WHERE id=?", [&run.project])?;
        let roots = json!({"primary":primary, "cwd":run.cwd, "linked":folders});
        let text = format!(
            "Project folders. Pass a linked entry’s exact folder value to workspace to select its cwd. \
             Omit folder for the primary workspace. Nested calls inherit the selection. \
             Use cwd for cross-folder paths. Snapshots and forks cover only the primary folder. \
             Linked folders are shared across agents.\n{roots}"
        );
        let rules = rows(
            db,
            "SELECT json_array(cwd,guidance) FROM run_folders WHERE run=? AND guidance<>'' ORDER BY rowid",
            [&run.root_run],
        )?;
        for rule in rules.iter().rev() {
            input.insert(0, guidance::frame(Path::new(s(&rule[0])), s(&rule[1])));
        }
        input.insert(
            0,
            json!({"type":"message","role":"user","content":[{"type":"input_text","text":text}]}),
        );
    }
    Ok(())
}
