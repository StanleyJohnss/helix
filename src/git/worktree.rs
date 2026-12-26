//! A worktree belongs to a chat, including its unsent draft. Git owns the
//! checkout and branch. SQLite remembers the binding across service restarts.
use super::*;
use rusqlite::OptionalExtension;
use std::{fs, fs::File, os::unix::fs::MetadataExt};

mod changes;
mod status;

pub(crate) fn init(db: &Connection) -> Result<()> {
    // Draft UUIDs exist before threads. A deleted chat leaves an unassigned
    // worktree in the project's list. No cascade touches the files or branch.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_worktrees(
            id TEXT PRIMARY KEY, project TEXT NOT NULL REFERENCES projects ON DELETE CASCADE,
            thread TEXT UNIQUE, branch TEXT NOT NULL, base TEXT NOT NULL,
            base_sha TEXT NOT NULL, base_ref TEXT, pr_base TEXT,
            path TEXT NOT NULL UNIQUE, cwd TEXT NOT NULL, repo TEXT NOT NULL,
            common_dir TEXT NOT NULL, identity TEXT, phase TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS worktrees_in_project ON chat_worktrees(project);
         CREATE TRIGGER IF NOT EXISTS release_chat_worktree AFTER DELETE ON threads BEGIN
             UPDATE chat_worktrees SET thread=NULL WHERE thread=old.id;
         END;
         UPDATE chat_worktrees SET phase='interrupted' WHERE phase IN ('adding','removing');",
    )?;
    Ok(())
}

pub(super) struct Lease(File);

impl Lease {
    fn for_removal(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        file.try_lock()
            .context("A Git operation is using this worktree")?;
        Ok(Self(file))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A child forked on another thread can still hold this open file
        // description until exec. Release the lock as the operation ends.
        let _ = self.0.unlock();
    }
}

