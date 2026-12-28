use super::*;
use snapshots::{Snapshot, Version};

pub(super) struct Fork {
    pub path: PathBuf,
    pub identity: String,
    pub base: String,
}

// A foreground command has no jobs row. A shared lease also covers the gap
// between selecting a directory, queueing a job and starting its process.
pub struct Selection {
    pub run: Run,
    _lease: Option<File>,
}

impl Selection {
    pub fn new(app: &App, run: &Run, args: &Value) -> Result<Self> {
        git::worktree::verify_run(&app.db.lock(), run)?;
        let mut selected = run.clone();
        let id = optional(args, "fork")?.or(run.fork.as_deref());
        let lease = if let Some(folder) = optional(args, "folder")? {
            ensure!(args["fork"].is_null(), "Choose a folder or a fork");
            selected.cwd = folders::resolve(&app.db.lock(), run, folder)?;
            selected.folder = Some(folder.to_owned());
            selected.fork = None;
            None
        } else if let Some(id) = id {
            let project = project(&app.db.lock(), run)?;
            let fork = lookup(app, &project, id)?;
            let lease = File::open(&fork.path)?;
            lease.try_lock_shared().context("Fork is being discarded")?;
            apfs::verify(&fork.path, &fork.identity)?;
            selected.folder = None;
            selected.cwd = fork.path;
            selected.fork = Some(id.to_owned());
            app.db.lock().execute(
                "UPDATE workspace_forks SET touched=? WHERE id=?",
                params![now(), id],
            )?;
            Some(lease)
        } else {
            None
        };
        Ok(Self {
            run: selected,
            _lease: lease,
        })
    }
}

pub(super) fn lookup(app: &Service, project: &str, id: &str) -> Result<Fork> {
    let (identity, base) = app.db.lock().query_row(
        "SELECT identity,base_snapshot FROM workspace_forks WHERE project=? AND id=? AND discarded IS NULL AND pending IS NULL",
        params![project,id], |row| Ok((row.get::<_,String>(0)?,row.get(1)?)),
    ).optional()?.context("Unknown or discarded fork in this project")?;
    let path = app.root.join("forks.noindex").join(id).join("workspace");
    apfs::verify(&path, &identity)?;
    Ok(Fork {
        path,
        identity,
        base,
    })
}

