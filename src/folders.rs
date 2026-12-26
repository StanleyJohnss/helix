//! Projects keep their original primary path. Extra roots have independent
//! working copies and are bound to a task once, including across restarts.
use crate::*;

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

/// Resolve only new paths. An existing linked folder may be offline when
/// the owner removes a different one. The transaction checks the prior list.
pub struct Change {
    primary: Option<(String, PathBuf)>,
    links: Vec<PathBuf>,
}

pub async fn change(app: &App, cmd: &str, args: &Value, request: &str) -> Result<Option<Change>> {
    if !matches!(cmd, "project.create" | "project.folders")
        || find(
            &app.db.lock(),
            "SELECT id FROM receipts WHERE id=?",
            [request],
        )?
        .is_some()
    {
        return Ok(None);
    }
    let create = cmd == "project.create";
    let (app, args) = (app.clone(), args.clone());
    tokio::task::spawn_blocking(move || {
        let mut links = Vec::new();
        if let Some(folders) = args.get("folders") {
            for dir in folders.as_array().context("Expected a list of folders")? {
                if !create
                    && args["previous"]
                        .as_array()
                        .is_some_and(|old| old.contains(dir))
                {
                    continue;
                }
                links.push(external(
                    &app,
                    dir.as_str().context("Expected a folder path")?,
                )?);
            }
        }
        let primary = if create {
            let name = required(&args, "name")?.trim();
            ensure!(name.chars().count() <= 120, "Choose a shorter project name");
            let id = uuid();
            let path = match args["path"].as_str().filter(|v| !v.is_empty()) {
                Some(dir) => external(&app, dir)?,
                None => chats::managed(&app.root, "projects", &id)?,
            };
            Some((id, path))
        } else {
            None
        };
        Ok(Some(Change { primary, links }))
    })
    .await?
}

impl Change {
    pub fn create(&self, db: &Connection, a: &Value) -> Result<Value> {
        let name = required(a, "name")?.trim();
        let (id, path) = self.primary.as_ref().context("Missing primary folder")?;
        check_overlap(db, path)?;
        let path = path.to_str().context("Choose a UTF-8 path")?;
        let at = now();
        db.execute(
            "INSERT INTO projects VALUES(?,?,?,?)",
            params![id, name, path, at],
        )?;
        self.attach(db, id)?;
        Ok(json!({"id":id,"name":name,"path":path,"created":at}))
    }

    fn attach(&self, db: &Connection, id: &str) -> Result<()> {
        for path in &self.links {
            check_overlap(db, path)?;
            db.execute(
                "INSERT INTO project_folders(project,path) VALUES(?,?)",
                params![id, path.to_str().context("Choose a UTF-8 path")?],
            )?;
        }
        Ok(())
    }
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
    change: &Change,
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
    change.attach(db, id)?;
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
    worktree: Option<PathBuf>,
    names: Vec<&'static str>,
    active: bool,
}

