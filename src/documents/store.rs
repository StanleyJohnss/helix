//! `documents/<id>/`: `state.json` with versions and comments, `blobs/<sha256>`
//! with contents. Every read and change of one document happens under its lock.
use crate::*;
use helix_documents::Kind;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    sync::Weak,
};

const MAX_VERSIONS: usize = 100;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// The author of a version rebuilt from a kept copy after the history was lost.
const RECOVERED: &str = "recovered";
const UNKNOWN: &str = "Recovered copy; order, time and author unknown";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub path: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    /// A newer build may know more kinds. The file tells it again.
    #[serde(deserialize_with = "known")]
    pub kind: Option<Kind>,
    /// When the document was last opened or created, for the recent list.
    pub seen: i64,
    pub next: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<String>,
    /// The newest version is recorded but the file may not hold it yet.
    pub writing: bool,
    pub versions: Vec<Version>,
    pub comments: Vec<Value>,
    /// The history was rebuilt and the file's contents have no place in it yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unplaced: bool,
    /// What the owner has yet to be told about a rebuilt history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

fn known<'de, D: serde::Deserializer<'de>>(
    source: D,
) -> std::result::Result<Option<Kind>, D::Error> {
    Ok(Kind::deserialize(Value::deserialize(source)?).ok())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub id: String,
    pub at: i64,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    pub digest: String,
    pub bytes: u64,
}

#[derive(Clone, Default)]
pub struct Stamp {
    pub author: &'static str,
    pub note: Option<String>,
    pub run: Option<String>,
    pub thread: Option<String>,
}

impl Stamp {
    pub fn outside() -> Self {
        Self {
            author: "outside",
            ..Self::default()
        }
    }
}

#[cfg(test)]
pub type Hook = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Documents {
    locks: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    pub max_versions: std::sync::atomic::AtomicUsize,
    pub max_bytes: std::sync::atomic::AtomicU64,
    pub helper: Mutex<Option<PathBuf>>,
    /// Lets a test act at an exact point, where another program could.
    #[cfg(test)]
    pub hook: Mutex<Option<Hook>>,
    pub solids: super::solid::Solids,
    pub data: super::data::Data,
    /// What each chat last read of a file: (thread, path) to digest.
    read: Mutex<HashMap<(String, PathBuf), String>>,
}

impl Default for Documents {
    fn default() -> Self {
        Self {
            locks: Mutex::default(),
            max_versions: MAX_VERSIONS.into(),
            max_bytes: MAX_BYTES.into(),
            helper: Mutex::default(),
            #[cfg(test)]
            hook: Mutex::default(),
            solids: Default::default(),
            data: Default::default(),
            read: Mutex::default(),
        }
    }
}

impl Documents {
    pub fn reach(&self, _point: &str) {
        #[cfg(test)]
        {
            let hook = self.hook.lock().clone();
            if let Some(hook) = hook {
                hook(_point);
            }
        }
    }

    /// Remember what a chat has seen. True when it saw something else before.
    pub fn saw(&self, thread: &str, path: &Path, digest: &str) -> bool {
        let mut read = self.read.lock();
        // A forgotten file only has to be read again.
        if read.len() >= 4096 {
            read.clear();
        }
        read.insert((thread.to_owned(), path.to_owned()), digest.to_owned())
            .is_some_and(|before| before != digest)
    }

    pub fn seen(&self, thread: &str, path: &Path) -> Option<String> {
        let key = (thread.to_owned(), path.to_owned());
        self.read.lock().get(&key).cloned()
    }

    fn lock(&self, id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock();
        if let Some(lock) = locks.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(Mutex::new(()));
        locks.insert(id.to_owned(), Arc::downgrade(&lock));
        lock
    }
}

/// Where a document or web page keeps its state.
pub fn id(key: &[u8]) -> String {
    digest(key)[..32].to_owned()
}

pub fn path_id(path: &Path) -> String {
    id(path.as_os_str().as_bytes())
}

pub fn folder(root: &Path, id: &str) -> PathBuf {
    root.join("documents").join(id)
}

pub fn private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

