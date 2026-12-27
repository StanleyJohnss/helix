//! Apply a source delta without checkout, reset, filters or a project index.
//! Conflicts leave the owner's file in place. Match the live preimage again
//! immediately before installation: an editor may have saved since safety.
use super::*;
use shadow::{Names, Reader, folded, ignore_case};
use snapshots::{Snapshot, Version};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::Component,
};

type Tree = BTreeMap<PathBuf, Entry>;

/// Git's ID of an empty file. Losing such a copy loses nothing.
const EMPTY: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

pub(super) fn validate(name: &Path) -> Result<()> {
    ensure!(
        !name.as_os_str().is_empty()
            && name.components().all(|c| {
                matches!(c, Component::Normal(part) if !part.eq_ignore_ascii_case(".git"))
            }),
        "Expected a project-relative source path outside .git"
    );
    Ok(())
}

struct Input<'a> {
    tree: &'a str,
    head: &'a Option<String>,
    skipped: &'a [String],
    ignored: &'a [String],
    rescue: Rescue,
    /// Target paths that `align` gave another spelling.
    respelled: HashSet<PathBuf>,
}

#[derive(Default)]
struct Changes {
    applied: Vec<PathBuf>,
    conflicts: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
    errors: Vec<Value>,
}

impl Changes {
    fn complete(&self) -> bool {
        self.conflicts.is_empty() && self.errors.is_empty()
    }
}