#[test]
fn an_inherited_descriptor_does_not_extend_a_removal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let removal = Lease::for_removal(dir.path())?;
    // A concurrent fork holds a duplicate until the child executes its program.
    let inherited = removal.0.try_clone()?;
    let panel = File::open(dir.path())?;
    assert!(matches!(
        panel.try_lock_shared(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(removal);
    panel.try_lock_shared()?;
    drop(inherited);
    Ok(())
}

struct Tree {
    id: String,
    project: String,
    thread: Option<String>,
    branch: String,
    base: String,
    base_sha: String,
    base_ref: Option<String>,
    pr_base: Option<String>,
    /// The top level and the corresponding project subfolder in this checkout.
    path: PathBuf,
    cwd: PathBuf,
    repo: PathBuf,
    common: PathBuf,
    identity: Option<String>,
    phase: String,
}

impl Tree {
    fn find(db: &Connection, key: &str, id: &str) -> Result<Option<Self>> {
        let sql = format!(
            "SELECT id,project,thread,branch,base,base_sha,base_ref,pr_base,path,cwd,
                    repo,common_dir,identity,phase FROM chat_worktrees WHERE {key}=?"
        );
        Ok(db
            .prepare_cached(&sql)?
            .query_row([id], |r| {
                Ok(Self {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    thread: r.get(2)?,
                    branch: r.get(3)?,
                    base: r.get(4)?,
                    base_sha: r.get(5)?,
                    base_ref: r.get(6)?,
                    pr_base: r.get(7)?,
                    path: r.get::<_, String>(8)?.into(),
                    cwd: r.get::<_, String>(9)?.into(),
                    repo: r.get::<_, String>(10)?.into(),
                    common: r.get::<_, String>(11)?.into(),
                    identity: r.get(12)?,
                    phase: r.get(13)?,
                })
            })
            .optional()?)
    }

    fn row(&self) -> Value {
        json!({"id":self.id,"project":self.project,"thread":self.thread,"branch":self.branch,
               "base":self.base,"base_sha":self.base_sha,"pr_base":self.pr_base,
               "path":self.path,"cwd":self.cwd,"phase":self.phase})
    }

    fn touch(&self, db: &Connection) -> Result<()> {
        if let Some(thread) = &self.thread {
            history::touch(db, "thread", thread)?;
        }
        Ok(())
    }

    fn forget(&self, db: &Connection) -> Result<()> {
        db.execute("DELETE FROM chat_worktrees WHERE id=?", [&self.id])?;
        self.touch(db)
    }

    /// Verify both directions of Git's registration. A replacement directory,
    /// a moved worktree or a dangling .git file must never select its parent.
    fn identity(&self) -> Result<String> {
        fn link(root: &Path, file: &str, prefix: &str) -> Result<PathBuf> {
            let contents = fs::read_to_string(root.join(file))?;
            let target = contents
                .strip_prefix(prefix)
                .context("Invalid worktree registration")?;
            Ok(root
                .join(target.trim_end_matches(['\r', '\n']))
                .canonicalize()?)
        }
        let admin = link(&self.path, ".git", "gitdir: ")?;
        ensure!(
            self.path.canonicalize()? == self.path
                && admin.parent() == Some(self.common.join("worktrees").as_path())
                && link(&admin, "gitdir", "")? == self.path.join(".git")
                && link(&admin, "commondir", "")? == self.common,
            "The Git worktree registration changed. Check this folder in Git."
        );
        let dir = fs::metadata(&self.path)?;
        let identity = format!("{}:{}:{}", dir.dev(), dir.ino(), admin.display());
        ensure!(
            self.identity
                .as_ref()
                .is_none_or(|expected| *expected == identity),
            "The worktree folder was replaced. Check its path in Git."
        );
        Ok(identity)
    }

    fn verify(&self) -> Result<()> {
        ensure!(
            self.phase == "ready",
            "This worktree needs attention. Open Worktrees in the project menu."
        );
        self.identity()
            .context("The chat worktree moved or is unavailable")?;
        Ok(())
    }

    /// A removal cannot overtake a Git panel operation, even a long push.
    fn lease(&self) -> Result<Lease> {
        let file = File::open(&self.path)?;
        file.try_lock_shared()
            .context("The worktree is being removed")?;
        let lease = Lease(file);
        self.verify()?;
        Ok(lease)
    }

    fn ready(&self, db: &Connection, identity: &str) -> Result<()> {
        ensure!(
            db.execute(
                "UPDATE chat_worktrees SET phase='ready',identity=? WHERE id=?",
                params![identity, self.id],
            )? == 1,
            "The project changed while preparing the worktree"
        );
        self.touch(db)
    }

    fn busy(&self, app: &Service, db: &Connection) -> Result<bool> {
        // Deletion already rejected any remaining jobs before detaching the
        // chat. No new run can start in an unassigned checkout.
        let Some(thread) = &self.thread else {
            return Ok(false);
        };
        if app.rewinding.lock().contains(thread) {
            return Ok(true);
        }
        let active = app.active.lock();
        let jobs = app.jobs.lock();
        let mut statement = db.prepare(
            "SELECT id,status IN ('ready','running','paused','waiting') OR fork_pending OR EXISTS(
                SELECT 1 FROM jobs WHERE run=r.id AND status IN ('queued','running','approval'))
             FROM runs r WHERE thread=?1",
        )?;
        let mut runs = statement.query([thread])?;
        while let Some(run) = runs.next()? {
            let id = run.get_ref(0)?.as_str()?;
            if run.get::<_, bool>(1)?
                || active.contains_key(id)
                || jobs
                    .keys()
                    .any(|key| key.split_once(':').is_some_and(|(owner, _)| owner == id))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn project_folder(db: &Connection, project: &str) -> Result<PathBuf> {
    Ok(find(db, "SELECT path FROM projects WHERE id=?", [project])?
        .context("The project no longer exists")?
        .into())
}

/// A request may omit the expected ID (resolve by thread), or explicitly
/// expect no worktree (null). Never turn a stale request into a main edit.
fn binding(db: &Connection, a: &Value, project: &Value) -> Result<Option<Tree>> {
    let tree = match a.get("thread") {
        Some(value) if !value.is_null() => {
            let id = required(a, "thread")?;
            if let Some(actual) = find(
                db,
                "SELECT json_quote(project) FROM threads WHERE id=?",
                [id],
            )? {
                ensure!(
                    serde_json::from_str::<Value>(&actual)? == *project,
                    "The chat's project changed. Reopen it."
                );
            }
            Tree::find(db, "thread", id)?
        }
        _ => None,
    };
    ensure!(
        tree.as_ref().is_none_or(|t| *project == t.project)
            && a.get("worktree").is_none_or(|expected| match &tree {
                Some(t) => *expected == t.id,
                None => expected.is_null(),
            }),
        "The chat's worktree changed. Reopen it before continuing."
    );
    Ok(tree)
}

pub(crate) fn cwd(db: &Connection, args: &Value, project: &Value) -> Result<Option<PathBuf>> {
    let Some(tree) = binding(db, args, project)? else {
        return Ok(None);
    };
    tree.verify()?;
    ensure!(
        tree.cwd
            .canonicalize()
            .is_ok_and(|path| path == tree.cwd && path.is_dir()),
        "The selected project folder is missing from this worktree."
    );
    Ok(Some(tree.cwd))
}

/// A resumed workspace operation uses the run's recorded path. A failed
/// verification must never reroute that operation to the original project.
pub(crate) fn verify_run(db: &Connection, run: &Run) -> Result<()> {
    if run.fork.is_none()
        && run.folder.is_none()
        && let Some(tree) = Tree::find(db, "thread", &run.thread)?
        && run.cwd == tree.cwd
    {
        tree.verify()?;
        ensure!(
            run.cwd.canonicalize()? == run.cwd,
            "The worktree project folder has moved"
        );
    }
    Ok(())
}

fn selected(db: &Connection, args: &Value) -> Result<Option<Tree>> {
    if args.get("thread").is_none() && args.get("worktree").is_none() {
        return Ok(None);
    }
    let project = required(args, "project")?;
    if let Some(folder) = args["folder"].as_str()
        && Path::new(folder) != project_folder(db, project)?
        && find(
            db,
            "SELECT path FROM project_folders WHERE project=? AND path=?",
            [project, folder],
        )?
        .is_some()
    {
        ensure!(
            args["worktree"].is_null(),
            "Choose the worktree or a linked folder"
        );
        return Ok(None);
    }
    let tree = binding(db, args, &args["project"])?;
    if let (Some(tree), Some(folder)) = (&tree, args["folder"].as_str()) {
        let folder = Path::new(folder);
        ensure!(
            folder == project_folder(db, project)? || folder == tree.path || folder == tree.cwd,
            "Choose the primary folder for this worktree"
        );
    }
    Ok(tree)
}

pub(super) fn git_folder(db: &Connection, args: &Value) -> Result<(PathBuf, Option<Lease>)> {
    match selected(db, args)? {
        None => Ok((folder(db, args)?, None)),
        Some(tree) => {
            let lease = tree.lease()?;
            Ok((tree.path, Some(lease)))
        }
    }
}

pub(crate) async fn changes(app: &App, command: &str, args: &Value) -> Result<Option<Value>> {
    let tree = {
        let db = app.db.lock();
        let Some(tree) = selected(&db, args)? else {
            return Ok(None);
        };
        ensure!(!protected_mode(&db)?, "Git is off in Protected Mode");
        tree
    };
    ensure!(
        command == "project.changes",
        "Use the Git panel for the chat's own worktree."
    );
    let _lease = tree.lease()?;
    let tools = Tools {
        stop: app.shutdown.clone(),
        ..Default::default()
    };
    Ok(Some(changes::review(&tools, &tree).await?))
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("Choose a UTF-8 project path")
}

impl Repo<'_> {
    async fn common(&self) -> Result<PathBuf> {
        let result = self
            .read(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?
            .check()?;
        let text = std::str::from_utf8(&result.out)?;
        Ok(Path::new(text.strip_suffix('\n').unwrap_or(text)).canonicalize()?)
    }
}

/// No Git process waits on the database lock. The reservation prevents a
/// concurrent first send from starting in the ordinary working copy.
async fn create(app: &App, repo: &Repo<'_>, folder: &Path, a: &Value) -> Result<Value> {
    let project = required(a, "project")?;
    let thread = required(a, "thread")?;
    ensure!(
        uuid::Uuid::parse_str(thread)?.to_string() == thread,
        "Invalid chat identifier"
    );
    let default_branch = format!("helix/{}", &thread[..8]);
    let branch = a["branch"].as_str().unwrap_or(&default_branch);
    let base = a["base"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("HEAD");
    let existing = Tree::find(&app.db.lock(), "thread", thread)?;
    if let Some(tree) = existing {
        ensure!(
            tree.project == project && tree.branch == branch && tree.base == base,
            "This chat already has a worktree."
        );
        return status::one(app, repo.tools, tree).await;
    }
    ensure!(
        !branch.starts_with('-')
            && !branch.starts_with("refs/")
            && branch != "HEAD"
            && repo
                .read(&["check-ref-format", &format!("refs/heads/{branch}")])
                .await?
                .ok,
        "Enter a valid new Git branch name."
    );
    let base_sha = repo
        .read(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ])
        .await?
        .check()
        .context("Choose an existing base branch or commit")?
        .text();
    let name = repo
        .read(&[
            "rev-parse",
            "--symbolic-full-name",
            "--verify",
            "--end-of-options",
            base,
        ])
        .await?
        .text();
    let pr_base = name
        .strip_prefix("refs/heads/")
        .or_else(|| {
            name.strip_prefix("refs/remotes/")?
                .split_once('/')
                .map(|(_, branch)| branch)
        })
        .map(str::to_owned);
    let base_ref = pr_base.is_some().then_some(name);
    let common = repo.common().await?;
    let id = uuid();
    let parent = app.home.join("worktrees").join(project);
    ensure!(
        !parent.starts_with(&repo.root),
        "Choose a repository outside the Helix worktree folder."
    );
    fs::create_dir_all(&parent)?;
    let path = parent.canonicalize()?.join(&id);
    ensure!(
        !path.starts_with(&repo.root),
        "The worktree would be inside the repository."
    );
    let relative = folder
        .strip_prefix(&repo.root)
        .context("The project folder moved")?;
    let cwd = if relative.as_os_str().is_empty() {
        path.clone()
    } else {
        let location = format!("{base_sha}:{}", path_text(relative)?);
        let kind = repo.read(&["cat-file", "-t", &location]).await?;
        ensure!(
            kind.ok && kind.text() == "tree",
            "The base does not contain the project's folder."
        );
        path.join(relative)
    };
    let mut tree = Tree {
        id,
        project: project.into(),
        thread: Some(thread.into()),
        branch: branch.into(),
        base: base.into(),
        base_sha,
        base_ref,
        pr_base,
        path,
        cwd,
        repo: repo.root.clone(),
        common,
        phase: "adding".into(),
        identity: None,
    };
    app.transaction(|db| {
        ensure!(project_folder(db, project)? == folder, "The project folder changed");
        ensure!(!protected_mode(db)?, "Git is off in Protected Mode");
        ensure!(
            !db.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND project IS NOT ?2
                UNION ALL SELECT 1 FROM runs WHERE thread=?1)", params![thread, project],
                |row| row.get::<_,bool>(0))?,
            "Choose an empty chat in this project."
        );
        db.execute(
            "INSERT INTO chat_worktrees(id,project,thread,branch,base,base_sha,base_ref,pr_base,path,cwd,repo,common_dir,phase)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?, 'adding')",
            params![tree.id, project, thread, branch, base, tree.base_sha, tree.base_ref, tree.pr_base,
                path_text(&tree.path)?, path_text(&tree.cwd)?, path_text(&tree.repo)?, path_text(&tree.common)?],
        )?;
        tree.touch(db)
    })?;
    let created = repo
        .write(
            &[
                "worktree",
                "add",
                "--no-track",
                "-b",
                branch,
                "--",
                path_text(&tree.path)?,
                &tree.base_sha,
            ],
            None,
        )
        .await;
    // A post-checkout hook can fail after Git created a usable checkout.
    // Never discard a folder, even when this command returns an error.
    if let Ok(identity) = tree.identity() {
        app.transaction(|db| tree.ready(db, &identity))?;
        tree.identity = Some(identity);
        tree.phase = "ready".into();
    } else if !tree.path.try_exists()? {
        app.transaction(|db| tree.forget(db))?;
        created?;
        bail!("Git did not create the worktree.");
    } else {
        app.transaction(|db| {
            db.execute(
                "UPDATE chat_worktrees SET phase='interrupted' WHERE id=?",
                [&tree.id],
            )?;
            tree.touch(db)
        })?;
        bail!(
            "The worktree is incomplete. Files remain at {}.",
            tree.path.display()
        );
    }
    let mut reply = status::one(app, repo.tools, tree).await?;
    if let Err(error) = created {
        reply["warning"] = json!(format!("Git created the worktree but reported: {error:#}"));
    }
    Ok(reply)
}

async fn remove(app: &App, tools: &Tools, a: &Value) -> Result<Value> {
    let id = required(a, "worktree")?;
    let project = required(a, "project")?;
    let tree = Tree::find(&app.db.lock(), "id", id)?.context("The worktree is no longer listed")?;
    ensure!(
        tree.project == project && a["thread"].as_str() == tree.thread.as_deref(),
        "The worktree or its chat changed. Refresh the list."
    );
    let _gate = app
        .workspaces
        .gate(path_text(&tree.cwd)?)
        .lock_owned()
        .await;
    let _lease = if tree.path.try_exists()? {
        Some(Lease::for_removal(&tree.path)?)
    } else {
        None
    };
    let state = status::describe(app, tools, &tree).await?;
    ensure!(state["removable"] == true, "{}", s(&state["reason"]));
    app.transaction(|db| {
        ensure!(!protected_mode(db)?, "Git is off in Protected Mode");
        ensure!(
            !tree.busy(app, db)?,
            "Finish the chat's active work before removing its worktree."
        );
        ensure!(db.execute(
            "UPDATE chat_worktrees SET phase='removing' WHERE id=? AND project=? AND thread IS ?
                AND phase IN ('ready','interrupted')",
            params![tree.id, project, tree.thread],
        )? == 1, "The worktree changed. Refresh the list.");
        tree.touch(db)
    })?;
    let removal = async {
        if state["missing"] == true {
            ensure!(
                !tree.path.try_exists()?,
                "The folder reappeared. Refresh the list."
            );
            return Ok(());
        }
        loop {
            let closing = app.extensions.lock().drain_project(&tree.cwd);
            let Some(closing) = closing else { break };
            closing.await;
        }
        let repo = Repo {
            tools,
            root: tree.repo.clone(),
        };
        ensure!(
            repo.common().await? == tree.common,
            "The original repository changed."
        );
        tree.identity()?;
        let checked = status::inspect(tools, &tree).await?;
        ensure!(checked["removable"] == true, "{}", s(&checked["reason"]));
        let checkout = Repo {
            tools,
            root: tree.path.clone(),
        };
        status::check_hidden_edits(&checkout, required(&checked, "head")?).await?;
        tree.identity()?;
        // Never use --force or delete the branch. Git also checks for new
        // uncommitted changes that appeared since the panel was refreshed.
        repo.write(&["worktree", "remove", "--", path_text(&tree.path)?], None)
            .await
    }
    .await;
    app.transaction(|db| {
        if removal.is_ok() {
            tree.forget(db)
        } else {
            db.execute(
                "UPDATE chat_worktrees SET phase=? WHERE id=?",
                params![tree.phase, tree.id],
            )?;
            tree.touch(db)
        }
    })?;
    removal?;
    Ok(json!({"removed":true,"branch":tree.branch,"path":tree.path}))
}

pub(super) async fn command(app: &App, tools: &Tools, op: &str, a: &Value) -> Result<Value> {
    let project = required(a, "project")?;
    let folder = project_folder(&app.db.lock(), project)?;
    if op == "worktree_remove" {
        return remove(app, tools, a).await;
    }
    if op == "worktree_status" {
        let tree = binding(&app.db.lock(), a, &a["project"])?;
        if let Some(tree) = tree {
            return status::one(app, tools, tree).await;
        }
    }
    let repo = Repo::open(tools, &folder).await?;
    match op {
        "worktree_create" => {
            create(
                app,
                &repo.context("This project is not a Git repository")?,
                &folder,
                a,
            )
            .await
        }
        "worktree_status" => Ok(json!({"repo":repo.is_some(), "worktree":null})),
        "worktree_list" => {
            status::list(
                app,
                tools,
                repo.as_ref(),
                project,
                a["branches_only"] == true,
            )
            .await
        }
        _ => bail!("Unknown worktree command"),
    }
}

/// Deletion releases metadata only. Block a race with a just-started
/// operation or the last background command of a cancelled task.
pub(crate) fn before_delete(app: &Service, db: &Connection, id: &str, project: bool) -> Result<()> {
    let key = if project { "project" } else { "thread" };
    let ids = rows(
        db,
        &format!("SELECT json_quote(id) FROM chat_worktrees WHERE {key}=?"),
        [id],
    )?;
    for id in ids {
        if let Some(tree) = Tree::find(db, "id", s(&id))? {
            ensure!(
                !matches!(tree.phase.as_str(), "adding" | "removing") && !tree.busy(app, db)?,
                "Finish the worktree operation first."
            );
        }
    }
    Ok(())
}