/// Readers see the old or the new file, never a part of one.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing folder")?;
    private_dir(parent)?;
    let mut temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o600))
        .tempfile_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

pub struct Doc {
    pub dir: PathBuf,
    pub state: State,
}

impl Doc {
    pub fn load(documents: &Documents, dir: PathBuf) -> Result<Self> {
        match read_state(&dir)? {
            Ok(state) => Ok(Self { dir, state }),
            Err(_) => Self::recover(documents, dir),
        }
    }

    /// Rebuild a damaged history from the copies that are still whole. A copy
    /// is named by the digest of its contents, which proves what it holds and
    /// nothing about when, by whom or in what order it was made.
    fn recover(documents: &Documents, dir: PathBuf) -> Result<Self> {
        // Another process may be doing the same.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(dir.join("recover.lock"))?;
        documents.reach("recover:locking");
        lock.lock()?;
        let damaged = match read_state(&dir)? {
            Ok(state) => return Ok(Self { dir, state }),
            Err(damaged) => damaged,
        };
        // The damaged file stays in place until its successor replaces it, so
        // a crash here only starts this over.
        let aside = keep_aside(&dir, &damaged)?;
        documents.reach("recover:kept");
        let (versions, broken) = surviving(&dir.join("blobs"))?;
        // Only the versions may be unusable. The rest is carried over.
        let old = serde_json::from_slice::<Value>(&damaged).unwrap_or_default();
        let text = |key: &str| old[key].as_str().map(str::to_owned);
        let comments = old["comments"].as_array();
        let mut notice = format!(
            "The saved history of this document was damaged. Helix rebuilt it from {} kept {}. \
             Their order, times and authors are unknown. {} The damaged file is kept at {}.",
            versions.len(),
            if versions.len() == 1 {
                "copy"
            } else {
                "copies"
            },
            if comments.is_some() {
                "Comments were kept; review marks were not recovered."
            } else {
                "Comments and review marks were not recovered."
            },
            aside.display()
        );
        if broken > 0 {
            notice.push_str(&format!(
                " {broken} damaged {} not listed.",
                if broken == 1 { "copy is" } else { "copies are" }
            ));
        }
        let doc = Self {
            state: State {
                versions,
                // New ids must not repeat those the lost history handed out,
                // even if the clock has been set back since.
                next: (chrono::Utc::now().timestamp_millis().max(0) as u64).max(counter(&damaged)),
                path: text("path"),
                url: text("url"),
                title: text("title"),
                comments: comments.map_or_else(Vec::new, |list| {
                    list.iter().filter(|c| c.is_object()).cloned().collect()
                }),
                unplaced: true,
                notice: Some(notice),
                ..State::default()
            },
            dir,
        };
        doc.save()?;
        Ok(doc)
    }

    pub fn save(&self) -> Result<()> {
        write_private(
            &self.dir.join("state.json"),
            &serde_json::to_vec(&self.state)?,
        )
    }

    pub fn blob(&self, digest: &str) -> PathBuf {
        self.dir.join("blobs").join(digest)
    }

    pub fn current(&self) -> Option<&Version> {
        self.state.versions.last()
    }

    pub fn version(&self, id: &str) -> Result<&Version> {
        self.state
            .versions
            .iter()
            .find(|v| v.id == id)
            .context("This version is no longer kept.")
    }

    pub fn bytes(&self, version: &str) -> Result<Vec<u8>> {
        let wanted = &self.version(version)?.digest;
        let bytes =
            fs::read(self.blob(wanted)).context("The contents of this version are missing.")?;
        // These bytes may replace the user's file.
        ensure!(
            digest(&bytes) == *wanted,
            "The saved contents of this version are damaged."
        );
        Ok(bytes)
    }

    /// Store contents, unless they are stored and whole.
    fn keep(&self, wanted: &str, bytes: &[u8]) -> Result<()> {
        let blob = self.blob(wanted);
        let whole = fs::metadata(&blob).is_ok_and(|m| m.len() == bytes.len() as u64)
            && fs::read(&blob).is_ok_and(|kept| digest(kept) == wanted);
        if !whole {
            write_private(&blob, bytes)?;
        }
        Ok(())
    }