fn names(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Whether a selected file or folder covers this path. On a volume that ignores
/// case, a rename has two names for one file and needs both.
fn selected(selection: &[String], path: &Path, fold: bool) -> bool {
    selection.is_empty()
        || selection
            .iter()
            .any(|name| folded(path, fold).starts_with(folded(Path::new(name), fold)))
}

/// Give the folders in `tree` the spelling that they have in `current`. Without
/// this, a new spelling of a folder makes all its files look deleted and added.
pub(super) fn align(tree: Tree, current: &Tree, fold: bool) -> Tree {
    if !fold {
        return tree;
    }
    let mut dirs = HashMap::new();
    for dir in current.keys().filter_map(|name| name.parent()) {
        for dir in dir.ancestors() {
            dirs.entry(folded(dir, fold)).or_insert(dir);
        }
    }
    let spelled = |name: &Path| {
        // A deeper folder can be missing in `current`.
        name.ancestors().skip(1).find_map(|dir| {
            let known = dirs.get(&folded(dir, fold))?;
            Some(known.join(name.strip_prefix(dir).ok()?))
        })
    };
    let mut aligned = Tree::new();
    let mut other = Vec::new();
    for (name, entry) in tree {
        match spelled(&name) {
            Some(new) if new != name => other.push((new, entry)),
            _ => {
                aligned.insert(name, entry);
            }
        }
    }
    for (name, entry) in other {
        aligned.entry(name).or_insert(entry);
    }
    aligned
}

/// The names in an aligned tree that the original does not have.
fn respelled(original: &Tree, aligned: &Tree) -> HashSet<PathBuf> {
    let names = aligned.keys().filter(|name| !original.contains_key(*name));
    names.cloned().collect()
}

impl Workspace<'_> {
    // Apply just the command's delta to our previous base. If an earlier
    // owner edit overlaps it, leave the path on the live side instead of
    // claiming the entire observed file as a new command result.
    pub(super) fn project_edit(
        &self,
        before: &Entry,
        known: Option<&Entry>,
        after: Option<&Entry>,
    ) -> Result<Option<Entry>> {
        let (Some(expected), Some(after)) = (known, after) else {
            return Ok(known.cloned());
        };
        if before == after || expected == after {
            return Ok(known.cloned());
        }
        let mut reader = self.git.reader()?;
        let ours = Content {
            mode: expected.mode,
            bytes: reader.blob(&expected.oid)?,
        };
        let theirs = Content {
            mode: after.mode,
            bytes: reader.blob(&after.oid)?,
        };
        let Some(merged) = merge_file(&mut reader, before, &ours, theirs)? else {
            return Ok(known.cloned());
        };
        Ok(Some(Entry {
            mode: merged.mode,
            oid: self.git.store_blob(&merged.bytes)?,
        }))
    }

    /// Call this before a transfer writes anything. It can create an
    /// unreadable path again that a command has moved.
    pub(super) fn rescue(
        &self,
        root: &Path,
        target: &Snapshot,
        base: Option<&Snapshot>,
        remember: bool,
    ) -> Result<Rescue> {
        let fold = ignore_case(root)?;
        // A later baseline can have missed files that the target never held.
        let ids = rows(
            &self.app.db.lock(),
            "SELECT json_quote(id) FROM workspace_snapshots
             WHERE project=?1 AND fork IS NULL AND kind='baseline'
               AND metadata->'$.unreadable' IS NOT NULL
               AND rowid>=(SELECT min(rowid) FROM workspace_snapshots WHERE id IN (?2,?3))",
            params![self.project, target.id, base.map(|base| &base.id)],
        )?;
        let mut gaps: BTreeMap<String, Missed> = BTreeMap::new();
        for id in &ids {
            let version = self.snapshot(s(id))?;
            let Some(gap) = version.gap else {
                continue;
            };
            let moved = self.moved(root, &version.id, &gap, remember)?;
            if let Some(known) = gaps.get_mut(&version.tree) {
                known.at = known.at.max(gap.at);
                known.moved |= moved;
                continue;
            }
            // Only files that the target lacks can be deleted.
            let held = self.git.added(&target.tree, &version.tree)?;
            let held = held.iter().map(|name| folded(name, fold)).collect();
            let lacks = if fold {
                let names = self.git.added(&version.tree, &target.tree)?;
                names.iter().map(|name| folded(name, fold)).collect()
            } else {
                HashSet::new()
            };
            gaps.insert(
                version.tree,
                Missed {
                    at: gap.at,
                    moved,
                    held,
                    lacks,
                },
            );
        }
        // With another spelling, a name of the target can be asked for.
        let target = if fold && !gaps.is_empty() {
            let names = self.git.entries(&target.tree)?;
            names.keys().map(|name| folded(name, fold)).collect()
        } else {
            HashSet::new()
        };
        Ok(Rescue {
            fold,
            target,
            gaps: gaps.into_values().collect(),
        })
    }

    pub(super) fn apply(&self, a: &Value) -> Result<Value> {
        let id = self.fork_id(a)?;
        let fork = self.fork(id)?;
        let base = self.snapshot(&fork.base)?;
        let image = self.git.capture(&fork.path)?;
        let ignored = self.git.omissions(&image, Some(&base.tree))?;
        let incoming = Input {
            tree: &image.tree,
            head: &base.head,
            skipped: &image.skipped_large_files,
            ignored: &ignored,
            // A deletion in the fork is of a file that its base holds.
            rescue: Rescue::default(),
            respelled: HashSet::new(),
        };
        let mut result = self.integrate(&base, incoming, None, &files(a)?)?;
        result["fork"] = json!(id);
        Ok(result)
    }

    pub(super) fn restore(&self, id: &str, a: &Value) -> Result<Value> {
        let target = self.snapshot(id)?;
        // Resolve this before saving the safety version. The live copy is
        // one side of the merge, never its own common ancestor.
        let head = self.latest(None)?.context("No project baseline")?;
        let base = self.snapshot(&head)?;
        let incoming = Input {
            tree: &target.tree,
            head: &target.head,
            skipped: &target.skipped,
            ignored: &target.ignored,
            rescue: self.rescue(self.main(), &target, Some(&base), true)?,
            respelled: HashSet::new(),
        };
        let mut result = self.integrate(&base, incoming, Some(id), &files(a)?)?;
        result["id"] = json!(id);
        Ok(result)
    }

    fn integrate(
        &self,
        base: &Snapshot,
        mut incoming: Input<'_>,
        restore: Option<&str>,
        selection: &[String],
    ) -> Result<Value> {
        // Validate the project itself too. It may have been selected
        // inside an existing checkout's administrative directory.
        ensure!(
            !self
                .main()
                .iter()
                .any(|part| part.eq_ignore_ascii_case(".git")),
            "Cannot apply or restore sources inside .git"
        );
        let ancestor = if let Some(undo) = restore {
            self.expected(&base.tree, undo)?
        } else {
            self.git.entries(&base.tree)?
        };
        let target = self.git.entries(incoming.tree)?;
        self.current()?;
        let live = self.git.capture(self.main())?;
        let parent = self.latest(None)?;
        let safety = self.save(
            &live,
            Version {
                kind: "safety",
                fork: None,
                parent: parent.as_deref(),
                label: Some(if restore.is_some() {
                    "Before restore"
                } else {
                    "Before apply"
                }),
                metadata: &Value::Null,
            },
        )?;
        let safety_id = required(&safety, "id")?;
        let current = self.git.entries(&live.tree)?;
        let fold = ignore_case(self.main())?;
        let ancestor = align(ancestor, &current, fold);
        let original = target.clone();
        let target = align(target, &current, fold);
        incoming.respelled = respelled(&original, &target);
        // A background job or an editor can add changes for which there
        // is no recorded foreground edit. They stay on the live side.
        let mut preserved = BTreeSet::new();
        if restore.is_some() {
            for path in current.keys().chain(ancestor.keys()) {
                if ancestor.get(path) == target.get(path)
                    && current.get(path) != target.get(path)
                    && selected(selection, path, fold)
                {
                    preserved.insert(path.to_string_lossy());
                }
            }
        }
        let changes = self
            .transfer(
                self.main(),
                &ancestor,
                &current,
                &target,
                &incoming,
                Some((safety_id, selection)),
            )
            .with_context(|| format!("Merge interrupted. Safety snapshot {safety_id}"))?;
        // Record only our side, even when an apply merged in local edits.
        // A complete restore changes the model's checkpoint, not the
        // starting point of the task shown to the owner.
        let delta: BTreeMap<_, _> = changes
            .applied
            .iter()
            .map(|name| (name.clone(), target.get(name).cloned()))
            .collect();
        let mut turn = delta.clone();
        if !turn.is_empty() {
            let baseline = baseline_id(&self.app.db.lock(), &self.run.root_run)?
                .context("Missing task baseline")?;
            self.attribute(&ancestor, &mut turn, &baseline, edits::TURN)?;
        }
        self.app
            .transaction(|db| {
                db.execute(
                    "DELETE FROM workspace_edits WHERE owner=? AND safety=?",
                    params![self.run.root_run, safety_id],
                )?;
                self.record_edits(db, edits::TURN, &turn)?;
                if let Some(id) = restore
                    && selection.is_empty()
                    && changes.complete()
                    && changes.excluded.is_empty()
                {
                    self.set_head(db, id)
                } else {
                    self.record_edits(db, "", &delta)
                }
            })
            .with_context(|| format!("Could not record merge. Safety snapshot {safety_id}"))?;
        Ok(
            json!({"ok":changes.complete(),"safety_snapshot":safety_id,"base_snapshot":base.id,
            "files":names(&changes.applied),"conflicts":names(&changes.conflicts),
            "excluded":names(&changes.excluded),"preserved":preserved,"errors":changes.errors,
            "head_changed":*incoming.head!=live.head,"snapshot_head":incoming.head,"current_head":live.head,
            "skipped_large_files":incoming.skipped}),
        )
    }

    pub(super) fn overlay(&self, root: &Path, image: &Capture, target: &Snapshot) -> Result<()> {
        let current = self.git.entries(&image.tree)?;
        let target_files = self.git.entries(&target.tree)?;
        let incoming = Input {
            tree: &target.tree,
            head: &target.head,
            skipped: &target.skipped,
            ignored: &target.ignored,
            rescue: self.rescue(root, target, None, false)?,
            respelled: HashSet::new(),
        };
        let changed = self.transfer(root, &current, &current, &target_files, &incoming, None)?;
        ensure!(
            changed.complete(),
            "Cannot restore sources over local files. Conflicts {:?}. Errors {:?}",
            changed.conflicts,
            changed.errors
        );
        Ok(())
    }

    /// Returns applied, conflicting and failed paths.
    pub(super) fn transfer_detached(
        &self,
        root: &Path,
        base: &Tree,
        current: &Tree,
        target: &Tree,
        snapshot: &Snapshot,
    ) -> Result<(Vec<String>, Vec<String>, Vec<Value>)> {
        let fold = ignore_case(root)?;
        let base = align(base.clone(), current, fold);
        let aligned = align(target.clone(), current, fold);
        let incoming = Input {
            tree: &snapshot.tree,
            head: &snapshot.head,
            skipped: &snapshot.skipped,
            ignored: &snapshot.ignored,
            rescue: self.rescue(root, snapshot, None, true)?,
            respelled: respelled(target, &aligned),
        };
        let mut changes = self.transfer(root, &base, current, &aligned, &incoming, None)?;
        // Excluded paths were deliberately left alone, not restored.
        changes.conflicts.extend(changes.excluded);
        Ok((
            names(&changes.applied),
            names(&changes.conflicts),
            changes.errors,
        ))
    }

    fn transfer(
        &self,
        root: &Path,
        base: &Tree,
        current: &Tree,
        target: &Tree,
        incoming: &Input<'_>,
        transfer: Option<(&str, &[String])>,
    ) -> Result<Changes> {
        let selection = transfer.map_or(&[][..], |(_, files)| files);
        let mut changes = Changes::default();
        let fold = ignore_case(root)?;
        let delta: BTreeSet<_> = base
            .keys()
            .chain(target.keys())
            .filter(|p| base.get(*p) != target.get(*p))
            .filter(|p| selected(selection, p, fold))
            .cloned()
            .collect();
        let mut reader = self.git.reader()?;
        // Presence behind an ignore rule or a size threshold must never
        // look like an intentional deletion, even for a historical snapshot.
        let excluded: HashSet<_> = incoming
            .ignored
            .iter()
            .chain(incoming.skipped)
            .map(|name| folded(Path::new(name), fold))
            .collect();
        let additions: Vec<_> = delta
            .iter()
            .filter(|p| !current.contains_key(*p) && target.contains_key(*p))
            .cloned()
            .collect();
        let local = self.git.ignored(root, &additions)?;
        self.current()?;
        // Install additions before deletions. Two logical paths may name
        // the very same APFS entry after a case-only rename.
        let mut blocked = HashSet::new();
        let mut stuck = Vec::new();
        let mut removed: HashMap<_, Vec<&PathBuf>> = HashMap::new();
        // The files that lose each content. If a path does not get its content
        // back, one of them can be the only copy.
        let mut losing: HashMap<_, Vec<&PathBuf>> = HashMap::new();
        // Content that some file still has afterwards.
        let mut safe: HashSet<&str> = current
            .iter()
            .filter(|(name, entry)| !delta.contains(*name) || target.get(*name) == Some(*entry))
            .map(|(_, entry)| entry.oid.as_str())
            .collect();
        safe.insert(EMPTY);
        for name in &delta {
            validate(name)?;
            for parent in name.ancestors().skip(1) {
                if base.contains_key(parent) || target.contains_key(parent) {
                    // A directory/file exchange must not lose the directory's
                    // contents when a local config or an ignored file blocks it.
                    stuck.push(name.clone());
                    stuck.push(parent.to_owned());
                }
            }
            if let Some(old) = current.get(name)
                && target.get(name) != Some(old)
            {
                losing.entry(old.oid.as_str()).or_default().push(name);
                // A new spelling of its folder can put a file that a baseline
                // could not read in the place of another version.
                if target.contains_key(name)
                    && base.get(name) == Some(old)
                    && incoming.respelled.contains(name)
                    && incoming.rescue.covers(root, name)
                {
                    stuck.push(name.clone());
                }
                if !target.contains_key(name)
                    && let Ok(meta) = root.join(name).symlink_metadata()
                {
                    let file = (meta.dev(), meta.ino());
                    removed.entry(file).or_default().push(name);
                }
            }
        }
        // The deleted name of a file that a new name already opens.
        let mut renames = HashMap::new();
        let mut listed = Names::new(root);
        for name in &additions {
            let Ok(meta) = root.join(name).symlink_metadata() else {
                continue;
            };
            let Some(files) = removed.get(&(meta.dev(), meta.ino())) else {
                continue;
            };
            let same = |file: &&&PathBuf| folded(file, fold) == folded(name, fold);
            match (files.iter().find(same), &files[..]) {
                (Some(file), _) | (None, [file]) => {
                    // Find out before anything is written. A hard link has its
                    // own name and is another file.
                    if local.contains(name)
                        || base.get(*file) != current.get(*file)
                        || incoming.rescue.covers(root, file)
                        || listed.exists(name).unwrap_or(true)
                    {
                        stuck.push(name.clone());
                        stuck.push((*file).clone());
                    }
                    renames.insert(name.clone(), (*file).clone());
                }
                // Hard links do not say which name is the same.
                _ => {
                    stuck.push(name.clone());
                    stuck.extend(files.iter().map(|file| (*file).clone()));
                }
            }
        }
        // A path that stays as it is does not get its own content back.
        let mut keep = |blocked: &mut HashSet<PathBuf>,
                        done: &HashSet<PathBuf>,
                        safe: &HashSet<&str>,
                        path: PathBuf| {
            let mut pending = vec![path];
            while let Some(name) = pending.pop() {
                if done.contains(&name) || blocked.contains(&name) {
                    continue;
                }
                if let Some(new) = target.get(&name)
                    && current.get(&name) != Some(new)
                    && !safe.contains(new.oid.as_str())
                    && let Some(copies) = losing.remove(new.oid.as_str())
                {
                    pending.extend(copies.into_iter().cloned());
                }
                blocked.insert(name);
            }
        };
        let mut done = HashSet::new();
        for name in stuck {
            keep(&mut blocked, &done, &safe, name);
        }
        if let Some((safety, _)) = transfer {
            // Commit the intended paths first. Never replay on restart. If we
            // exit between rename and the receipt, restoring this safety ID
            // can still distinguish installed edits from later owner saves.
            let plan = delta
                .iter()
                .filter(|name| !blocked.contains(*name) && current.get(*name) != target.get(*name))
                .map(|name| (name.clone(), target.get(name).cloned()))
                .collect();
            self.app.transaction(|db| {
                self.run.check_effect(db)?;
                self.record_edits(db, safety, &plan)
            })?;
        }
        let mut ordered: Vec<_> = delta.iter().collect();
        // First what can fail and overwrites nothing, so that a failure can
        // still keep the copies. Deletions come last. FAT keeps the attributes
        // of "x" in "._x" and moves both together, so "._x" goes first.
        ordered.sort_by_key(|p| {
            let rank = match (current.get(*p), target.get(*p)) {
                (_, None) => 3,
                (None, new) => match renames.get(*p) {
                    Some(previous) if current.get(previous) != new => 2,
                    _ => 0,
                },
                (old, _) if old != base.get(*p) => 1,
                _ => 2,
            };
            let name = p.file_name().unwrap_or_default().as_bytes();
            (rank == 3, !name.starts_with(b"._"), rank)
        });
        for path in ordered {
            let name = path.clone();
            if done.contains(&name) {
                continue;
            }
            let old = current.get(&name);
            let new = target.get(&name);
            if blocked.contains(&name) {
                changes.conflicts.push(name);
                continue;
            }
            if old == new {
                continue;
            }
            // A new spelling of its folder can put such a file in the place of
            // another version, so replacing it needs the same care.
            let omitted = || {
                let name = folded(&name, fold);
                name.ancestors().any(|p| excluded.contains(p))
            };
            if new.is_none() && (incoming.rescue.covers(root, &name) || omitted()) {
                changes.excluded.push(name);
                continue;
            }
            if self.cancel.is_cancelled() {
                changes.errors.push(
                    json!({"error":"Merge cancelled. Check applied files before continuing."}),
                );
                break;
            }
            let mut write = || -> Result<bool> {
                let path = root.join(&name);
                helix_worker::check_install_path(&path)?;
                if local.contains(&name) || !prepare_parents(root, &name)? {
                    return Ok(false);
                }
                if let Some(previous) = renames.get(&name) {
                    let old = current.get(previous);
                    // A hard link has its own name and is another file.
                    if blocked.contains(previous) {
                        return Ok(false);
                    }
                    let before = content(&mut reader, old)?;
                    if !matches_file(&path, before.as_ref())? {
                        return Ok(false);
                    }
                    let previous_path = root.join(previous);
                    fs::rename(&previous_path, &path)?;
                    if old != new {
                        let next = content(&mut reader, new)?;
                        let result = install(&path, before.as_ref(), next.as_ref());
                        if !matches!(result, Ok(true)) {
                            let _ = fs::rename(&path, &previous_path);
                            return result;
                        }
                    }
                    done.insert(previous.clone());
                    changes.applied.push(previous.clone());
                    return Ok(true);
                }
                let ancestor = base.get(&name);
                let before = content(&mut reader, old)?;
                let next = content(&mut reader, new)?;
                let replacement = if old == ancestor {
                    next
                } else {
                    let (Some(ancestor), Some(ours), Some(theirs)) =
                        (ancestor, before.as_ref(), next)
                    else {
                        return Ok(false);
                    };
                    let Some(merged) = merge_file(&mut reader, ancestor, ours, theirs)? else {
                        return Ok(false);
                    };
                    Some(merged)
                };
                install(&path, before.as_ref(), replacement.as_ref())
            };
            let result = write();
            if matches!(result, Ok(true)) {
                // Let scripts/soak.py kill the fixture after the first write
                // and before the transfer receipt, even on a fast volume.
                #[cfg(feature = "fixture")]
                if self.app.fixture
                    && root == self.main()
                    && changes.applied.is_empty()
                    && let Some(socket) = std::env::var_os("HELIX_SOAK_TRANSFER")
                {
                    let mut gate = std::os::unix::net::UnixStream::connect(socket)?;
                    gate.set_read_timeout(Some(Duration::from_secs(15)))?;
                    gate.read_exact(&mut [0])?;
                }
                done.insert(name.clone());
                // A merge can have other content than the target.
                if let Some(new) = new
                    && (old.is_none() || old == base.get(&name))
                {
                    safe.insert(new.oid.as_str());
                }
            } else {
                keep(&mut blocked, &done, &safe, name.clone());
                if let Some(previous) = renames.get(&name) {
                    keep(&mut blocked, &done, &safe, previous.clone());
                }
            }
            match result {
                Ok(true) => changes.applied.push(name),
                Ok(false) => changes.conflicts.push(name),
                Err(error) => changes
                    .errors
                    .push(json!({"file":name.to_string_lossy(),"error":error.to_string()})),
            }
        }
        Ok(changes)
    }
}