impl Workspace<'_> {
    pub(super) fn fork(&self, id: &str) -> Result<Fork> {
        lookup(self.app, self.project, id)
    }

    pub(super) fn create_fork(
        &self,
        from: Option<&str>,
        agent: Option<&str>,
        snapshot_only: bool,
        publish: impl FnOnce(&Connection, Value, Option<usize>) -> Result<Value>,
    ) -> Result<Value> {
        let (source, target) = match from {
            Some(id)
                if !snapshot_only
                    && find(
                        &self.app.db.lock(),
                        "SELECT id FROM workspace_forks WHERE project=? AND id=?",
                        params![self.project, id],
                    )?
                    .is_some() =>
            {
                (Some(id), None)
            }
            Some(id) => (None, Some(self.snapshot(id)?)),
            None => (self.run.fork.as_deref(), None),
        };
        let original = source.map(|id| self.fork(id)).transpose()?;
        let root = original.as_ref().map_or(self.main(), |f| &f.path);
        let dir = self.app.root.join("forks.noindex");
        fs::create_dir_all(&dir)?;
        ensure!(dir.canonicalize()? == dir, "Fork folder changed");
        let id = uuid();
        let allocation = dir.join(&id);
        let path = allocation.join("workspace");
        self.current()?;
        // Register the empty parent first. Even a crash immediately after
        // clonefile leaves an identifiable allocation for recovery.
        fs::create_dir(&allocation)?;
        let token = apfs::identify(&allocation)?;
        let reserved = self.app.db.lock().execute(
            "INSERT INTO workspace_forks(id,project,identity,run,agent,created,touched,pending)
                VALUES(?1,?2,?3,?4,?5,?6,?6,'clone')",
            params![id, self.project, token, self.run.id, agent, now()],
        );
        if let Err(error) = reserved {
            let _ = fs::remove_dir(allocation);
            return Err(error.into());
        }
        let result = (|| {
            let identity = apfs::clone(root, &path)?;
            // Measure the clone itself: an editor can save to the source while
            // clonefile is running. Its clean tree is the base for future diffs.
            let image = self.git.capture(&path)?;
            let base = if let Some(snapshot) = target {
                self.overlay(&path, &image, &snapshot)?;
                snapshot.id
            } else {
                self.fork_base(source, &image)?
            };
            self.current()?;
            // The owner's limit may have changed while copying the folder.
            let settings = agent.map(|_| config::snapshot(&self.app.root));
            self.app.transaction(|db| {
                self.run.check(db)?;
                ensure!(
                    db.execute(
                        "UPDATE workspace_forks SET identity=?,base_snapshot=?,pending=NULL
                    WHERE id=? AND pending='clone'",
                        params![identity, base, id]
                    )? == 1,
                    "Fork allocation changed"
                );
                // Publishing an agent and its fork is one transaction. A late
                // admission failure leaves a pending clone for the cleanup below.
                let limit = settings
                    .map(|(_publication, value)| value.map(|c| c.max_subagents))
                    .transpose()?;
                publish(
                    db,
                    json!({"fork":id,"path":path,"base_snapshot":base}),
                    limit,
                )
            })
        })();
        if result.is_err() {
            cleanup(self.app, &id, "clone", &token).context("Could not remove incomplete fork")?;
        }
        result
    }

    fn fork_base(&self, source: Option<&str>, image: &Capture) -> Result<String> {
        let parent = self.latest(source)?;
        if let Some(id) = &parent {
            let base = self.snapshot(id)?;
            if base.tree == image.tree
                && base.head == image.head
                && base.skipped == image.skipped_large_files
                && base.ignored == image.ignored
            {
                return Ok(id.clone());
            }
        }
        let base = self.save(
            image,
            Version {
                kind: "base",
                fork: source,
                parent: parent.as_deref(),
                label: None,
                metadata: &Value::Null,
            },
        )?;
        Ok(required(&base, "id")?.to_owned())
    }

    pub(super) fn forks(&self) -> Result<Value> {
        let mut list = rows(&self.app.db.lock(),
            "SELECT json_object('fork',f.id,'run',f.run,'agent',f.agent,'base_snapshot',f.base_snapshot,'created',f.created,
              'status',CASE WHEN EXISTS(SELECT 1 FROM runs r WHERE (r.fork=f.id OR r.id=coalesce(f.agent,f.run))
                  AND (r.status IN ('ready','running','waiting','paused') OR r.fork_pending))
                  OR EXISTS(SELECT 1 FROM jobs WHERE fork=f.id AND status IN ('queued','running'))
                  THEN 'active' ELSE 'completed' END)
             FROM workspace_forks f WHERE f.project=? AND f.discarded IS NULL AND f.pending IS NULL ORDER BY f.rowid",
             [self.project])?;
        for item in &mut list {
            let id = required(item, "fork")?.to_owned();
            item["path"] = json!(
                self.app
                    .root
                    .join("forks.noindex")
                    .join(&id)
                    .join("workspace")
            );
            match self.fork(&id).and_then(|f| apfs::size(&f.path)) {
                Ok(size) => item["size_bytes"] = json!(size),
                Err(e) => item["error"] = json!(e.to_string()),
            }
        }
        Ok(json!({"forks":list}))
    }

    pub(super) fn fork_id<'a>(&'a self, a: &'a Value) -> Result<&'a str> {
        optional(a, "fork")?
            .or(self.run.fork.as_deref())
            .context("Missing fork")
    }

    pub(super) fn fork_diff(&self, a: &Value) -> Result<Value> {
        let to = optional(a, "to")?;
        let right = self.fork(match to {
            Some(id) => id,
            None => self.fork_id(a)?,
        })?;
        let from = optional(a, "from")?.or(if to.is_some() {
            optional(a, "fork")?
        } else {
            None
        });
        let left = if let Some(id) = from {
            self.git.capture(&self.fork(id)?.path)?.tree
        } else {
            self.snapshot(&right.base)?.tree
        };
        let image = self.git.capture(&right.path)?;
        let mut result = self.diff(&left, &image.tree, a)?;
        result["skipped_large_files"] = json!(image.skipped_large_files);
        Ok(result)
    }

    pub(super) fn discard(&self, id: &str) -> Result<Value> {
        let fork = self.fork(id)?;
        self.current()?;
        remove(self.app, id, &fork)?;
        Ok(json!({"fork":id,"discarded":true}))
    }
}

pub(super) fn remove(app: &App, id: &str, fork: &Fork) -> Result<()> {
    let lease = File::open(&fork.path)?;
    lease
        .try_lock()
        .context("Fork is in use by an active command or job")?;
    let busy: bool = app.db.lock().query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE fork=?1 AND (status IN ('running','waiting','ready','paused') OR fork_pending))
             OR EXISTS(SELECT 1 FROM jobs WHERE fork=?1 AND status IN ('queued','running'))
             OR EXISTS(SELECT 1 FROM workspace_forks f JOIN runs r ON r.id=f.run
                 WHERE f.id=?1 AND f.agent IS NOT NULL AND r.status IN ('running','ready','waiting','paused')
                 AND NOT EXISTS(SELECT 1 FROM runs WHERE id=f.agent))", [id], |row| row.get(0))?;
    ensure!(!busy, "Fork is in use by an active agent or job");
    let closing = app.extensions.lock().release_project(&fork.path);
    tokio::runtime::Handle::current().block_on(closing);
    app.db.lock().execute(
        "UPDATE workspace_forks SET pending='discard' WHERE id=?",
        [id],
    )?;
    cleanup(app, id, "discard", &fork.identity)
}