    /// Append `bytes` unless they already are the current version.
    fn push(&mut self, bytes: &[u8], stamp: Stamp) -> Result<bool> {
        let digest = digest(bytes);
        if self.current().is_some_and(|v| v.digest == digest) {
            return Ok(false);
        }
        self.keep(&digest, bytes)?;
        self.state.unplaced = false;
        self.state.next += 1;
        self.state.versions.push(Version {
            id: format!("v{}", self.state.next),
            at: now(),
            author: stamp.author.to_owned(),
            note: stamp.note,
            run: stamp.run,
            thread: stamp.thread,
            digest,
            bytes: bytes.len() as u64,
        });
        Ok(true)
    }

    /// Drop the oldest versions beyond the limits, keeping the current one, the
    /// last reviewed one and `keep`, then the blobs nothing refers to.
    fn prune(&mut self, documents: &Documents, keep: Option<&str>) -> Vec<String> {
        let max = documents.max_versions.load(Ordering::Relaxed);
        let budget = documents.max_bytes.load(Ordering::Relaxed);
        let mut dropped = Vec::new();
        loop {
            let versions = &self.state.versions;
            // Rebuilt copies may be the only originals left, so they are never
            // dropped and don't use up the limits of the history after them.
            let counted = || versions.iter().filter(|v| v.author != RECOVERED);
            let mut seen = std::collections::HashSet::new();
            let total: u64 = counted()
                .filter(|v| seen.insert(&v.digest))
                .map(|v| v.bytes)
                .sum();
            if counted().count() <= max && total <= budget {
                break;
            }
            let reviewed = self.state.reviewed.as_deref();
            let Some(oldest) = versions[..versions.len() - 1].iter().position(|v| {
                v.author != RECOVERED && ![reviewed, keep].contains(&Some(v.id.as_str()))
            }) else {
                break;
            };
            dropped.push(self.state.versions.remove(oldest).digest);
        }
        dropped.retain(|d| self.state.versions.iter().all(|v| v.digest != *d));
        dropped
    }

    fn discard(&self, digests: &[String]) {
        for digest in digests {
            let _ = fs::remove_file(self.blob(digest));
            let _ = fs::remove_dir_all(self.dir.join("text").join(digest));
        }
    }

    /// Record what the file holds now. A change nobody announced is "outside".
    pub fn sync(&mut self, documents: &Documents, bytes: &[u8], stamp: Stamp) -> Result<bool> {
        let mut changed = false;
        if self.state.writing {
            // A crash came between recording a version and writing the file.
            let found = digest(bytes);
            let previous = self.state.versions.iter().rev().nth(1);
            if self.current().is_some_and(|v| v.digest != found)
                && previous.is_some_and(|v| v.digest == found)
            {
                let unwritten = self.state.versions.pop().map(|v| v.digest);
                let unwritten: Vec<_> = unwritten
                    .into_iter()
                    .filter(|d| self.state.versions.iter().all(|v| v.digest != *d))
                    .collect();
                self.discard(&unwritten);
                if self
                    .state
                    .reviewed
                    .as_deref()
                    .is_some_and(|id| self.version(id).is_err())
                {
                    self.state.reviewed = self.current().map(|v| v.id.clone());
                }
            }
            self.state.writing = false;
            changed = true;
        }
        let mut stamp = stamp;
        if self.state.unplaced {
            // The file says which contents are current.
            let found = digest(bytes);
            let note = "The file at recovery; time and author unknown".to_owned();
            if let Some(at) = self.state.versions.iter().position(|v| v.digest == found) {
                let mut current = self.state.versions.remove(at);
                current.note = Some(note);
                self.state.versions.push(current);
            } else {
                stamp = Stamp {
                    author: RECOVERED,
                    note: Some(note),
                    ..Stamp::default()
                };
            }
            self.state.unplaced = false;
            changed = true;
        }
        if self.push(bytes, stamp)? {
            let dropped = self.prune(documents, None);
            self.save()?;
            self.discard(&dropped);
            return Ok(true);
        }
        if changed {
            self.save()?;
        }
        Ok(false)
    }