/// What a partial baseline did not see.
struct Missed {
    /// When it was made, in milliseconds.
    at: i64,
    /// One of its unreadable paths was missing since.
    moved: bool,
    /// The files that it saw and the target lacks.
    held: HashSet<PathBuf>,
    /// The files that the target holds and it did not see. Empty if the
    /// folder tells names apart by case.
    lacks: HashSet<PathBuf>,
}

/// Files that may have come out of a path that a baseline could not read.
/// Deleting one could lose the owner's only copy.
#[derive(Default)]
pub(super) struct Rescue {
    fold: bool,
    target: HashSet<PathBuf>,
    gaps: Vec<Missed>,
}

impl Rescue {
    pub(super) fn covers(&self, root: &Path, name: &Path) -> bool {
        if self.gaps.is_empty() {
            return false;
        }
        // A move keeps the time of creation. An edit or a copy may not, but
        // then the unreadable path itself is often gone.
        let created = root
            .join(name)
            .symlink_metadata()
            .and_then(|meta| meta.created())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_millis() as i64);
        let name = folded(name, self.fold);
        // A new spelling of a file that the baseline saw is no other file.
        let shared = self.target.contains(&name);
        self.gaps.iter().any(|gap| {
            let seen = gap.held.contains(&name) || (shared && !gap.lacks.contains(&name));
            (gap.moved || created < gap.at) && !seen
        })
    }
}

