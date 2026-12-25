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

pub struct Documents {
    locks: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    pub max_versions: std::sync::atomic::AtomicUsize,
    pub max_bytes: std::sync::atomic::AtomicU64,
    pub helper: Mutex<Option<PathBuf>>,
    pub solids: super::solid::Solids,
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
            solids: Default::default(),
            read: Mutex::default(),
        }
    }
}

impl Documents {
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
        fs::read(self.blob(&self.version(version)?.digest))
            .context("The contents of this version are missing.")
    }

    /// Append `bytes` unless they already are the current version.
    fn push(&mut self, bytes: &[u8], stamp: Stamp) -> Result<bool> {
        let digest = digest(bytes);
        if self.current().is_some_and(|v| v.digest == digest) {
            return Ok(false);
        }
        let blob = self.blob(&digest);
        if !blob.is_file() {
            write_private(&blob, bytes)?;
        }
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

    /// Drop the oldest versions beyond the limits, keeping the current and the
    /// last reviewed one, then the blobs nothing refers to.
    fn prune(&mut self, documents: &Documents) -> Vec<String> {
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
                .position(|v| Some(v.id.as_str()) != reviewed)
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
            let dropped = self.prune(documents);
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
        let written = write_user(path, bytes, Some(path), &|| {
            check()?;
            ensure!(
                digest(fs::read(path)?) == previous.digest,
                "document changed: it was saved elsewhere just now. Read it again."
            );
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
        // Old versions go only once the new one is in place.
        let dropped = self.prune(documents);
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
        self.push(bytes, stamp)?;
        self.state.seen = now();
        self.save()?;
        if let Err(error) = write_user(path, bytes, None, check) {
            if self.current().is_some_and(|v| v.digest == digest(bytes)) {
                self.state.versions.pop();
                self.save()?;
            }
            return Err(error);
        }
        let dropped = self.prune(documents);
        self.save()?;
        self.discard(&dropped);
        Ok(())
    }
}

/// Write beside the target and rename over it. `original` lends its permissions,
/// access list and extended attributes; without it the file must be new.
/// `check` runs right before the rename, after the slow part.
fn write_user(
    path: &Path,
    bytes: &[u8],
    original: Option<&Path>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing folder")?;
    let mut temp = tempfile::Builder::new()
        .prefix(".helix-")
        .permissions(fs::Permissions::from_mode(0o644))
        .tempfile_in(parent)
        .context("Helix can't write in this folder.")?;
    temp.write_all(bytes)?;
    if let Some(original) = original {
        copy_attributes(original, temp.path())?;
        let mode = fs::metadata(original)?.permissions();
        temp.as_file().set_permissions(mode)?;
    }
    temp.as_file().sync_all()?;
    check()?;
    if original.is_some() {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)
            .context("A file with this name already exists.")?;
    }
    Ok(())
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
