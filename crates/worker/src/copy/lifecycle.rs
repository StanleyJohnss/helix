//! Create and retire whole copies. A rename makes the workspace appear or
//! disappear in one step, even if cleanup has to wait until the next run.

use super::{
    Layout, SIGNING,
    access::{
        Kind, cstr, last_error, names, open_at, open_root, open_subdir, rand_suffix, spare_name,
        stat_at, unlink_at,
    },
    skipped,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{CString, OsStr},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};

/// From sys/clonefile.h; libc does not export it.
const CLONE_NOFOLLOW: u32 = 0x0001;

/// Names for a clone in progress and for folders waiting to be deleted.
const PARTIAL: &str = ".helix-partial-";

/// Clone `original` into `base`, then `base` into `work`, so both start from
/// the same state even if the original changes meanwhile. `work` gets its name
/// last: without it, whatever an interrupted call left is replaced.
pub fn create(layout: &Layout) -> Result<()> {
    match std::fs::symlink_metadata(&layout.work) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Cannot look up the working copy"),
        Ok(_) => bail!("The working copy already exists"),
    }
    let original = layout
        .original
        .canonicalize()
        .context("The project folder is missing")?;
    ensure!(original.is_dir(), "The project folder is missing");
    if let Some(parent) = layout.base.parent() {
        std::fs::create_dir_all(parent)?;
    }
    set_aside(&layout.base)?;
    sweep(layout);
    let partial = partial(&layout.work);
    let cloned = (|| -> Result<()> {
        clone_tree(&original, &layout.base)?;
        unlock_folder(&layout.base);
        let signing = layout.base.join(SIGNING);
        if std::fs::symlink_metadata(&signing).is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir_all(&signing)?;
        }
        clone_tree(&layout.base, &partial)?;
        unlock_folder(&partial);
        Ok(std::fs::rename(&partial, &layout.work)?)
    })();
    if cloned.is_err() {
        let _ = set_aside(&layout.base);
        sweep(layout);
    }
    cloned
}

/// Delete the copy with its changes. `work` disappears in one step, so an
/// interrupted call never leaves part of it for the next task.
pub fn remove(layout: &Layout) -> Result<()> {
    set_aside(&layout.work)?;
    set_aside(&layout.base)?;
    sweep(layout);
    Ok(())
}

/// Replace the copy with a fresh clone of the original, dropping its changes.
pub fn reset(layout: &Layout) -> Result<()> {
    remove(layout)?;
    create(layout)
}

fn clone_tree(from: &Path, to: &Path) -> Result<()> {
    let src = CString::new(from.as_os_str().as_bytes())?;
    let dst = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are valid NUL-terminated paths.
    if unsafe { libc::clonefile(src.as_ptr(), dst.as_ptr(), CLONE_NOFOLLOW) } == 0 {
        return Ok(());
    }
    // Another volume or file system: copy, leaving out build products.
    if std::fs::symlink_metadata(to).is_ok() {
        std::fs::remove_dir_all(to)?;
    }
    copy_tree(from, to).with_context(|| format!("Cannot copy {}", from.display()))
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        let (src, dst) = (entry.path(), to.join(&name));
        if kind.is_dir() {
            if !skipped(&name) {
                copy_tree(&src, &dst)?;
            }
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst)?;
        } else if kind.is_file() {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

fn partial(path: &Path) -> PathBuf {
    path.with_file_name(format!("{PARTIAL}{}", rand_suffix()))
}

fn set_aside(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    unlock_folder(path);
    let destination = partial(path);
    match std::fs::rename(path, &destination) {
        // macOS 15 can require access to the copy root even for a rename.
        // Recover the same permissions as the pending cleanup, only on denial.
        Err(error)
            if error.kind() == std::io::ErrorKind::PermissionDenied
                && path
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_dir() && meta.mode() & 0o700 != 0o700) =>
        {
            prepare_removal(path)?;
            unlock_folder(path);
            Ok(std::fs::rename(path, destination)?)
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Delete what was set aside, now or by an interrupted call. A folder that
/// cannot be deleted is tried again the next time.
fn sweep(layout: &Layout) {
    let Some(entries) = layout.base.parent().and_then(|p| p.read_dir().ok()) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().as_bytes().starts_with(PARTIAL.as_bytes())
            && let Err(error) = remove_tree(&entry.path())
        {
            eprintln!("Unable to delete an old working copy: {error:#}");
        }
    }
}

/// A clone keeps the lock that Finder sets on the original. Locked folders
/// cannot be renamed or deleted.
fn unlock_folder(path: &Path) {
    if let Ok(dir) = open_root(path) {
        unlock(&dir);
    }
}

fn unlock(fd: &OwnedFd) {
    let locked = libc::UF_IMMUTABLE | libc::UF_APPEND;
    if let Ok(st) = stat_of(fd)
        && st.st_flags & locked != 0
    {
        // SAFETY: fd still owns the file whose flags we just read with fstat.
        unsafe { libc::fchflags(fd.as_raw_fd(), st.st_flags & !locked) };
    }
}

fn stat_of(fd: &OwnedFd) -> Result<libc::stat> {
    // SAFETY: stat contains integer fields for which zero is valid. fd
    // remains open and fstat writes into the aligned local before it is read.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd.as_raw_fd(), &mut st) != 0 {
            return Err(last_error("Cannot read file details"));
        }
        Ok(st)
    }
}