#[derive(PartialEq)]
struct Content {
    mode: u32,
    bytes: Vec<u8>,
}

fn content(reader: &mut Reader, entry: Option<&Entry>) -> Result<Option<Content>> {
    entry
        .map(|e| {
            Ok(Content {
                mode: e.mode,
                bytes: reader.blob(&e.oid)?,
            })
        })
        .transpose()
}

fn merge_file(
    reader: &mut Reader,
    base: &Entry,
    ours: &Content,
    theirs: Content,
) -> Result<Option<Content>> {
    if [base.mode, ours.mode, theirs.mode].contains(&0o120000) {
        return Ok(None);
    }
    let original = reader.blob(&base.oid)?;
    // Content and executable-bit changes can come from different sides.
    let mode = if ours.mode == base.mode {
        theirs.mode
    } else {
        ours.mode
    };
    let bytes = if ours.bytes == original || ours.bytes == theirs.bytes {
        theirs.bytes
    } else if theirs.bytes == original {
        ours.bytes.clone()
    } else if let Some(bytes) = merge_lines(&original, &ours.bytes, &theirs.bytes) {
        bytes
    } else {
        return Ok(None);
    };
    Ok(Some(Content { mode, bytes }))
}

pub(super) fn merge_lines(base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    if [base, ours, theirs]
        .iter()
        .any(|data| data.contains(&0) || std::str::from_utf8(data).is_err())
    {
        return None;
    }
    if let Ok(merged) = diffy::merge_bytes(base, ours, theirs) {
        return Some(merged);
    }
    // Diff3 groups adjacent line replacements into one hunk. When both sides
    // only replaced lines in place, independent line edits still line up. An
    // equal line count is not enough, since a moved block keeps it too.
    let mut options = diffy::DiffOptions::new();
    options.set_context_len(0);
    // The last line of a file may have no line break.
    let name = |text: &'_ [u8]| text.strip_suffix(b"\n").unwrap_or(text).to_vec();
    let last = |text: &[u8]| {
        name(text)
            .rsplit(|b| *b == b'\n')
            .next()
            .map(<[u8]>::to_vec)
    };
    let in_place = |side: &[u8]| {
        // A break added to or taken from the same last line moves nothing.
        let mut side = side.to_vec();
        if last(&side) == last(base) && side.ends_with(b"\n") != base.ends_with(b"\n") {
            side = name(&side);
            if base.ends_with(b"\n") {
                side.push(b'\n');
            }
        }
        let patch = options.create_patch_bytes(base, &side);
        let (mut removed, mut added) = (HashSet::new(), HashSet::new());
        for line in patch.hunks().iter().flat_map(|hunk| hunk.lines()) {
            match line {
                diffy::Line::Delete(text) => removed.insert(name(text)),
                diffy::Line::Insert(text) => added.insert(name(text)),
                diffy::Line::Context(_) => false,
            };
        }
        // A line that was removed here and added there has moved.
        removed.is_disjoint(&added) && patch.hunks().iter().all(|h| h.old_range() == h.new_range())
    };
    if !in_place(ours) || !in_place(theirs) {
        return None;
    }
    let split = |b: &u8| *b == b'\n';
    let (mut a, mut b) = (ours.split_inclusive(split), theirs.split_inclusive(split));
    let mut merged = Vec::new();
    for original in base.split_inclusive(split) {
        let (left, right) = (a.next()?, b.next()?);
        merged.extend_from_slice(if left == original {
            right
        } else if right == original || left == right {
            left
        } else {
            return None;
        });
    }
    (a.next().is_none() && b.next().is_none()).then_some(merged)
}