    /// Blob, then state, then the user's file. `bytes` of the file must be the
    /// current version. `check` runs last before the file changes.
    pub fn replace(
        &mut self,
        documents: &Documents,
        path: &Path,
        bytes: &[u8],
        stamp: Stamp,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let previous = self.current().context("No version to replace")?.clone();
        let mode = fs::metadata(path)?.permissions().mode();
        ensure!(mode & 0o222 != 0, "This file is read-only.");
        // The file may be the only good copy of what is about to go.
        let present = fs::read(path)?;
        ensure!(digest(&present) == previous.digest, SAVED_ELSEWHERE);
        self.keep(&previous.digest, &present)?;
        drop(present);
        let reviewed = self.state.reviewed.clone();
        let astra = stamp.author == "astra";
        if !self.push(bytes, stamp)? {
            return Ok(());
        }
        let id = self.current().map(|v| v.id.clone());
        // Astra's changes wait for review against the version before them.
        // The user's own changes are reviewed unless some are still waiting.
        if astra {
            self.state.reviewed.get_or_insert(previous.id.clone());
        } else if reviewed.as_deref().is_none_or(|r| r == previous.id) {
            self.state.reviewed = id;
        }
        self.state.writing = true;
        self.save()?;
        let written = write_user(path, bytes, Some(&previous.digest), &|| {
            check()?;
            ensure!(digest(fs::read(path)?) == previous.digest, SAVED_ELSEWHERE);
            documents.reach("rename");
            Ok(())
        });
        self.state.writing = false;
        if let Err(error) = written {
            let failed = self.state.versions.pop().map(|v| v.digest);
            self.state.reviewed = reviewed;
            self.save()?;
            let failed: Vec<_> = failed
                .into_iter()
                .filter(|d| self.state.versions.iter().all(|v| v.digest != *d))
                .collect();
            self.discard(&failed);
            return Err(error);
        }
        // Old versions go only once the new one is in place. The contents just
        // replaced stay, even over the size budget.
        let dropped = self.prune(documents, Some(&previous.id));
        self.save()?;
        self.discard(&dropped);
        Ok(())
    }

    /// A new file that must not exist yet.
    pub fn create(
        &mut self,
        documents: &Documents,
        path: &Path,
        bytes: &[u8],
        stamp: Stamp,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let pushed = self.push(bytes, stamp)?;
        self.state.seen = now();
        self.save()?;
        if let Err(error) = write_user(path, bytes, None, check) {
            if pushed {
                self.state.versions.pop();
                self.save()?;
            }
            return Err(error);
        }
        let dropped = self.prune(documents, None);
        self.save()?;
        self.discard(&dropped);
        Ok(())
    }
}

/// The state, or the bytes of a `state.json` whose JSON or versions are
/// unusable. A whole one this build can't read is an error and stays as it is.
fn read_state(dir: &Path) -> Result<std::result::Result<State, Vec<u8>>> {
    let bytes = match fs::read(dir.join("state.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(State::default())),
        Err(e) => return Err(e.into()),
    };
    // Every state ever written is an object that lists its versions. Without
    // that check `[]` and `{}` would read as an empty history.
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(Err(bytes));
    };
    if Vec::<Version>::deserialize(&value["versions"]).is_err() {
        return Ok(Err(bytes));
    }
    let state = serde_json::from_value(value).context(
        "This version of Helix can't read the saved history of this document. Update Helix.",
    )?;
    Ok(Ok(state))
}

/// The version counter, if it can still be read from a damaged state. Quotes
/// inside strings are escaped there, so only the field itself matches.
fn counter(damaged: &[u8]) -> u64 {
    const FIELD: &[u8] = b"\"next\":";
    let Some(at) = damaged.windows(FIELD.len()).position(|w| w == FIELD) else {
        return 0;
    };
    let digits = damaged[at + FIELD.len()..]
        .iter()
        .take_while(|b| b.is_ascii_digit());
    digits
        .fold(0u64, |n, b| {
            n.saturating_mul(10).saturating_add((b - b'0').into())
        })
        .min(u64::MAX / 2)
}

