//! Read and compare trees, preserving the distinction between missing and
//! inaccessible paths.

use super::{
    MAX_CONTENT,
    access::{
        Kind, Meta, cstr, dup, errno, keeps_modes, last_error, names, open_at, open_parent,
        open_root, open_subdir, read_link_at, stat_at,
    },
    skipped,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
};

const MAX_ENTRIES: usize = 300_000;

/// A folder tree opened once, read only through descriptors.
pub(super) struct Tree {
    pub(super) root: OwnedFd,
    modes: bool,
}

impl Tree {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let root = open_root(path)?;
        let modes = keeps_modes(&root);
        Ok(Self { root, modes })
    }

    pub(super) fn meta(&self, rel: &Path) -> Result<Option<Meta>> {
        let dir = match open_parent(&self.root, rel, false) {
            Ok(dir) => dir,
            Err(error) => {
                return match errno(&error) {
                    Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => Ok(None),
                    _ => Err(error),
                };
            }
        };
        stat_at(&dir, rel.file_name().context("Empty path")?)
    }

    /// Read a regular file, refusing links, up to `limit` bytes.
    pub(super) fn read(&self, rel: &Path, limit: u64) -> Result<Vec<u8>> {
        let dir = open_parent(&self.root, rel, false)?;
        let fd = open_at(
            &dir,
            rel.file_name().context("Empty path")?,
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        )?;
        let mut file = File::from(fd);
        ensure!(file.metadata()?.is_file(), "Not a regular file");
        let mut data = Vec::new();
        (&mut file).take(limit + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= limit, "File is too large");
        Ok(data)
    }

    pub(super) fn hash(&self, rel: &Path) -> Result<[u8; 32]> {
        let dir = open_parent(&self.root, rel, false)?;
        hash_at(&dir, rel.file_name().context("Empty path")?)
    }

    pub(super) fn link(&self, rel: &Path) -> Result<OsString> {
        let dir = open_parent(&self.root, rel, false)?;
        read_link_at(&dir, rel.file_name().context("Empty path")?)
    }

    /// Open a folder below the root in one step, refusing links on the way.
    fn folder(&self, rel: &Path) -> Result<OwnedFd> {
        let path = cstr(rel.as_os_str())?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        // SAFETY: self keeps the directory open, path is NUL-terminated
        // and the flags omit O_CREAT, so openat needs no mode argument.
        let fd = unsafe { libc::openat(self.root.as_raw_fd(), path.as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: fd is a fresh descriptor we own.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        let error = last_error("Cannot open folder");
        if errno(&error) != Some(libc::ENAMETOOLONG) {
            return Err(error);
        }
        let parent = open_parent(&self.root, rel, false)?;
        open_subdir(&parent, rel.file_name().context("Empty path")?)
    }

    /// Every file, link and special entry outside skipped folders. A folder
    /// is listed only when access to it is denied, so that nobody takes its
    /// files for deleted. Folders are opened one at a time, because the
    /// service may open only 256 files.
    pub(super) fn walk(&self) -> Result<BTreeMap<PathBuf, Meta>> {
        let mut out = BTreeMap::new();
        let mut stack: Vec<(PathBuf, Option<Meta>)> = vec![(PathBuf::new(), None)];
        let mut seen = 0usize;
        while let Some((prefix, meta)) = stack.pop() {
            let listed = match meta {
                None => dup(&self.root),
                Some(_) => self.folder(&prefix),
            }
            .and_then(|dir| Ok((names(&dir)?, dir)));
            let (names, dir) = match (listed, meta) {
                (Ok(listed), _) => listed,
                (Err(error), Some(meta)) => match errno(&error) {
                    // Deleted or replaced while we looked.
                    Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => continue,
                    Some(libc::EACCES | libc::EPERM) => {
                        out.insert(prefix, meta);
                        continue;
                    }
                    _ => return Err(error),
                },
                (Err(error), None) => return Err(error),
            };
            for name in names {
                seen += 1;
                ensure!(
                    seen <= MAX_ENTRIES,
                    "The project has too many files to compare"
                );
                let Some(meta) = stat_at(&dir, &name)? else {
                    continue;
                };
                let rel = prefix.join(&name);
                if meta.kind != Kind::Dir {
                    out.insert(rel, meta);
                } else if !skipped(&name) {
                    stack.push((rel, Some(meta)));
                }
            }
        }
        Ok(out)
    }

    /// Whether a file of exactly this name is gone. A folder in its place or
    /// a name that differs only in case does not count as the file.
    pub(super) fn gone(&self, rel: &Path) -> Result<bool> {
        let name = rel.file_name().context("Empty path")?;
        let dir = match open_parent(&self.root, rel, false) {
            Ok(dir) => dir,
            Err(error) => {
                return match errno(&error) {
                    Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => Ok(true),
                    _ => Err(error),
                };
            }
        };
        Ok(!names(&dir)?.iter().any(|n| n == name)
            || stat_at(&dir, name)?.is_none_or(|m| m.kind == Kind::Dir))
    }
}

/// Folders that one of the sides could not read.
pub(super) fn unread(a: &BTreeMap<PathBuf, Meta>, b: &BTreeMap<PathBuf, Meta>) -> Vec<PathBuf> {
    a.iter()
        .chain(b)
        .filter(|(_, meta)| meta.kind == Kind::Dir)
        .map(|(path, _)| path.clone())
        .collect()
}

pub(super) fn hash_at(dir: &OwnedFd, name: &OsStr) -> Result<[u8; 32]> {
    let fd = open_at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    let mut file = File::from(fd);
    ensure!(file.metadata()?.is_file(), "Not a regular file");
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().into())
}

pub(super) fn same_file(a: &Tree, am: &Meta, b: &Tree, bm: &Meta, rel: &Path) -> Result<bool> {
    if am.kind != bm.kind {
        return Ok(false);
    }
    match am.kind {
        Kind::File => {
            if am.same_stat(bm) {
                return Ok(true);
            }
            let modes = a.modes && b.modes;
            if am.size != bm.size || (modes && am.exec() != bm.exec()) || am.size > MAX_CONTENT {
                return Ok(false);
            }
            Ok(a.hash(rel)? == b.hash(rel)?)
        }
        Kind::Link => Ok(a.link(rel)? == b.link(rel)?),
        _ => Ok(true),
    }
}
