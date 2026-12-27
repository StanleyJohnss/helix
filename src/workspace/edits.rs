//! A mutable merge base for commands between explicit snapshots. A command
//! can edit arbitrary paths, including untracked files. Compare file identities
//! on either side and retain only the latest changed entries, never a tree,
//! history row or ref. A later save by the owner stays on the live side of
//! the three-way merge. Code Mode suspends observation during service calls.
use super::*;
use shadow::{Gaps, Names, covers, folded, ignore_case, readable};
use std::{collections::HashSet, ffi::OsStr, os::unix::fs::MetadataExt};

type Delta = BTreeMap<PathBuf, Option<Entry>>;

// The merge base column in workspace_edits normally holds the empty string
// (current checkpoint) or a safety UUID (interrupted transfer). Reserve this
// non-UUID key for the task's baseline, which survives manual checkpoints.
pub(super) const TURN: &str = "turn";

#[derive(PartialEq)]
struct Stamp {
    inode: u64,
    size: u64,
    mode: u32,
    change: (i64, i64),
}

pub struct Observation {
    stamps: BTreeMap<PathBuf, Stamp>,
    recent: BTreeMap<PathBuf, Entry>,
    /// Paths whose state before the command is unknown.
    gaps: Gaps,
    started: std::time::SystemTime,
}