/// Copy a damaged state beside itself, never over an earlier one.
fn keep_aside(dir: &Path, damaged: &[u8]) -> Result<PathBuf> {
    for number in 1..=u64::MAX {
        let path = dir.join(match number {
            1 => "state.json.corrupt".to_owned(),
            n => format!("state.json.corrupt.{n}"),
        });
        match fs::read(&path) {
            // An interrupted recovery already kept these.
            Ok(kept) if kept == damaged => return Ok(path),
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(damaged)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&path)?;
        return Ok(path);
    }
    bail!("No available name for the damaged document history.")
}

/// A version for every whole copy in `blobs`, and how many copies are not
/// whole. The order of the list means nothing.
fn surviving(blobs: &Path) -> Result<(Vec<Version>, usize)> {
    let entries = match fs::read_dir(blobs) {
        Ok(entries) => entries.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let mut names: Vec<_> = entries
        .iter()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.len() == 64 && n.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    names.sort();
    let (mut versions, mut broken) = (Vec::new(), 0);
    for name in names {
        // A copy that can't be read just now may be fine. Writing it off would
        // drop it from the history for good.
        let bytes = fs::read(blobs.join(&name))
            .context("Could not read a saved copy of this document. Try again.")?;
        if digest(&bytes) == name {
            versions.push(Version {
                // The same contents get the same id from any recovery.
                id: format!("r-{}", &name[..16]),
                at: 0,
                author: RECOVERED.to_owned(),
                note: Some(UNKNOWN.to_owned()),
                run: None,
                thread: None,
                digest: name,
                bytes: bytes.len() as u64,
            });
        } else {
            broken += 1;
        }
    }
    Ok((versions, broken))
}

const SAVED_ELSEWHERE: &str = "document changed: it was saved elsewhere just now. Read it again.";

/// Write beside the target and rename over it. `replaces` is the digest of the
/// contents expected there, whose permissions, access list and extended
/// attributes are kept; without it the file must be new. `check` runs right
/// before the rename, after the slow part.
fn write_user(
    path: &Path,
    bytes: &[u8],
    replaces: Option<&str>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing folder")?;
    let mut temp = tempfile::Builder::new()
        .prefix(".helix-")
        .permissions(fs::Permissions::from_mode(0o644))
        .tempfile_in(parent)
        .context("Helix can't write in this folder.")?;
    temp.write_all(bytes)?;
    if replaces.is_some() {
        copy_attributes(path, temp.path())?;
        let mode = fs::metadata(path)?.permissions();
        temp.as_file().set_permissions(mode)?;
    }
    temp.as_file().sync_all()?;
    check()?;
    let Some(expected) = replaces else {
        return place_new(temp, path);
    };
    if !swaps(parent) {
        // The check above is all such a volume gets.
        temp.persist(path)?;
        return Ok(());
    }
    // Exchange the two names in one step, then look at what came out. Another
    // program may have saved, moved or deleted the file since `check`.
    match swap(temp.path(), path) {
        Ok(()) => {}
        // Some volumes can't exchange names. The check above is all they get.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {
            temp.persist(path)?;
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(SAVED_ELSEWHERE),
        Err(e) => return Err(e.into()),
    }
    let holds = |file: &Path, expected: &str| {
        fs::symlink_metadata(file).is_ok_and(|m| m.is_file())
            && fs::read(file).is_ok_and(|found| digest(found) == expected)
    };
    if holds(temp.path(), expected) {
        // Dropping `temp` removes the replaced contents, kept as a version.
        return Ok(());
    }
    if swap(temp.path(), path).is_err() || !holds(temp.path(), &digest(bytes)) {
        // Saved, moved or deleted again in between. Leave that copy rather than lose it.
        let kept = temp.into_temp_path().keep()?;
        bail!("{SAVED_ELSEWHERE} A copy is at {}.", kept.display());
    }
    bail!(SAVED_ELSEWHERE)
}

/// Give a finished file its name if no other file has it.
fn place_new(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    let taken = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            anyhow::Error::new(e).context("A file with this name already exists.")
        }
        _ => anyhow::Error::new(e).context("Helix can't create this file."),
    };
    let temp = match temp.persist_noclobber(path) {
        Ok(_) => return Ok(()),
        // exFAT can't rename without replacing. An empty file takes the name first.
        Err(e) if e.error.raw_os_error() == Some(libc::ENOTSUP) => e.file,
        Err(e) => return Err(taken(e.error)),
    };
    fs::File::create_new(path).map_err(taken)?;
    if let Err(e) = temp.persist(path) {
        if fs::metadata(path).is_ok_and(|m| m.len() == 0) {
            let _ = fs::remove_file(path);
        }
        return Err(taken(e.error));
    }
    Ok(())
}