fn prepare_parents(root: &Path, name: &Path) -> Result<bool> {
    let mut dir = root.to_owned();
    for part in name.parent().context("Missing parent")? {
        dir.push(part);
        match dir.symlink_metadata() {
            Ok(meta) if !meta.is_dir() => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&dir)?;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
            }
            Err(e) => return Err(e.into()),
            _ => (),
        }
    }
    Ok(true)
}

// Only the link itself is source content. Never follow it into another path
// (including an owner's .git directory), even when the link is dangling.
fn matches_file(path: &Path, expected: Option<&Content>) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(expected.is_none()),
        v => v?,
    };
    let Some(old) = expected else {
        return Ok(false);
    };
    if meta.is_symlink() {
        return Ok(old.mode == 0o120000 && fs::read_link(path)?.as_os_str().as_bytes() == old.bytes);
    }
    if !meta.is_file()
        || old.mode == 0o120000
        || meta.len() != old.bytes.len() as u64
        || (meta.permissions().mode() & 0o100 != 0) != (old.mode == 0o100755)
    {
        return Ok(false);
    }
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    let mut data = Vec::new();
    file.take(meta.len() + 1).read_to_end(&mut data)?;
    Ok(data == old.bytes)
}

fn rename(from: &Path, to: &Path, flags: u32) -> io::Result<()> {
    let src = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let dst = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL terminated and live for the call.
    if unsafe { libc::renamex_np(src.as_ptr(), dst.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// exFAT and HFS+ cannot exchange two files, and exFAT cannot refuse to
/// replace one.
fn unsupported(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL)
    )
}

/// Move a file to a free name.
fn place(from: &Path, to: &Path) -> io::Result<()> {
    match rename(from, to, libc::RENAME_EXCL) {
        Err(e) if unsupported(&e) => match to.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
            Err(e) => Err(e),
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        },
        v => v,
    }
}