// Retry only an already recorded teardown. Never adopt a replaced directory
// or infer permission to delete a fork just because its owner is absent.
fn cleanup(app: &App, id: &str, pending: &str, identity: &str) -> Result<()> {
    let allocation = app.root.join("forks.noindex").join(id);
    let path = if pending == "clone" {
        allocation.clone()
    } else {
        allocation.join("workspace")
    };
    match path.symlink_metadata() {
        Ok(_) => apfs::remove(&path, identity)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    if pending == "clone" {
        app.db.lock().execute(
            "DELETE FROM workspace_forks WHERE id=? AND pending='clone'",
            [id],
        )?;
    } else {
        let _ = fs::remove_dir(allocation);
        app.db.lock().execute(
            "UPDATE workspace_forks SET discarded=?,pending=NULL WHERE id=? AND pending='discard'",
            params![now(), id],
        )?;
    }
    Ok(())
}

pub(super) fn recover(app: &App) -> Result<()> {
    let pending = rows(
        &app.db.lock(),
        "SELECT json_array(project,id) FROM workspace_forks WHERE pending IS NOT NULL",
        [],
    )?;
    for row in pending {
        let id = s(&row[1]);
        let gate = app.workspaces.gate(s(&row[0]));
        if let Ok(_guard) = gate.try_lock() {
            let state = app.db.lock().query_row(
                "SELECT pending,identity FROM workspace_forks WHERE id=? AND pending IS NOT NULL",
                [id], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).optional()?;
            if let Some((pending, identity)) = state
                && cleanup(app, id, &pending, &identity).is_err()
            {
                eprintln!("An unfinished workspace operation could not be cleaned up.");
            }
        }
    }
    Ok(())
}

impl Workspace<'_> {
    fn final_result(&self, fork: &str) -> Result<Value> {
        let target = self.fork(fork)?;
        let base: Snapshot = self.snapshot(&target.base)?;
        // The snapshot may already be durable when a crash interrupts
        // delivery to the parent. Reuse it even if the fork has since changed.
        let saved = find(
            &self.app.db.lock(),
            "SELECT id FROM workspace_snapshots WHERE run=? AND kind='result' AND result_revision=?",
            params![self.run.id, self.run.revision],
        )?;
        let saved = if let Some(id) = saved {
            self.snapshot(&id)?
        } else {
            let image = self.git.capture(&target.path)?;
            let parent = self.latest(Some(fork))?;
            let receipt = self.save(
                &image,
                Version {
                    kind: "result",
                    fork: Some(fork),
                    parent: parent.as_deref(),
                    label: None,
                    metadata: &Value::Null,
                },
            )?;
            self.snapshot(required(&receipt, "id")?)?
        };
        let mut result = self.git.diff(Some(&base.tree), &saved.tree, &[], false)?;
        result["base_snapshot"] = json!(target.base);
        result["result_snapshot"] = json!(saved.id);
        result["skipped_large_files"] = json!(saved.skipped);
        Ok(result)
    }
}

// A terminal forked child's receipt remains outstanding until the result
// snapshot is durable. After a restart the dispatcher resumes this step.
pub async fn publish(app: &App, id: &str) -> Result<()> {
    let run = Run::get(&app.db.lock(), id)?;
    let fork = run.fork.clone().context("Missing agent fork")?;
    let mut details = match serialized(app, &run, &app.shutdown, move |ws| ws.final_result(&fork))
        .await
    {
        Ok(result) => result,
        Err(e) if !app.shutdown.is_cancelled() => {
            let base = find(
                &app.db.lock(),
                "SELECT base_snapshot FROM workspace_forks WHERE id=? AND base_snapshot IS NOT NULL",
                [run.fork.as_deref()],
            )?;
            json!({"snapshot_error":e.to_string(),"base_snapshot":base,"result_snapshot":null})
        }
        Err(e) => return Err(e),
    };
    details["fork"] = json!(run.fork);
    runtime::settle(app, |db| {
        if db.execute(
            "UPDATE runs SET fork_pending=0 WHERE id=? AND fork_pending",
            [id],
        )? == 1
        {
            store::child_result(db, id, details.clone())?;
        }
        Ok(())
    })
    .await
}
