//! `documents/<id>/`: `state.json` with versions and comments, `blobs/<sha256>`
//! with contents. Every read and change of one document happens under its lock.
use crate::*;
use helix_documents::Kind;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    sync::Weak,
};

const MAX_VERSIONS: usize = 100;
const MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub path: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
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
    fn load(dir: PathBuf) -> Result<Self> {
        let state = match fs::read(dir.join("state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .context("The saved history of this document is damaged.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { dir, state })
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
            let mut seen = std::collections::HashSet::new();
            let total: u64 = versions
                .iter()
                .filter(|v| seen.insert(&v.digest))
                .map(|v| v.bytes)
                .sum();
            if versions.len() <= max && total <= budget {
                break;
            }
            let reviewed = self.state.reviewed.as_deref();
            let Some(oldest) = versions[..versions.len() - 1]
                .iter()
                .position(|v| ![reviewed, keep].contains(&Some(v.id.as_str())))
            else {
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
    // SAFETY: both are plain numbers, for which zero is a value.
    let (mut wanted, mut reply): (libc::attrlist, Reply) = unsafe { std::mem::zeroed() };
    wanted.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    wanted.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES;
    // SAFETY: the pointers live through the call and the size is the reply's.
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
    done == 0 && set(volume.valid) && set(volume.capabilities)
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
    work(&mut Doc::load(folder(&app.root, id))?)
}