impl Observation {
    fn read(ws: &Workspace<'_>) -> Result<(BTreeMap<PathBuf, Stamp>, Gaps)> {
        let root = ws.main();
        let mut stamps = BTreeMap::new();
        let (paths, mut gaps) = ws.git.paths(root)?;
        for path in paths {
            let meta = match fs::symlink_metadata(root.join(&path)) {
                Ok(meta) => meta,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    gaps.insert(path);
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if meta.is_file() || meta.is_symlink() {
                stamps.insert(
                    path,
                    Stamp {
                        inode: meta.ino(),
                        size: meta.size(),
                        mode: meta.mode(),
                        change: (meta.ctime(), meta.ctime_nsec()),
                    },
                );
            }
        }
        Ok((stamps, gaps))
    }

    /// The unreadable paths of this run's baseline. Notes if one is missing
    /// now, because anyone can create it again before the next look.
    fn gap(ws: &Workspace<'_>) -> Result<Option<snapshots::Gap>> {
        let id = baseline_id(&ws.app.db.lock(), &ws.run.id)?;
        let Some(id) = id else {
            return Ok(None);
        };
        let gap = ws.snapshot(&id)?.gap;
        if let Some(gap) = &gap {
            ws.moved(ws.main(), &id, gap, true)?;
        }
        Ok(gap)
    }

    /// Synchronous document and extension calls can edit the project
    /// without going through a shell or patch worker.
    pub async fn track(
        app: &App,
        r: &Run,
        cancel: &CancellationToken,
        edit: bool,
        operation: impl Future<Output = Result<Value>>,
    ) -> Result<Value> {
        if !edit {
            return operation.await;
        }
        baseline(app, r, cancel).await?;
        let before = Self::start(app, r, cancel).await?;
        let mut result = operation.await;
        if let Some(before) = before {
            let note = before
                .finish(app, r)
                .await
                .unwrap_or_else(|e| Some(format!("Could not record command edits. {e}")));
            if let (Ok(Value::Object(fields)), Some(note)) = (&mut result, note) {
                fields.insert("workspace_error".into(), json!(note));
            }
        }
        result
    }

    pub async fn start(app: &App, r: &Run, cancel: &CancellationToken) -> Result<Option<Self>> {
        if r.fork.is_some() || r.job.is_some() {
            return Ok(None);
        }
        serialized(app, r, cancel, |ws| {
            // Only paths whose inode changed since launch can have an
            // intervening owner edit. ctime filters the candidates. Actual
            // attribution uses three file versions, never timestamps.
            let started: i64 = ws.app.db.lock().query_row(
                "SELECT started FROM runs WHERE id=?",
                [&ws.run.root_run],
                |row| row.get(0),
            )?;
            let began = std::time::SystemTime::now();
            let (stamps, mut gaps) = Self::read(ws)?;
            // The baseline opened every file. Name those that are still closed.
            if let Some(gap) = Self::gap(ws)? {
                gaps.extend(gap.paths.into_iter().filter(|path| {
                    stamps.contains_key(path)
                        && readable(&ws.main().join(path))
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
                }));
            }
            let paths: Vec<_> = stamps
                .iter()
                .filter(|(_, v)| v.change.0 >= started)
                .map(|(p, _)| p.clone())
                .collect();
            let recent = if paths.is_empty() {
                BTreeMap::new()
            } else {
                ws.git.record(ws.main(), &paths, &mut gaps)?
            };
            Ok(Some(Self {
                stamps,
                recent,
                gaps,
                started: began,
            }))
        })
        .await
    }

    /// Returns a note if some paths could not be observed.
    pub async fn finish(self, app: &App, r: &Run) -> Result<Option<String>> {
        serialized(app, r, &app.shutdown, move |ws| {
            // First, because the rest can fail.
            Self::gap(ws)?;
            let (current, mut gaps) = Self::read(ws)?;
            // Without a version from before the command, an edit cannot be
            // told from the owner's. Such paths stay on the live side.
            let fold = ignore_case(ws.main())?;
            let unknown: Gaps = self
                .gaps
                .iter()
                .chain(&gaps)
                .map(|gap| folded(gap, fold))
                .collect();
            let known = |path: &Path| unknown.is_empty() || !covers(&unknown, &folded(path, fold));
            let changed: Vec<_> =
                current
                    .iter()
                    .filter(|(p, stamp)| self.stamps.get(*p) != Some(*stamp) && known(p))
                    // The command may have moved an older file out of a gap.
                    .filter(|(p, _)| {
                        self.gaps.is_empty()
                            || self.stamps.contains_key(*p)
                            || ws.main().join(p).symlink_metadata().is_ok_and(|meta| {
                                meta.created().is_ok_and(|time| time >= self.started)
                            })
                    })
                    .map(|(p, _)| p.to_owned())
                    .collect();
            let mut delta = BTreeMap::new();
            let mut hidden = Gaps::new();
            let mut names = Names::new(ws.main());
            for old in self
                .stamps
                .keys()
                .filter(|p| !current.contains_key(*p) && known(p))
            {
                // A changed .gitignore can hide a file that still exists.
                match names.exists(old) {
                    Ok(true) => (),
                    Ok(false) => {
                        delta.insert(old.clone(), None);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                        hidden.insert(old.clone());
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            gaps.extend(hidden);
            if !changed.is_empty() {
                delta.extend(
                    ws.git
                        .record(ws.main(), &changed, &mut gaps)?
                        .into_iter()
                        .map(|(p, e)| (p, Some(e))),
                );
            }
            if !delta.is_empty() {
                let head = ws.latest(None)?.context("Missing project baseline")?;
                let baseline = baseline_id(&ws.app.db.lock(), &ws.run.root_run)?
                    .context("Missing task baseline")?;
                // Usually the two bases match. A manual checkpoint can also
                // contain owner edits, so project the command separately then.
                let turn = if head == baseline {
                    None
                } else {
                    let mut turn = delta.clone();
                    ws.attribute(&self.recent, &mut turn, &baseline, TURN)?;
                    Some(turn)
                };
                ws.attribute(&self.recent, &mut delta, &head, "")?;
                ws.app.transaction(|db| {
                    ws.record_edits(db, "", &delta)?;
                    ws.record_edits(db, TURN, turn.as_ref().unwrap_or(&delta))
                })?;
            }
            gaps.extend(self.gaps);
            let names: Vec<_> = gaps
                .iter()
                .take(5)
                .map(|p| match p.to_string_lossy() {
                    name if name.is_empty() => ".".into(),
                    name => name,
                })
                .collect();
            Ok((!gaps.is_empty()).then(|| {
                format!(
                    "Undo does not cover {} unreadable paths: {}",
                    gaps.len(),
                    names.join(", ")
                )
            }))
        })
        .await
    }
}

impl Workspace<'_> {
    /// Project edits onto a known version so earlier changes by the owner
    /// do not appear in the task diff or get undone with the command.
    pub(super) fn attribute(
        &self,
        before: &BTreeMap<PathBuf, Entry>,
        delta: &mut Delta,
        baseline: &str,
        key: &str,
    ) -> Result<()> {
        let fold = ignore_case(self.main())?;
        // The versions can spell a path in another way than the folder.
        let recent: HashMap<_, _> = before
            .iter()
            .map(|(path, entry)| (folded(path, fold), entry))
            .collect();
        if !delta.keys().any(|p| recent.contains_key(&folded(p, fold))) {
            return Ok(());
        }
        let entries = self.git.entries(&self.snapshot(baseline)?.tree)?;
        let known: HashMap<_, _> = self
            .overlay_edits(entries, key, key)?
            .into_iter()
            .map(|(path, entry)| (folded(&path, fold), entry))
            .collect();
        let present: HashSet<_> = delta
            .iter()
            .filter(|(_, result)| result.is_some())
            .map(|(path, _)| folded(path, fold))
            .collect();
        for (path, result) in delta {
            let path = folded(path, fold);
            // The new spelling of a renamed file has the edit.
            if result.is_none() && present.contains(&path) {
                continue;
            }
            if let Some(prior) = recent.get(&path)
                && Some(*prior) != known.get(&path)
            {
                *result = self.project_edit(prior, known.get(&path), result.as_ref())?;
            }
        }
        Ok(())
    }

    pub(super) fn record_edits(
        &self,
        db: &Connection,
        safety: &str,
        delta: &BTreeMap<PathBuf, Option<Entry>>,
    ) -> Result<()> {
        if find(
            db,
            "SELECT id FROM runs WHERE id=? AND status IN ('ready','running','paused','waiting')",
            [&self.run.root_run],
        )?
        .is_none()
        {
            return Ok(());
        }
        // Older rows can have another spelling of the same path.
        if ignore_case(self.main())? {
            let paths: HashSet<_> = delta.keys().map(|path| folded(path, true)).collect();
            let mut rows =
                db.prepare("SELECT path FROM workspace_edits WHERE owner=? AND safety=?")?;
            let known = rows
                .query_map(params![self.run.root_run, safety], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<Vec<u8>>>>()?;
            for path in known {
                if paths.contains(&folded(Path::new(OsStr::from_bytes(&path)), true)) {
                    db.execute(
                        "DELETE FROM workspace_edits WHERE owner=? AND safety=? AND path=?",
                        params![self.run.root_run, safety, path],
                    )?;
                }
            }
        }
        let mut statement = db.prepare(
            "INSERT OR REPLACE INTO workspace_edits(owner,path,mode,oid,safety) VALUES(?,?,?,?,?)",
        )?;
        for (path, entry) in delta {
            statement.execute(params![
                self.run.root_run,
                path.as_os_str().as_bytes(),
                entry.as_ref().map(|e| e.mode),
                entry.as_ref().map(|e| &e.oid),
                safety
            ])?;
        }
        Ok(())
    }

    pub(super) fn expected(&self, tree: &str, undo: &str) -> Result<BTreeMap<PathBuf, Entry>> {
        self.overlay_edits(self.git.entries(tree)?, "", undo)
    }

    pub(super) fn overlay_edits(
        &self,
        mut entries: BTreeMap<PathBuf, Entry>,
        key: &str,
        undo: &str,
    ) -> Result<BTreeMap<PathBuf, Entry>> {
        let fold = ignore_case(self.main())?;
        let mut names: HashMap<_, _> = if fold {
            let names = entries.keys();
            names
                .map(|name| (folded(name, fold), name.clone()))
                .collect()
        } else {
            HashMap::new()
        };
        let db = self.app.db.lock();
        // A rename that changes only the spelling removes and adds one file.
        let mut statement = db.prepare(
            "SELECT path,mode,oid FROM workspace_edits WHERE owner=? AND safety IN (?,?)
             ORDER BY safety,oid IS NOT NULL",
        )?;
        let mut rows = statement.query(params![self.run.root_run, key, undo])?;
        while let Some(row) = rows.next()? {
            let path = PathBuf::from(OsStr::from_bytes(row.get_ref(0)?.as_blob()?));
            if fold && let Some(name) = names.remove(&folded(&path, fold)) {
                entries.remove(&name);
            }
            if let Some(oid) = row.get(2)? {
                if fold {
                    names.insert(folded(&path, fold), path.clone());
                }
                entries.insert(
                    path,
                    Entry {
                        oid,
                        mode: row.get(1)?,
                    },
                );
            } else {
                entries.remove(&path);
            }
        }
        Ok(entries)
    }
}