/// Whether the volume says it can exchange two names. FAT32 can't, yet an
/// exchange there reports success and replaces the file.
fn swaps(folder: &Path) -> bool {
    #[repr(C, packed(4))]
    struct Reply {
        length: u32,
        volume: libc::vol_capabilities_attr_t,
    }
    let Ok(folder) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    let mut wanted = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut reply = Reply {
        length: 0,
        volume: libc::vol_capabilities_attr_t {
            valid: [0; 4],
            capabilities: [0; 4],
        },
    };
    // SAFETY: folder is NUL-terminated. The only requested field follows
    // the 32-bit length with Darwin's four-byte packing. Both buffers are
    // live and the supplied byte count is exactly the writable reply size.
    let done = unsafe {
        libc::getattrlist(
            folder.as_ptr(),
            (&raw mut wanted).cast(),
            (&raw mut reply).cast(),
            size_of::<Reply>(),
            0,
        )
    };
    let volume = reply.volume;
    let set = |set: libc::vol_capabilities_set_t| {
        set[libc::VOL_CAPABILITIES_INTERFACES] & libc::VOL_CAP_INT_RENAME_SWAP != 0
    };
    done == 0
        && reply.length as usize == size_of::<Reply>()
        && set(volume.valid)
        && set(volume.capabilities)
}

fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL terminated and live through the call.
    match unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn copy_attributes(from: &Path, to: &Path) -> Result<()> {
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL terminated and live through the call.
    let copied = unsafe {
        libc::copyfile(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
        )
    };
    ensure!(
        copied == 0,
        "Could not keep the file's attributes: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

/// Run `work` on one document while no other call can change it.
pub fn with<T>(app: &Service, id: &str, work: impl FnOnce(&mut Doc) -> Result<T>) -> Result<T> {
    let lock = app.documents.lock(id);
    let _guard = lock.lock();
    work(&mut Doc::load(&app.documents, folder(&app.root, id))?)
}

// Versions, notes, review state and recoverable writes are user data. Only
// derived previews of missing local files are candidates for eviction.
pub fn sweep(app: &Service) {
    let root = app.root.join("documents");
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let mut missing = Vec::new();
    for entry in fs::read_dir(&root).into_iter().flatten().flatten() {
        let Ok(key) = entry.file_name().into_string() else {
            continue;
        };
        if key.len() != 32
            || !key.bytes().all(|c| c.is_ascii_hexdigit())
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let lock = app.documents.lock(&key);
        let Some(_guard) = lock.try_lock() else {
            continue;
        };
        if let Ok(Ok(state)) = read_state(&entry.path())
            && let Some(path) = state.path
            && !state.writing
            && matches!(Path::new(&path).try_exists(), Ok(false))
        {
            missing.push((state.seen, key, path));
        }
    }
    missing.sort_unstable_by_key(|row| std::cmp::Reverse(row.0));
    for (index, (seen, key, path)) in missing.into_iter().enumerate() {
        if index < 64 && seen > now() - 30 * 86400 {
            continue;
        }
        let lock = app.documents.lock(&key);
        let Some(_guard) = lock.try_lock() else {
            continue;
        };
        let dir = root.join(key);
        if dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            && let Ok(Ok(state)) = read_state(&dir)
            && state.seen == seen
            && state.path.as_ref() == Some(&path)
            && !state.writing
            && matches!(Path::new(&path).try_exists(), Ok(false))
        {
            for cache in ["text", "media"] {
                let _ = maintenance::clear_cache(&app.root, &dir.join(cache));
            }
        }
    }
}
