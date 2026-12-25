//! Return a project folder to a snapshot after its runs have ended. Preview
//! lists every path that differs, a safety snapshot precedes the write, and
//! undo merges that safety version back three ways.
use super::*;
use shadow::{folded, ignore_case};
use snapshots::Version;

/// One path that differs from the target version.
#[derive(serde::Serialize)]
pub struct Difference {
    pub path: String,
    /// `modified`, `deleted` (will be removed) or `recreated`
    pub change: &'static str,
}

impl Workspace<'_> {
    fn differences(&self, target: &str) -> Result<Vec<Difference>> {
        let live = self.git.capture(self.main())?;
        let target = self.snapshot(target)?;
        let current = self.git.entries(&live.tree)?;
        let wanted = self.git.entries(&target.tree)?;
        let fold = ignore_case(self.main())?;
        let wanted = merge::align(wanted, &current, fold);
        let mut omitted: BTreeSet<PathBuf> = target
            .ignored
            .iter()
            .map(|p| folded(Path::new(p), fold))
            .collect();
        omitted.extend(target.skipped.iter().map(|p| folded(Path::new(p), fold)));
        let rescue = self.rescue(self.main(), &target, None, false)?;
        Ok(current
            .keys()
            .chain(wanted.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|p| current.get(*p) != wanted.get(*p))
            .filter(|p| {
                wanted.contains_key(*p)
                    || !folded(p, fold).ancestors().any(|dir| omitted.contains(dir))
            })
            .filter(|p| wanted.contains_key(*p) || !rescue.covers(self.main(), p))
            .map(|p| Difference {
                path: p.to_string_lossy().into_owned(),
                change: match (current.contains_key(p), wanted.contains_key(p)) {
                    (true, true) => "modified",
                    (true, false) => "deleted",
                    _ => "recreated",
                },
            })
            .collect())
    }

    /// Write `to` over `paths`, merging three ways from `from`. Without `from`
    /// the current folder is the base, so `to` replaces it.
    fn revert(
        &self,
        from: Option<&str>,
        to: &str,
        paths: &[String],
        before_write: impl FnOnce(&Connection, &str) -> Result<()>,
    ) -> Result<Value> {
        let goal = self.snapshot(to)?;
        let live = self.git.capture(self.main())?;
        let parent = self.latest(None)?;
        let safety = self.save(
            &live,
            Version {
                kind: "safety",
                fork: None,
                parent: parent.as_deref(),
                label: Some("Before rewind"),
                metadata: &Value::Null,
            },
        )?;
        let safety_id = required(&safety, "id")?.to_owned();
        let current = self.git.entries(&live.tree)?;
        let target = self.git.entries(&goal.tree)?;
        let base = match from {
            Some(id) => self.git.entries(&self.snapshot(id)?.tree)?,
            None => current.clone(),
        };
        // The paths can have another spelling than the versions.
        let fold = ignore_case(self.main())?;
        let paths: BTreeSet<_> = paths.iter().map(|p| folded(Path::new(p), fold)).collect();
        let chosen = |tree: &BTreeMap<PathBuf, Entry>| {
            tree.iter()
                .filter(|(path, _)| paths.contains(&folded(path, fold)))
                .map(|(path, entry)| (path.clone(), entry.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let (base, wanted) = (chosen(&base), chosen(&target));
        // Keep both ends until the owner undoes or deletes the chat. Pins of
        // rewinds are 2, so releasing them never touches a pin set by hand.
        // The caller records the safety snapshot before anything changes.
        self.app.transaction(|db| {
            db.execute(
                "UPDATE workspace_snapshots SET pinned=2 WHERE id IN (?1,?2) AND NOT pinned",
                params![safety_id, to],
            )?;
            before_write(db, &safety_id)
        })?;
        let changes = self
            .transfer_detached(self.main(), &base, &current, &wanted, &goal)
            .with_context(|| format!("Restore interrupted. Safety snapshot {safety_id}"))?;
        Ok(json!({"safety":safety_id,"files":changes.0,"conflicts":changes.1,"errors":changes.2}))
    }
}

async fn detached<T: Send + 'static>(
    app: &App,
    run: &Run,
    operation: impl FnOnce(&Workspace<'_>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let cancel = app.shutdown.child_token();
    serialized(app, run, &cancel, |ws| {
        operation(&Workspace {
            app: ws.app,
            run: ws.run,
            project: ws.project,
            git: ws.git.clone(),
            cancel: ws.cancel,
            detached: true,
        })
    })
    .await
}

pub async fn differences(app: &App, run: &Run, target: String) -> Result<Vec<Difference>> {
    detached(app, run, move |ws| ws.differences(&target)).await
}

pub async fn revert(
    app: &App,
    run: &Run,
    from: Option<String>,
    to: String,
    paths: Vec<String>,
    before_write: impl FnOnce(&Connection, &str) -> Result<()> + Send + 'static,
) -> Result<Value> {
    detached(app, run, move |ws| {
        ws.revert(from.as_deref(), &to, &paths, before_write)
    })
    .await
}
