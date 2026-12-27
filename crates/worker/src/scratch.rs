//! An open, private scratch directory. The service owns assignment and retention.
//! Neither a model-supplied path nor a project-relative link can select a cleanup target.
use super::launch::directory_id;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, CString},
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const DIRECTORY: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;

pub struct Scratch {
    path: PathBuf,
    parent: File,
    directory: File,
    identity: String,
}

impl Scratch {
    /// Allocate a new directory. A collision cannot adopt pre-existing files.
    pub fn create(private: &Path, token: &str) -> Result<Self> {
        Self::acquire(private, token, true)
    }

    /// Reopen only an existing, owned directory. Check its persisted identity
    /// before granting it to a worker or considering it for removal.
    pub fn open(private: &Path, token: &str) -> Result<Self> {
        Self::acquire(private, token, false)
    }

    fn acquire(private: &Path, token: &str, create: bool) -> Result<Self> {
        ensure!(
            private.is_absolute() && directory_id(token),
            "Invalid scratch location"
        );
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(DIRECTORY)
            .open(private)?;
        let root_info = root.metadata()?;
        ensure!(
            root_info.uid() == helix_process::effective_uid() && root_info.mode() & 0o022 == 0,
            "Helix needs a private data folder"
        );
        let parent = child(&root, c"scratch", create, true)?;
        let directory = child(&parent, &CString::new(token)?, create, false)?;
        let base = parent.metadata()?;
        let info = directory.metadata()?;
        let birth = info.created()?.duration_since(UNIX_EPOCH)?.as_nanos();
        let identity = format!(
            "{}:{}:{}:{}:{}",
            root_info.dev(),
            root_info.ino(),
            base.ino(),
            info.ino(),
            birth
        );
        Ok(Self {
            path: private.join("scratch").join(token),
            parent,
            directory,
            identity,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn directory(&self) -> &File {
        &self.directory
    }
    pub fn parent(&self) -> &File {
        &self.parent
    }
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Reopen under the original allocation root, which can differ from
    /// the worker's service data directory.
    pub fn verify(&self) -> Result<()> {
        let private = self
            .path
            .ancestors()
            .nth(2)
            .context("Invalid scratch path")?;
        let token = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid scratch name")?;
        let current = Self::open(private, token)?;
        ensure!(
            current.path == self.path && current.identity == self.identity,
            "Scratch folder changed"
        );
        Ok(())
    }
}

fn child(parent: &File, name: &CStr, create: bool, reuse: bool) -> Result<File> {
    // SAFETY: name is one validated component and parent stays open. Never
    // follow a symlink, even if the entry changes between mkdirat and openat.
    if create && unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
        let error = io::Error::last_os_error();
        if !reuse || error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    }
    // SAFETY: parent remains open and name is NUL-terminated. DIRECTORY
    // does not include O_CREAT, so openat needs no mode argument.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            DIRECTORY | libc::O_RDONLY,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: openat returned a fresh owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata()?;
    ensure!(
        meta.uid() == helix_process::effective_uid()
            && meta.mode() & 0o077 == 0
            && meta.dev() == parent.metadata()?.dev(),
        "Unsafe scratch folder"
    );
    Ok(file)
}