fn install(path: &Path, before: Option<&Content>, next: Option<&Content>) -> Result<bool> {
    if !matches_file(path, before)? {
        return Ok(false);
    }
    let dir = tempfile::Builder::new()
        .prefix(".helix-")
        .tempdir_in(path.parent().context("Missing workspace file parent")?)?;
    let staged = dir.path().join("source");
    if let Some(new) = next {
        if new.mode == 0o120000 {
            symlink(OsStr::from_bytes(&new.bytes), &staged)?;
        } else {
            let mut file = File::create(&staged)?;
            file.write_all(&new.bytes)?;
            let mut mode = if before.is_some_and(|v| v.mode != 0o120000) {
                let old = File::options()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                    .open(path)?;
                // Preserve local Finder tags, extended attributes and ACLs
                // on content edits. Git only records the executable bit.
                // SAFETY: both descriptors are open and refer to regular files.
                if unsafe {
                    libc::fcopyfile(
                        old.as_raw_fd(),
                        file.as_raw_fd(),
                        std::ptr::null_mut(),
                        libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
                    )
                } != 0
                {
                    return Err(io::Error::last_os_error().into());
                }
                old.metadata()?.permissions().mode() & 0o777
            } else {
                0o644
            };
            if new.mode == 0o100755 {
                mode |= (mode & 0o444) >> 2;
            } else {
                mode &= !0o111;
            }
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.sync_all()?;
        }
    }
    if before.is_none() {
        // FAT moves "._source" along with "source" over the "._x" that was
        // just restored, so it has to hold the same attributes.
        let sidecar = |path: &Path| -> Result<PathBuf> {
            let mut name = OsStr::new("._").to_owned();
            name.push(path.file_name().context("Missing workspace filename")?);
            Ok(path.with_file_name(name))
        };
        let attributes = sidecar(path)?;
        if attributes.symlink_metadata().is_ok_and(|m| m.is_file()) {
            fs::write(sidecar(&staged)?, fs::read(attributes)?)?;
        }
        return match place(&staged, path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e.into()),
        };
    }
    // Atomically retain the displaced entry until we know it is exactly
    // the one seen by the safety snapshot. Never unlink a late save.
    let swapped = if next.is_some() {
        // Without an exchange only this check protects a late save.
        if !matches_file(path, before)? {
            return Ok(false);
        }
        match rename(&staged, path, libc::RENAME_SWAP) {
            Err(e) if unsupported(&e) => {
                fs::rename(&staged, path)?;
                return Ok(true);
            }
            // FAT reports success for an exchange but replaces the file.
            Ok(())
                if staged
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(true);
            }
            v => v,
        }
    } else {
        fs::rename(path, &staged)
    };
    match swapped {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(()) => (),
    }
    if matches_file(&staged, before).unwrap_or(false) {
        return Ok(true);
    }
    let keep = dir.keep();
    if matches_file(path, next)? {
        if next.is_some() {
            rename(&staged, path, libc::RENAME_SWAP)
        } else {
            place(&staged, path)
        }
        .with_context(|| format!("Concurrent save retained in {}", keep.display()))?;
        if next.is_none() || matches_file(&staged, next)? {
            if next.is_some() {
                fs::remove_file(&staged)?;
            }
            fs::remove_dir(&keep)?;
            return Ok(false);
        }
    }
    bail!("Concurrent save retained in {}", keep.display())
}

#[test]
#[ignore]
fn fuzz_merge_lines() {
    crate::fuzz::run(|seed, rng| {
        let base = b"project\nalpha\nshared\nbeta\nend\n";
        let side = rng.mutate(base);
        let other = rng.mutate(base);
        let valid = |data: &[u8]| !data.contains(&0) && std::str::from_utf8(data).is_ok();
        let expected = valid(&side).then_some(side.as_slice());
        assert_eq!(
            merge_lines(base, &side, base).as_deref(),
            expected,
            "seed {seed}"
        );
        assert_eq!(
            merge_lines(base, base, &side).as_deref(),
            expected,
            "seed {seed}"
        );
        if let Some(result) = merge_lines(base, &side, &other) {
            assert!(
                valid(&side) && valid(&other) && valid(&result),
                "seed {seed}"
            );
        }
        let left = format!("left {seed}\n");
        let right = format!("right {seed}\n");
        let a = [left.as_bytes(), &base[8..]].concat();
        let b = [&base[..base.len() - 4], right.as_bytes()].concat();
        let both = [left.as_bytes(), &base[8..base.len() - 4], right.as_bytes()].concat();
        assert_eq!(merge_lines(base, &a, &b), Some(both), "seed {seed}");
    });
}