impl Plan {
    fn read(db: &Connection, id: &str, thread: Option<&str>) -> Result<Self> {
        Ok(Self {
            id: id.to_owned(),
            path: find(db, "SELECT path FROM projects WHERE id=?", [id])?
                .context("Project no longer exists")?,
            links: paths(db, id)?,
            worktree: find(
                db,
                "SELECT cwd FROM chat_worktrees WHERE thread=? AND project=? AND phase='ready'",
                params![thread, id],
            )?
            .map(PathBuf::from),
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
        // Read parent AGENTS.md files from the selected branch, including
        // when the project is a subdirectory of a repository. Admission
        // verifies the Git registration again before using these rules.
        let (cwd, instructions) = if let Some(path) = &self.worktree {
            helix_worker::project_root(path, &app.root)?;
            (
                path.clone(),
                guidance::read_project(app, path, path, &self.names),
            )
        } else {
            open(&self.id, &self.path)?
        };
        let mut extra = Vec::new();
        for path in self.links.iter().map(s) {
            extra.push(
                open(&key(&self.id, path), path)
                    .with_context(|| format!("Cannot prepare project folder {path}"))?,
            );
        }
        // The project lease serializes trust changes through publication.
        ensure!(
            copies::trusted(app, &self.id) == trusted,
            "Project trust changed."
        );
        Ok(Prepared {
            names: self.names.clone(),
            plan: Some(self),
            cwd,
            instructions,
            extra,
            _lease: lease,
        })
    }
}

pub struct Prepared {
    plan: Option<Plan>,
    names: Vec<&'static str>,
    cwd: PathBuf,
    instructions: String,
    extra: Vec<(PathBuf, String)>,
    _lease: Option<tokio::sync::OwnedMutexGuard<()>>,
}

#[derive(Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum Target {
    Project(String),
    Local(&'static str, String),
}

impl Target {
    pub fn schedule(project: &str, task: &str) -> Self {
        if project == calendar::TASK_FOLDER {
            Self::Local("schedules", task.to_owned())
        } else {
            Self::Project(project.to_owned())
        }
    }

    fn chat(db: &Connection, thread: &str) -> Result<Self> {
        if let Some(project) = find(
            db,
            "SELECT project FROM threads WHERE id=? AND project IS NOT NULL",
            [thread],
        )? {
            return Ok(Self::Project(project));
        }
        let (category, key) = chats::binding(db, thread, None)?;
        Ok(Self::Local(category, key))
    }

    pub async fn prepare(&self, app: &App, follow: Option<&str>) -> Result<Prepared> {
        let key = match self {
            Self::Project(id) => id.clone(),
            Self::Local(category, id) => format!("{category}:{id}"),
        };
        let lease = copies::lease(&key).await;
        let service = app.clone();
        match self {
            Self::Project(id) => {
                let plan = Plan::read(&app.db.lock(), id, follow)?;
                tokio::task::spawn_blocking(move || plan.load(&service, Some(lease))).await?
            }
            Self::Local(category, id) => {
                let names = {
                    // A deletion may have won the lease while this request was
                    // queued. Never recreate an abandoned chat or task folder.
                    let db = app.db.lock();
                    if let Some(thread) = follow {
                        ensure!(
                            Self::chat(&db, thread)? == *self,
                            "The selected folder changed."
                        );
                    } else if *category == "schedules" {
                        ensure!(
                            find(
                                &db,
                                "SELECT id FROM calendar_tasks WHERE id=? AND project=?",
                                params![id, calendar::TASK_FOLDER]
                            )?
                            .is_some(),
                            "The scheduled task changed."
                        );
                    }
                    guidance::names(&db)?
                };
                let (category, id) = (*category, id.clone());
                tokio::task::spawn_blocking(move || {
                    Prepared::local(&service, category, &id, names, Some(lease))
                })
                .await?
            }
        }
    }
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
    let target = {
        let db = app.db.lock();
        if find(&db, "SELECT id FROM receipts WHERE id=?", [request])?.is_some() {
            return Ok(None);
        }
        match cmd {
            "chat.start" => {
                let thread = required(a, "thread")?;
                if find(&db, "SELECT id FROM threads WHERE id=?", [thread])?.is_some() {
                    return Ok(None);
                }
                match a["project"].as_str() {
                    Some(id) => Target::Project(id.to_owned()),
                    None => Target::Local("chats", thread.to_owned()),
                }
            }
            "send" => Target::chat(&db, required(a, "thread")?)?,
            _ => {
                let id = required(a, "id")?;
                let Some(project) = find(
                    &db,
                    "SELECT project FROM calendar_tasks WHERE id=? AND revision=?",
                    params![id, a["revision"].as_i64()],
                )?
                else {
                    return Ok(None);
                };
                Target::schedule(&project, id)
            }
        }
    };
    let follow = if cmd == "send" || (cmd == "chat.start" && a["project"].is_string()) {
        a["thread"].as_str()
    } else {
        None
    };
    Ok(Some(target.prepare(app, follow).await?))
}

#[cfg(test)]
pub fn fixture(
    app: &Service,
    db: &Connection,
    a: &Value,
    scheduled: bool,
) -> Result<Option<Prepared>> {
    let target = match Target::chat(db, required(a, "thread")?)? {
        Target::Local(_, _) if scheduled => {
            Target::Local("schedules", required(a, "id")?.to_owned())
        }
        other => other,
    };
    Ok(Some(match target {
        Target::Project(id) => Plan::read(db, &id, a["thread"].as_str())?.load(app, None)?,
        Target::Local(category, id) => {
            Prepared::local(app, category, &id, guidance::names(db)?, None)?
        }
    }))
}

impl Prepared {
    fn local(
        app: &Service,
        category: &str,
        key: &str,
        names: Vec<&'static str>,
        lease: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<Self> {
        let cwd = chats::managed(&app.root, category, key)?;
        helix_worker::project_root(&cwd, &app.root)?;
        let instructions = guidance::read_project(app, &cwd, &cwd, &names);
        Ok(Self {
            plan: None,
            cwd,
            instructions,
            extra: vec![],
            _lease: lease,
            names,
        })
    }

    pub fn bind_local(
        &self,
        app: &Service,
        db: &Connection,
        thread: &str,
        task: Option<&str>,
    ) -> Result<(PathBuf, String)> {
        let (category, id) = chats::binding(db, thread, task)?;
        ensure!(
            self.plan.is_none()
                && self.cwd == app.root.join(category).join(id).join("workspace")
                && guidance::names(db)? == self.names,
            "The selected folder or instructions changed. Try again."
        );
        Ok((self.cwd.clone(), self.instructions.clone()))
    }

    pub fn bind(
        &self,
        db: &Connection,
        project: &str,
        original: &str,
        run: &str,
        worktree: Option<&Path>,
    ) -> Result<(PathBuf, String)> {
        let plan = self
            .plan
            .as_ref()
            .context("The selected project changed. Check the folder and send again.")?;
        ensure!(
            project == plan.id
                && original == plan.path
                && worktree == plan.worktree.as_deref()
                && paths(db, project)? == plan.links
                && guidance::names(db)? == self.names,
            "Project folders or instructions changed. Check the project and try again."
        );
        for (folder, (cwd, rules)) in plan.links.iter().zip(&self.extra) {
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

#[cfg(test)]
#[tokio::test]
async fn symlinked_projects_parent_does_not_redirect_workspace_creation() -> Result<()> {
    let home = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let app = Service::open(home.path().canonicalize()?, true).await?;
    let projects = app.root.join("projects");
    if projects.exists() {
        std::fs::rename(&projects, app.root.join("old-projects"))?;
    }
    std::os::unix::fs::symlink(outside.path(), &projects)?;
    let result = commands::handle(&app, "project.create", &json!({"name":"Sample"}), &uuid()).await;
    assert!(result.is_err());
    assert!(std::fs::read_dir(outside.path())?.next().is_none());
    Ok(())
}