/// Some tools keep read-only folders, which must be unlocked first.
fn prepare_removal(path: &Path) -> Result<()> {
    let entry = cstr(path.as_os_str())?;
    // SAFETY: entry is NUL-terminated and AT_FDCWD resolves it against the current directory.
    unsafe {
        libc::fchmodat(
            libc::AT_FDCWD,
            entry.as_ptr(),
            0o700,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    Ok(())
}

fn remove_tree(path: &Path) -> Result<()> {
    prepare_removal(path)?;
    empty(&open_root(path)?)?;
    Ok(std::fs::remove_dir(path)?)
}

/// Delete everything in a folder, including what tools made read-only or
/// locked. Links are deleted, never followed. A volume mounted inside is not
/// part of the folder, so it stops the deletion and keeps its files.
pub fn empty(root: &OwnedFd) -> Result<()> {
    let device = stat_of(root)?.st_dev;
    make_writable(root);
    // Nested folders move up first, so any depth needs only a few descriptors.
    loop {
        let entries = names(root)?;
        if entries.is_empty() {
            return Ok(());
        }
        for name in entries {
            let Some(dir) = delete_file_or_open(root, &name, device)? else {
                continue;
            };
            for child in names(&dir)? {
                if delete_file_or_open(&dir, &child, device)?.is_some() {
                    move_up(&dir, &child, root)?;
                }
            }
            unlink_at(root, &name, libc::AT_REMOVEDIR)?;
        }
    }
}

fn make_writable(dir: &OwnedFd) {
    unlock(dir);
    // SAFETY: dir owns the open directory for the duration of fchmod.
    unsafe { libc::fchmod(dir.as_raw_fd(), 0o700) };
}

/// Returns a folder ready to be emptied or moved. Anything else is deleted.
fn delete_file_or_open(dir: &OwnedFd, name: &OsStr, device: i32) -> Result<Option<OwnedFd>> {
    if let Some(meta) = stat_at(dir, name)?
        && meta.kind == Kind::Dir
    {
        ensure!(
            meta.device == device,
            "Another volume is mounted in this folder. Eject it first."
        );
        let sub = open_subdir(dir, name).or_else(|_| {
            let entry = cstr(name)?;
            let link = libc::AT_SYMLINK_NOFOLLOW;
            // SAFETY: dir stays open and entry is a live, NUL-terminated component.
            unsafe { libc::fchmodat(dir.as_raw_fd(), entry.as_ptr(), 0o700, link) };
            open_subdir(dir, name)
        })?;
        make_writable(&sub);
        return Ok(Some(sub));
    }
    if unlink_at(dir, name, 0).is_err() {
        let file = open_at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let flags = stat_of(&file)?.st_flags;
        unlock(&file);
        let deleted = unlink_at(dir, name, 0);
        // The lock belongs to the file, which may have another name elsewhere.
        // SAFETY: the open file still names the original inode even after unlink.
        unsafe { libc::fchflags(file.as_raw_fd(), flags) };
        deleted?;
    }
    Ok(None)
}

fn move_up(dir: &OwnedFd, name: &OsStr, root: &OwnedFd) -> Result<()> {
    let (from, to) = (cstr(name)?, cstr(&spare_name())?);
    // SAFETY: both parent descriptors and NUL-terminated names live through renameat.
    if unsafe {
        libc::renameat(
            dir.as_raw_fd(),
            from.as_ptr(),
            root.as_raw_fd(),
            to.as_ptr(),
        )
    } != 0
    {
        return Err(last_error("Cannot move folder"));
    }
    Ok(())
}
