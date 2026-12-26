//! Working copies of project folders.
//!
//! A project outside Helix storage runs in a clone. `base` is the state the
//! copy started from and `work` is where jobs run. Changes reach the original
//! folder only through [`apply`], for files the owner reviewed, bound to the
//! digest of the reviewed content.
//!
//! `work` is writable by confined jobs that may run while the owner reviews,
//! so every read inside it goes through directory descriptors opened with
//! `O_NOFOLLOW`, never through a path that a job could swap for a symlink.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString, OsStr, OsString},
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Component, Path, PathBuf},
};

/// Folders that hold build products, dependencies or Git internals. Their
/// changes are never shown or applied.
const SKIP: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".build",
    "DerivedData",
    "__pycache__",
    ".venv",
    SIGNING,
];
/// Helix's own build records. Older checkouts keep the update signing key
/// here, so it never enters a copy.
const SIGNING: &str = ".helix-local";
/// From sys/clonefile.h; libc does not export it.
const CLONE_NOFOLLOW: u32 = 0x0001;
const MAX_ENTRIES: usize = 300_000;
const MAX_FILES: usize = 5_000;
const MAX_FILE_DIFF: u64 = 512 * 1024;
const MAX_TOTAL_DIFF: usize = 4 * 1024 * 1024;
/// Larger files are never read, hashed or applied.
const MAX_CONTENT: u64 = 16 * 1024 * 1024;
const CONFLICT: &str = "Changed in the original since the copy was made.";

/// The three folders of one working copy.
#[derive(Clone, Debug)]
pub struct Layout {
    pub original: PathBuf,
    pub base: PathBuf,
    pub work: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// added, modified, deleted, mode, symlink or binary
    pub status: &'static str,
    pub conflict: bool,
    pub runs_code: bool,
    pub applicable: bool,
    pub diff: Option<String>,
    pub note: Option<String>,
    pub digest: String,
}

#[derive(Debug, Default)]
pub struct Applied {
    pub applied: Vec<String>,
    pub skipped: Vec<(String, String)>,
}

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
        // SAFETY: valid descriptor; a failure shows up in the operation that
        // needed the change.
        unsafe { libc::fchflags(fd.as_raw_fd(), st.st_flags & !locked) };
    }
}

fn stat_of(fd: &OwnedFd) -> Result<libc::stat> {
    // SAFETY: valid descriptor and output buffer.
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
    // SAFETY: valid path; a link is not followed.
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
    // SAFETY: valid descriptor.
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
            // SAFETY: valid descriptor and name; links are not followed.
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
        // SAFETY: valid descriptor.
        unsafe { libc::fchflags(file.as_raw_fd(), flags) };
        deleted?;
    }
    Ok(None)
}

fn move_up(dir: &OwnedFd, name: &OsStr, root: &OwnedFd) -> Result<()> {
    let (from, to) = (cstr(name)?, cstr(&spare_name())?);
    // SAFETY: valid descriptors and names.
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

fn unlink_at(dir: &OwnedFd, name: &OsStr, flags: i32) -> Result<()> {
    let name = cstr(name)?;
    // SAFETY: valid descriptor and name.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } != 0 {
        return Err(last_error("Cannot delete file"));
    }
    Ok(())
}

fn rename_at(dir: &OwnedFd, from: &OsStr, to: &OsStr, flags: u32) -> Result<()> {
    let (from, to, fd) = (cstr(from)?, cstr(to)?, dir.as_raw_fd());
    // SAFETY: valid descriptor and names.
    if unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), flags) } != 0 {
        return Err(last_error("Cannot replace file"));
    }
    Ok(())
}

fn errno(error: &anyhow::Error) -> Option<i32> {
    error.downcast_ref::<std::io::Error>()?.raw_os_error()
}

/// Replace the copy with a fresh clone of the original, dropping its changes.
pub fn reset(layout: &Layout) -> Result<()> {
    remove(layout)?;
    create(layout)
}

/// Bring a copy without pending changes up to date with the original, file
/// by file. The copy's own `.git`, build products and dependencies stay, so
/// its history and caches survive. Call only while no job uses the copy.
pub fn refresh(layout: &Layout) -> Result<()> {
    let original = Tree::open(&layout.original.canonicalize()?)?;
    let base = Tree::open(&layout.base)?;
    let work = open_root(&layout.work)?;
    let (src, dst) = (original.walk()?, base.walk()?);
    let unread = unread(&src, &dst);
    let paths: BTreeSet<&PathBuf> = src.keys().chain(dst.keys()).collect();
    for rel in paths {
        if unread.iter().any(|dir| rel.starts_with(dir)) {
            continue;
        }
        match (src.get(rel), dst.get(rel)) {
            (Some(o), b) if o.kind == Kind::File && o.size <= MAX_CONTENT => {
                if let Some(b) = b
                    && same_file(&original, o, &base, b, rel)?
                {
                    continue;
                }
                let Ok(data) = original.read(rel, MAX_CONTENT) else {
                    continue;
                };
                // Work first: if it fails, base keeps the old state and the
                // file shows as a conflict instead of as an agent change.
                if write_file(&work, rel, &data, o.exec()).is_ok() {
                    write_file(&base.root, rel, &data, o.exec())?;
                }
            }
            (None, Some(b)) if b.kind == Kind::File => {
                let Ok(()) = remove_file(&work, rel) else {
                    continue;
                };
                remove_file(&base.root, rel)?;
            }
            _ => {}
        }
    }
    Ok(())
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

/// APFS and HFS+ usually ignore case and some invisible code points, so
/// `.Git` or `.g\u{200c}it` name the same folder as `.git`.
pub(crate) fn folded(name: &OsStr) -> String {
    name.to_string_lossy()
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn skipped(name: &OsStr) -> bool {
    let name = folded(name);
    SKIP.iter().any(|s| s.to_lowercase() == name)
}

// ---------------------------------------------------------------------------
// Descriptor-based access

fn cstr(name: &OsStr) -> Result<CString> {
    Ok(CString::new(name.as_bytes())?)
}

fn last_error(what: &str) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::last_os_error()).context(what.to_owned())
}

/// Never follows a link in place of the folder itself. Resolve the owner's
/// original first; the copy and its base are never links.
fn open_root(path: &Path) -> Result<OwnedFd> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: valid path string; the result is checked.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    ensure!(fd >= 0, last_error("Cannot open folder"));
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_at(dir: &OwnedFd, name: &OsStr, flags: i32, mode: libc::c_uint) -> Result<OwnedFd> {
    let name = cstr(name)?;
    // SAFETY: valid descriptor and name; the result is checked.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    ensure!(fd >= 0, last_error("Cannot open file"));
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_subdir(dir: &OwnedFd, name: &OsStr) -> Result<OwnedFd> {
    open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)
}

/// Open the folder that holds `rel`, without following any symlink.
fn open_parent(root: &OwnedFd, rel: &Path, create: bool) -> Result<OwnedFd> {
    let mut dir = dup(root)?;
    let parts: Vec<&OsStr> = rel.iter().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir = match open_subdir(&dir, part) {
            Ok(next) => next,
            Err(_) if create && stat_at(&dir, part)?.is_none() => {
                let name = cstr(part)?;
                // SAFETY: valid descriptor and name.
                if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
                    return Err(last_error("Cannot create folder"));
                }
                let created = open_subdir(&dir, part)?;
                // The service runs with umask 077; new project folders get
                // the usual permissions.
                // SAFETY: valid descriptor.
                if unsafe { libc::fchmod(created.as_raw_fd(), 0o755) } != 0 {
                    return Err(last_error("Cannot set folder permissions"));
                }
                created
            }
            Err(error) => return Err(error),
        };
    }
    Ok(dir)
}

fn dup(fd: &OwnedFd) -> Result<OwnedFd> {
    Ok(fd.try_clone()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    File,
    Link,
    Dir,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Meta {
    kind: Kind,
    size: u64,
    mtime: (i64, i64),
    mode: u32,
    device: i32,
}

impl Meta {
    pub(crate) fn is_file(&self) -> bool {
        self.kind == Kind::File
    }

    fn exec(&self) -> bool {
        self.mode & 0o111 != 0
    }

    fn same_stat(&self, other: &Meta) -> bool {
        self.kind == other.kind
            && self.size == other.size
            && self.mtime == other.mtime
            && self.exec() == other.exec()
    }
}

fn stat_at(dir: &OwnedFd, name: &OsStr) -> Result<Option<Meta>> {
    let name = cstr(name)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid descriptor, name and output buffer.
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) {
            return Ok(None);
        }
        return Err(error.into());
    }
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFREG => Kind::File,
        libc::S_IFLNK => Kind::Link,
        libc::S_IFDIR => Kind::Dir,
        _ => Kind::Other,
    };
    Ok(Some(Meta {
        kind,
        size: st.st_size as u64,
        mtime: (st.st_mtime, st.st_mtime_nsec),
        mode: u32::from(st.st_mode) & 0o7777,
        device: st.st_dev,
    }))
}

fn names(dir: &OwnedFd) -> Result<Vec<OsString>> {
    // A duplicate would share its position, so a second listing would be empty.
    let fd = open_subdir(dir, OsStr::new("."))?;
    // SAFETY: fdopendir takes ownership of the duplicated descriptor.
    let stream = unsafe { libc::fdopendir(std::os::fd::IntoRawFd::into_raw_fd(fd)) };
    ensure!(!stream.is_null(), last_error("Cannot list folder"));
    let mut out = Vec::new();
    loop {
        // SAFETY: stream is a valid open directory stream; a null result
        // means the end only while errno stays clear.
        let entry = unsafe {
            *libc::__error() = 0;
            libc::readdir(stream)
        };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(0) {
                // SAFETY: closes the stream and its descriptor.
                unsafe { libc::closedir(stream) };
                return Err(anyhow::Error::new(error).context("Cannot list folder"));
            }
            break;
        }
        // SAFETY: d_name is NUL-terminated.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            out.push(OsString::from_vec(name.to_vec()));
        }
    }
    // SAFETY: closes the stream and its descriptor.
    unsafe { libc::closedir(stream) };
    Ok(out)
}

fn read_link_at(dir: &OwnedFd, name: &OsStr) -> Result<OsString> {
    let name = cstr(name)?;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: valid descriptor, name and buffer.
    let len = unsafe {
        libc::readlinkat(
            dir.as_raw_fd(),
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    ensure!(len >= 0, last_error("Cannot read link"));
    buf.truncate(len as usize);
    Ok(OsString::from_vec(buf))
}

/// FAT and exFAT keep no executable bit: every file there looks executable.
fn keeps_modes(dir: &OwnedFd) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor is open and fstatfs fills the struct when it
    // returns 0. The name in it ends with a zero byte.
    let kind = unsafe {
        if libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return true;
        }
        let info = info.assume_init();
        CStr::from_ptr(info.f_fstypename.as_ptr()).to_owned()
    };
    !matches!(kind.to_bytes(), b"msdos" | b"exfat")
}

/// A folder tree opened once, read only through descriptors.
pub(crate) struct Tree {
    root: OwnedFd,
    modes: bool,
}

impl Tree {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let root = open_root(path)?;
        let modes = keeps_modes(&root);
        Ok(Self { root, modes })
    }

    fn meta(&self, rel: &Path) -> Result<Option<Meta>> {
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
    pub(crate) fn read(&self, rel: &Path, limit: u64) -> Result<Vec<u8>> {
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

    fn hash(&self, rel: &Path) -> Result<[u8; 32]> {
        let dir = open_parent(&self.root, rel, false)?;
        hash_at(&dir, rel.file_name().context("Empty path")?)
    }

    fn link(&self, rel: &Path) -> Result<OsString> {
        let dir = open_parent(&self.root, rel, false)?;
        read_link_at(&dir, rel.file_name().context("Empty path")?)
    }

    /// Open a folder below the root in one step, refusing links on the way.
    fn folder(&self, rel: &Path) -> Result<OwnedFd> {
        let path = cstr(rel.as_os_str())?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        // SAFETY: valid descriptor and path; the result is checked.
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
    pub(crate) fn walk(&self) -> Result<BTreeMap<PathBuf, Meta>> {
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
    fn gone(&self, rel: &Path) -> Result<bool> {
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
fn unread(a: &BTreeMap<PathBuf, Meta>, b: &BTreeMap<PathBuf, Meta>) -> Vec<PathBuf> {
    a.iter()
        .chain(b)
        .filter(|(_, meta)| meta.kind == Kind::Dir)
        .map(|(path, _)| path.clone())
        .collect()
}

fn hash_at(dir: &OwnedFd, name: &OsStr) -> Result<[u8; 32]> {
    let fd = open_at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    let mut file = File::from(fd);
    ensure!(file.metadata()?.is_file(), "Not a regular file");
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().into())
}

/// The exact content a file must still have before it is replaced. Size and
/// time are not enough: sync tools restore timestamps.
struct Content {
    size: u64,
    exec: bool,
    hash: [u8; 32],
}

impl Content {
    fn at(&self, dir: &OwnedFd, name: &OsStr) -> bool {
        stat_at(dir, name).is_ok_and(|meta| {
            meta.is_some_and(|m| {
                m.is_file() && m.size == self.size && (m.exec() == self.exec || !keeps_modes(dir))
            })
        }) && hash_at(dir, name).is_ok_and(|hash| hash == self.hash)
    }
}

// ---------------------------------------------------------------------------
// Comparison

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn same_file(a: &Tree, am: &Meta, b: &Tree, bm: &Meta, rel: &Path) -> Result<bool> {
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

/// Paths whose content tools run without asking: hooks, build scripts,
/// editor tasks and shell environment files.
fn runs_code(rel: &Path, exec: bool) -> bool {
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    exec || matches!(
        name.as_str(),
        "build.rs"
            | "Makefile"
            | "makefile"
            | "GNUmakefile"
            | "justfile"
            | "Justfile"
            | ".envrc"
            | "package.json"
            | ".pre-commit-config.yaml"
            | "setup.py"
            | "Cargo.toml"
            | "build.gradle"
            | "Podfile"
            | "pyproject.toml"
            | "Rakefile"
            | "Gemfile"
            | "mise.toml"
            | ".mise.toml"
            | ".tool-versions"
            | ".gitattributes"
            | ".gitmodules"
            | ".npmrc"
            | ".mcp.json"
            | "AGENTS.md"
            | "agents.md"
            | "AGENTS.override.md"
            | "agents.override.md"
            | "CLAUDE.md"
            | "claude.md"
            | "rust-toolchain"
            | "rust-toolchain.toml"
    ) || name.ends_with(".sh")
        || name.ends_with(".mk")
        // Editor, agent and CI folders at any depth.
        || rel.iter().any(|part| {
            matches!(
                folded(part).as_str(),
                ".vscode" | ".idea" | ".cargo" | ".husky" | ".helix" | ".claude" | ".cursor" | ".devcontainer" | ".github"
            )
        })
}

fn rel_string(rel: &Path) -> String {
    rel.to_string_lossy().into_owned()
}

/// Digest of the exact bytes and executable bit the owner reviews.
fn digest(data: &[u8], exec: bool) -> String {
    let mut hasher = Sha256::new();
    hasher.update(Sha256::digest(data));
    hasher.update([u8::from(exec)]);
    hex(&hasher.finalize())
}

fn text_diff(rel: &str, old: &[u8], new: &[u8]) -> Option<String> {
    let (old, new) = (
        std::str::from_utf8(old).ok()?,
        std::str::from_utf8(new).ok()?,
    );
    let patch = diffy::create_patch(old, new).to_string();
    let body = patch.splitn(3, '\n').nth(2).unwrap_or("");
    Some(format!("--- a/{rel}\n+++ b/{rel}\n{body}"))
}

/// Every reviewable difference between `base` and `work`, and whether the
/// list was cut short.
pub fn changes(layout: &Layout) -> Result<(Vec<Change>, bool)> {
    let base = Tree::open(&layout.base)?;
    let work = Tree::open(&layout.work)?;
    let original = (layout.original.canonicalize().map_err(anyhow::Error::from))
        .and_then(|path| Tree::open(&path))
        .context("The project folder is missing")?;
    let (before, after) = (base.walk()?, work.walk()?);
    let unread = unread(&before, &after);
    let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
    let mut out = Vec::new();
    let mut diff_bytes = 0usize;
    let mut truncated = false;
    for rel in paths {
        let (b, w) = (before.get(rel), after.get(rel));
        let folder = |m: Option<&Meta>| m.is_some_and(|m| m.kind == Kind::Dir);
        if (folder(b) && folder(w)) || unread.iter().any(|d| d != rel && rel.starts_with(d)) {
            continue;
        }
        if let (Some(bm), Some(wm)) = (b, w)
            && bm.kind == wm.kind
            && (bm.same_stat(wm) || (bm.kind == Kind::Link && base.link(rel)? == work.link(rel)?))
        {
            continue;
        }
        let path = rel_string(rel);
        let mut change = Change {
            path: path.clone(),
            status: "modified",
            conflict: false,
            runs_code: runs_code(rel, w.is_some_and(Meta::exec)),
            applicable: false,
            diff: None,
            note: None,
            digest: "deleted".into(),
        };
        let link =
            b.is_some_and(|m| m.kind == Kind::Link) || w.is_some_and(|m| m.kind == Kind::Link);
        let special =
            b.is_some_and(|m| m.kind == Kind::Other) || w.is_some_and(|m| m.kind == Kind::Other);
        let closed = folder(b) || folder(w);
        if link || special || closed {
            if out.len() >= MAX_FILES {
                truncated = true;
                break;
            }
            change.status = if link { "symlink" } else { "binary" };
            change.digest = "unavailable".into();
            change.note = Some(if link {
                "Symbolic links are not applied. Create it yourself if you want it.".into()
            } else if closed {
                "This folder cannot be read, so its changes are not shown.".into()
            } else {
                "Special files are not applied.".into()
            });
            out.push(change);
            continue;
        }
        let fits = |m: Option<&Meta>| m.is_none_or(|m| m.size <= MAX_CONTENT);
        if !fits(b) || !fits(w) {
            if out.len() >= MAX_FILES {
                truncated = true;
                break;
            }
            change.digest = "unavailable".into();
            change.note = Some("Too large to review here. Copy it yourself after checking.".into());
            out.push(change);
            continue;
        }
        // Read each side once. The digest, the diff and the status all come
        // from these buffers, so the owner approves exactly what is shown.
        let old = b.map(|_| base.read(rel, MAX_CONTENT)).transpose()?;
        let new = match w {
            Some(_) => match work.read(rel, MAX_CONTENT) {
                Ok(data) => Some(data),
                // The job removed or replaced it while we looked.
                Err(_) => continue,
            },
            None => None,
        };
        let exec = w.is_some_and(Meta::exec);
        if let (Some(old), Some(new), Some(bm)) = (&old, &new, b)
            && old == new
            && bm.exec() == exec
        {
            continue;
        }
        if out.len() >= MAX_FILES {
            truncated = true;
            break;
        }
        if let Some(new) = &new {
            change.digest = digest(new, exec);
        }
        change.status = match (&old, &new) {
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            (Some(old), Some(new)) if old == new => "mode",
            _ => "modified",
        };
        match change.status {
            "deleted" => change.applicable = true,
            "mode" => {
                change.applicable = true;
                change.note = Some(if exec {
                    "Made executable. The content is unchanged.".into()
                } else {
                    "No longer executable. The content is unchanged.".into()
                });
            }
            _ if old.as_ref().is_some_and(|d| d.len() as u64 > MAX_FILE_DIFF)
                || new.as_ref().is_some_and(|d| d.len() as u64 > MAX_FILE_DIFF) =>
            {
                change.note = Some("Too large to show. Copy it yourself after checking.".into());
            }
            _ => {
                let empty = Vec::new();
                match text_diff(
                    &path,
                    old.as_ref().unwrap_or(&empty),
                    new.as_ref().unwrap_or(&empty),
                ) {
                    Some(diff) if diff_bytes + diff.len() <= MAX_TOTAL_DIFF => {
                        diff_bytes += diff.len();
                        change.diff = Some(diff);
                        change.applicable = true;
                    }
                    Some(_) => {
                        change.note = Some(
                            "Too many changes to show at once. Apply some and refresh.".into(),
                        );
                    }
                    None => {
                        change.status = "binary";
                        change.note = Some(
                            "Binary files are not applied. Copy it yourself after checking.".into(),
                        );
                    }
                }
            }
        }
        // The owner may have edited the original since the copy was made.
        let same = original.meta(rel).and_then(|current| match (b, &current) {
            (None, None) => Ok(true),
            (Some(bm), Some(om)) => same_file(&base, bm, &original, om, rel),
            _ => Ok(false),
        });
        change.conflict = !matches!(same, Ok(true));
        if change.conflict {
            change.applicable = false;
            change.note = Some(match same {
                Ok(_) => CONFLICT.into(),
                Err(error) => format!("The original cannot be read: {error}"),
            });
        }
        out.push(change);
    }
    Ok((out, truncated))
}

// ---------------------------------------------------------------------------
// Apply

/// Check a relative path from the client: plain components only.
fn clean(path: &str) -> Result<PathBuf> {
    let rel = PathBuf::from(path);
    ensure!(
        !path.is_empty()
            && rel
                .components()
                .all(|c| matches!(c, Component::Normal(n) if !skipped(n))),
        "Invalid path"
    );
    Ok(rel)
}

fn write_file(root: &OwnedFd, rel: &Path, data: &[u8], exec: bool) -> Result<()> {
    let dir = open_parent(root, rel, true)?;
    let name = rel.file_name().context("Empty path")?;
    let tmp = stage(&dir, name, data, exec)?;
    let placed = rename_at(&dir, &tmp, name, 0);
    if placed.is_err() {
        let _ = unlink_at(&dir, &tmp, 0);
    }
    placed
}

/// Write the new content next to `name`, with the permissions it will have.
fn stage(dir: &OwnedFd, name: &OsStr, data: &[u8], exec: bool) -> Result<OsString> {
    let existing = stat_at(dir, name)?;
    ensure!(
        existing.is_none_or(|m| m.kind == Kind::File),
        "A folder or link is in the way"
    );
    let mut perm = existing.map_or(0o644, |m| m.mode & 0o777);
    perm = if exec {
        perm | ((perm & 0o444) >> 2)
    } else {
        perm & !0o111
    };
    let tmp = spare_name();
    let fd = open_at(
        dir,
        &tmp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let mut file = File::from(fd);
    let written = (|| -> Result<()> {
        file.write_all(data)?;
        // SAFETY: valid descriptor.
        if unsafe { libc::fchmod(file.as_raw_fd(), perm as libc::mode_t) } != 0 {
            return Err(last_error("Cannot set permissions"));
        }
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = unlink_at(dir, &tmp, 0);
        return Err(error);
    }
    Ok(tmp)
}

fn spare_name() -> OsString {
    OsString::from(format!(
        ".helix-apply-{}-{}",
        std::process::id(),
        rand_suffix()
    ))
}

fn unsupported(error: &anyhow::Error) -> bool {
    matches!(
        errno(error),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL)
    )
}

/// New content and whether it is executable, or nothing for a deletion.
type Next<'a> = Option<(&'a [u8], bool)>;

/// Put `next` in place of `old`, or delete `old`. What was there is moved
/// aside and compared first, so a save by the owner at any moment survives.
fn exchange(dir: &OwnedFd, name: &OsStr, old: Option<&Content>, next: Next) -> Result<()> {
    let new = next.map(|(data, exec)| Content {
        size: data.len() as u64,
        exec,
        hash: Sha256::digest(data).into(),
    });
    let tmp = match next {
        Some((data, exec)) => stage(dir, name, data, exec)?,
        None => spare_name(),
    };
    let flags = match (old, &new) {
        (Some(_), Some(_)) => libc::RENAME_SWAP,
        _ => libc::RENAME_EXCL,
    };
    let swap = |flags| match new {
        Some(_) => rename_at(dir, &tmp, name, flags),
        None => rename_at(dir, name, &tmp, flags),
    };
    // Without an exchange only this check protects a late save.
    if let (Some(old), Some(_)) = (old, &new)
        && !old.at(dir, name)
    {
        let _ = unlink_at(dir, &tmp, 0);
        bail!(CONFLICT);
    }
    let discard_new = || {
        if new.as_ref().is_some_and(|new| new.at(dir, &tmp)) {
            let _ = unlink_at(dir, &tmp, 0);
        }
    };
    if let Err(error) = swap(flags) {
        // Other file systems: check, then replace.
        let same = || match old {
            Some(old) => old.at(dir, name),
            None => stat_at(dir, name).is_ok_and(|m| m.is_none()),
        };
        let result = match errno(&error) {
            Some(libc::EEXIST | libc::ENOENT) => Err(anyhow::anyhow!(CONFLICT)),
            _ if unsupported(&error) && !same() => Err(anyhow::anyhow!(CONFLICT)),
            _ if unsupported(&error) && new.is_none() => unlink_at(dir, name, 0),
            _ if unsupported(&error) => swap(0),
            _ => Err(error),
        };
        // Nothing was exchanged, so the spare file is still ours.
        if result.is_err() && new.is_some() {
            let _ = unlink_at(dir, &tmp, 0);
        }
        return result;
    }
    let Some(old) = old else {
        return Ok(());
    };
    // FAT reports success for an exchange but replaces the file.
    let displaced =
        stat_at(dir, &tmp).with_context(|| format!("Cannot check {}", tmp.display()))?;
    if new.is_some() && displaced.is_none() {
        return Ok(());
    }
    if old.at(dir, &tmp) {
        return unlink_at(dir, &tmp, 0);
    }
    // Someone saved in the meantime: put that version back.
    let back = match new {
        Some(_) => rename_at(dir, &tmp, name, libc::RENAME_SWAP),
        None => rename_at(dir, &tmp, name, libc::RENAME_EXCL),
    };
    discard_new();
    if back.is_err() || stat_at(dir, &tmp)?.is_some() {
        bail!("{CONFLICT} Another version is in {}", tmp.display());
    }
    bail!(CONFLICT)
}

fn remove_file(root: &OwnedFd, rel: &Path) -> Result<()> {
    let dir = open_parent(root, rel, false)?;
    let name = rel.file_name().context("Empty path")?;
    match stat_at(&dir, name)? {
        None => Ok(()),
        Some(m) if m.kind == Kind::File => unlink_at(&dir, name, 0),
        Some(_) => bail!("Not a regular file"),
    }
}

fn rand_suffix() -> String {
    let mut bytes = [0u8; 8];
    // SAFETY: fills the buffer.
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    hex(&bytes)
}

/// Apply reviewed files to the original. Each entry pairs a path with the
/// digest the owner saw; a file that changed since then is skipped.
pub fn apply(layout: &Layout, files: &[(String, String)]) -> Result<Applied> {
    apply_scanned(layout, &changes(layout)?.0, files)
}

fn apply_scanned(
    layout: &Layout,
    current: &[Change],
    files: &[(String, String)],
) -> Result<Applied> {
    let by_path: BTreeMap<&str, &Change> = current.iter().map(|c| (c.path.as_str(), c)).collect();
    let work = Tree::open(&layout.work)?;
    let original = Tree::open(&layout.original.canonicalize()?)?;
    let base = Tree::open(&layout.base)?;
    // The scan and earlier files take time, and the owner may save meanwhile.
    let starting = |rel: &Path| -> Result<Option<Content>> {
        let old = match base.meta(rel)? {
            Some(meta) => Some(Content {
                size: meta.size,
                exec: meta.exec(),
                hash: base.hash(rel)?,
            }),
            None => None,
        };
        let same = match (&old, original.meta(rel)?) {
            (None, None) => true,
            (Some(old), Some(_)) => old.at(
                &open_parent(&original.root, rel, false)?,
                rel.file_name().context("Empty path")?,
            ),
            _ => false,
        };
        ensure!(same, CONFLICT);
        Ok(old)
    };
    let mut result = Applied::default();
    // Deletions first, so a file replaced by a folder of the same name works.
    let mut order: Vec<&(String, String)> = files.iter().collect();
    order.sort_by_key(|(path, _)| {
        by_path
            .get(path.as_str())
            .is_none_or(|c| c.status != "deleted")
    });
    for (path, digest) in order {
        let skip = |reason: &str| (path.clone(), reason.to_owned());
        let Ok(rel) = clean(path) else {
            result.skipped.push(skip("Invalid path"));
            continue;
        };
        let Some(change) = by_path.get(path.as_str()) else {
            result.skipped.push(skip("No longer changed"));
            continue;
        };
        if !change.applicable {
            result
                .skipped
                .push(skip(change.note.as_deref().unwrap_or("Not applicable")));
            continue;
        }
        if change.digest != *digest {
            result.skipped.push(skip("Changed since review; refresh"));
            continue;
        }
        let outcome = (|| -> Result<Result<()>> {
            // Read once and check these exact bytes against the review.
            let next = if change.status == "deleted" {
                ensure!(work.gone(&rel)?, "Changed since review; refresh");
                None
            } else {
                let meta = work.meta(&rel)?;
                let meta = meta.context("Changed since review; refresh")?;
                Some((work.read(&rel, MAX_CONTENT)?, meta.exec()))
            };
            if let Some((data, exec)) = &next {
                ensure!(
                    self::digest(data, *exec) == *digest,
                    "Changed since review; refresh"
                );
            }
            let old = starting(&rel)?;
            let dir = open_parent(&original.root, &rel, next.is_some())?;
            let name = rel.file_name().context("Empty path")?;
            let content = next.as_ref().map(|(data, exec)| (data.as_slice(), *exec));
            exchange(&dir, name, old.as_ref(), content)?;
            Ok(match content {
                Some((data, exec)) => write_file(&base.root, &rel, data, exec),
                None => remove_file(&base.root, &rel),
            })
        })();
        match outcome {
            Ok(recorded) => {
                // The original has the change; the file shows as a conflict
                // until the copy is reset.
                if let Err(error) = recorded {
                    eprintln!("Unable to record an applied file: {error:#}");
                }
                result.applied.push(path.clone());
            }
            Err(error) => result.skipped.push(skip(&error.to_string())),
        }
    }
    Ok(result)
}

/// Put reviewed files in the copy back to their starting state. The original
/// folder is not touched. A file that changed since the review is skipped.
pub fn discard(layout: &Layout, files: &[(String, String)]) -> Result<Applied> {
    let (current, _) = changes(layout)?;
    let by_path: BTreeMap<&str, &Change> = current.iter().map(|c| (c.path.as_str(), c)).collect();
    let base = Tree::open(&layout.base)?;
    let copy = Tree::open(&layout.work)?;
    let work = open_root(&layout.work)?;
    let mut result = Applied::default();
    for (path, digest) in files {
        let skip = |reason: &str| (path.clone(), reason.to_owned());
        let outcome = match (clean(path), by_path.get(path.as_str())) {
            (Err(_), _) => Err(skip("Invalid path")),
            (_, None) => Err(skip("No longer changed")),
            (_, Some(change)) if change.digest == "unavailable" => {
                Err(skip("This file can only be discarded with Discard All"))
            }
            (_, Some(change)) if change.digest != *digest => {
                Err(skip("Changed since review; refresh"))
            }
            (Ok(rel), Some(change)) => (|| -> Result<()> {
                // The scan takes time: check the bytes again before replacing them.
                let meta = copy.meta(&rel)?;
                match meta {
                    Some(meta) if change.status != "deleted" => {
                        let data = copy.read(&rel, MAX_CONTENT)?;
                        ensure!(
                            self::digest(&data, meta.exec()) == *digest,
                            "Changed since review; refresh"
                        );
                    }
                    None if change.status == "deleted" => {}
                    _ => bail!("Changed since review; refresh"),
                }
                match base.meta(&rel)? {
                    Some(meta) => {
                        let data = base.read(&rel, MAX_CONTENT)?;
                        write_file(&work, &rel, &data, meta.exec())
                    }
                    None => remove_file(&work, &rel),
                }
            })()
            .map_err(|e| skip(&e.to_string())),
        };
        match outcome {
            Ok(()) => result.applied.push(path.clone()),
            Err(skipped) => result.skipped.push(skipped),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn layout() -> (tempfile::TempDir, Layout) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let original = root.join("original");
        fs::create_dir_all(original.join("src")).unwrap();
        fs::write(original.join("src/lib.rs"), "fn a() {}\n").unwrap();
        fs::write(original.join("README.md"), "hello\n").unwrap();
        let layout = Layout {
            original,
            base: root.join("store/base"),
            work: root.join("store/workspace"),
        };
        create(&layout).unwrap();
        (dir, layout)
    }

    fn entries(changes: &[Change]) -> Vec<(&str, &str)> {
        changes
            .iter()
            .map(|c| (c.path.as_str(), c.status))
            .collect()
    }

    fn reviewed(changes: &[Change]) -> Vec<(String, String)> {
        changes
            .iter()
            .map(|c| (c.path.clone(), c.digest.clone()))
            .collect()
    }

    /// Only APFS exchanges two files. FAT reports success and replaces one.
    #[test]
    fn apply_works_on_external_volumes() {
        struct Volume(PathBuf);
        impl Drop for Volume {
            fn drop(&mut self) {
                let _ = hdiutil(&["detach", "-quiet", "-force"], &self.0);
            }
        }
        fn hdiutil(args: &[&str], path: &Path) -> bool {
            std::process::Command::new("/usr/bin/hdiutil")
                .args(args)
                .arg(path)
                .status()
                .is_ok_and(|s| s.success())
        }
        for kind in ["MS-DOS", "ExFAT", "HFS+"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (image, disk) = (root.join("disk.dmg"), root.join("disk"));
            fs::create_dir(&disk).unwrap();
            let new = ["create", "-quiet", "-size", "20m", "-fs", kind];
            assert!(hdiutil(&new, &image), "{kind}");
            let mount = ["attach", "-quiet", "-nobrowse", "-mountpoint"];
            let mount = [&mount[..], &[disk.to_str().unwrap()]].concat();
            assert!(hdiutil(&mount, &image), "{kind}");
            let _volume = Volume(disk.clone());
            let layout = Layout {
                original: disk.join("original"),
                base: root.join("store/base"),
                work: root.join("store/workspace"),
            };
            fs::create_dir(&layout.original).unwrap();
            fs::write(layout.original.join("edited"), "first").unwrap();
            fs::write(layout.original.join("deleted"), "old").unwrap();
            create(&layout).unwrap();
            fs::remove_file(layout.work.join("deleted")).unwrap();
            // FAT and exFAT keep no executable bit, which must not look like
            // an edit by the owner when a file is applied again.
            for text in ["second", "third"] {
                for name in ["edited", "added"] {
                    let path = layout.work.join(name);
                    let _ = fs::remove_file(&path);
                    fs::write(path, text).unwrap();
                }
                let files = reviewed(&changes(&layout).unwrap().0);
                let result = apply(&layout, &files).unwrap();
                assert!(result.skipped.is_empty(), "{kind}: {result:?}");
                for name in ["edited", "added"] {
                    let path = layout.original.join(name);
                    assert_eq!(fs::read_to_string(path).unwrap(), text, "{kind}");
                }
            }
            assert!(!layout.original.join("deleted").exists(), "{kind}");
        }
    }

    #[test]
    fn discard_restores_one_reviewed_file_and_leaves_the_rest() {
        let (_dir, layout) = layout();
        fs::write(layout.work.join("README.md"), "changed\n").unwrap();
        fs::write(layout.work.join("src/lib.rs"), "fn b() {}\n").unwrap();
        fs::write(layout.work.join("new.txt"), "new\n").unwrap();
        let (list, _) = changes(&layout).unwrap();
        let pick = |name: &str| {
            let change = list.iter().find(|c| c.path == name).unwrap();
            (change.path.clone(), change.digest.clone())
        };
        let done = discard(&layout, &[pick("README.md"), pick("new.txt")]).unwrap();
        assert_eq!(done.applied, ["README.md", "new.txt"]);
        assert_eq!(
            fs::read_to_string(layout.work.join("README.md")).unwrap(),
            "hello\n"
        );
        assert!(!layout.work.join("new.txt").exists());
        assert_eq!(
            fs::read_to_string(layout.work.join("src/lib.rs")).unwrap(),
            "fn b() {}\n"
        );
        let stale = discard(&layout, &[("src/lib.rs".into(), "old".into())]).unwrap();
        assert!(stale.applied.is_empty() && stale.skipped.len() == 1);
    }

    #[test]
    fn reviewed_changes_reach_the_original_only_when_applied() {
        let (_dir, l) = layout();
        assert!(changes(&l).unwrap().0.is_empty());
        fs::write(l.work.join("src/lib.rs"), "fn b() {}\n").unwrap();
        fs::write(l.work.join("new.txt"), "new\n").unwrap();
        fs::remove_file(l.work.join("README.md")).unwrap();
        fs::create_dir_all(l.work.join("target/debug")).unwrap();
        fs::write(l.work.join("target/debug/out"), "x").unwrap();
        let (list, truncated) = changes(&l).unwrap();
        assert!(!truncated);
        assert_eq!(
            entries(&list),
            [
                ("README.md", "deleted"),
                ("new.txt", "added"),
                ("src/lib.rs", "modified")
            ]
        );
        assert!(list[2].diff.as_deref().unwrap().contains("+fn b() {}"));
        assert_eq!(
            fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
            "fn a() {}\n"
        );

        let files: Vec<(String, String)> = list
            .iter()
            .map(|c| (c.path.clone(), c.digest.clone()))
            .collect();
        let done = apply(&l, &files).unwrap();
        assert_eq!(done.applied.len(), 3, "{:?}", done.skipped);
        assert_eq!(
            fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
            "fn b() {}\n"
        );
        assert!(!l.original.join("README.md").exists());
        assert!(!l.original.join("target").exists());
        assert!(changes(&l).unwrap().0.is_empty());
    }

    #[test]
    fn a_file_changed_after_review_is_not_applied() {
        let (_dir, l) = layout();
        fs::write(l.work.join("src/lib.rs"), "reviewed\n").unwrap();
        let digest = changes(&l).unwrap().0[0].digest.clone();
        fs::write(l.work.join("src/lib.rs"), "swapped\n").unwrap();
        let done = apply(&l, &[("src/lib.rs".into(), digest)]).unwrap();
        assert!(done.applied.is_empty());
        assert_eq!(
            fs::read_to_string(l.original.join("src/lib.rs")).unwrap(),
            "fn a() {}\n"
        );
    }

    #[test]
    fn owner_edits_in_the_original_are_conflicts() {
        let (_dir, l) = layout();
        fs::write(l.work.join("README.md"), "agent\n").unwrap();
        fs::write(l.original.join("README.md"), "owner\n").unwrap();
        let list = changes(&l).unwrap().0;
        assert!(list[0].conflict && !list[0].applicable);
        let done = apply(&l, &[("README.md".into(), list[0].digest.clone())]).unwrap();
        assert!(done.applied.is_empty());
        assert_eq!(
            fs::read_to_string(l.original.join("README.md")).unwrap(),
            "owner\n"
        );
    }

    #[test]
    fn owner_edits_saved_while_applying_are_kept() {
        let (_dir, l) = layout();
        fs::write(l.work.join("README.md"), "agent\n").unwrap();
        fs::write(l.work.join("new.txt"), "agent\n").unwrap();
        fs::remove_file(l.work.join("src/lib.rs")).unwrap();
        let list = changes(&l).unwrap().0;
        let files: Vec<(String, String)> = list
            .iter()
            .map(|c| (c.path.clone(), c.digest.clone()))
            .collect();
        // The owner saves after the scan and before the files are written.
        for name in ["README.md", "new.txt", "src/lib.rs"] {
            fs::write(l.original.join(name), "owner\n").unwrap();
        }
        let done = apply_scanned(&l, &list, &files).unwrap();
        for name in ["README.md", "new.txt", "src/lib.rs"] {
            assert_eq!(
                fs::read_to_string(l.original.join(name)).ok().as_deref(),
                Some("owner\n"),
                "{name}"
            );
        }
        assert!(done.applied.is_empty(), "{:?}", done.applied);
        assert!(done.skipped.iter().all(|(_, why)| why == CONFLICT));
        assert_eq!(fs::read_dir(&l.original).unwrap().count(), 3);
        assert!(changes(&l).unwrap().0.iter().all(|c| c.conflict));
    }

    #[test]
    fn an_edit_that_keeps_size_and_time_is_still_a_conflict() {
        let (_dir, l) = layout();
        fs::write(l.work.join("README.md"), "agent\n").unwrap();
        fs::remove_file(l.work.join("src/lib.rs")).unwrap();
        // Sync tools restore timestamps.
        for (name, text) in [("README.md", "owner\n"), ("src/lib.rs", "fn z() {}\n")] {
            let path = l.original.join(name);
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
        }
        let list = changes(&l).unwrap().0;
        let done = apply(&l, &reviewed(&list)).unwrap();
        assert!(done.applied.is_empty(), "{:?}", done.applied);
        assert_eq!(
            fs::read_to_string(l.original.join("README.md")).unwrap(),
            "owner\n"
        );
        assert!(l.original.join("src/lib.rs").exists());
    }

    #[test]
    fn a_file_the_task_made_again_is_not_deleted() {
        let (_dir, l) = layout();
        fs::write(l.original.join("NOTES.md"), "notes\n").unwrap();
        reset(&l).unwrap();
        for name in ["NOTES.md", "README.md"] {
            fs::remove_file(l.work.join(name)).unwrap();
        }
        let list = changes(&l).unwrap().0;
        for name in ["NOTES.md", "README.md"] {
            fs::write(l.work.join(name), "again\n").unwrap();
        }
        let done = apply_scanned(&l, &list, &reviewed(&list)).unwrap();
        assert!(done.applied.is_empty(), "{:?}", done.applied);
        assert!(l.original.join("NOTES.md").exists());
        assert!(l.original.join("README.md").exists());
    }

    #[test]
    fn a_skipped_file_leaves_no_folder_behind() {
        let (_dir, l) = layout();
        fs::write(l.work.join("src/lib.rs"), "agent\n").unwrap();
        let list = changes(&l).unwrap().0;
        fs::remove_dir_all(l.original.join("src")).unwrap();
        let done = apply_scanned(&l, &list, &reviewed(&list)).unwrap();
        assert!(done.applied.is_empty());
        assert!(!l.original.join("src").exists());
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_not_a_deletion() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        let lock = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        lock(&l.work.join("src"), 0);
        let list = changes(&l).unwrap().0;
        lock(&l.work.join("src"), 0o755);
        assert_eq!(entries(&list), [("src", "binary")]);
        assert!(!list[0].applicable);

        lock(&l.original.join("src"), 0);
        refresh(&l).unwrap();
        lock(&l.original.join("src"), 0o755);
        assert!(l.work.join("src/lib.rs").exists());
        assert!(l.base.join("src/lib.rs").exists());
    }

    #[test]
    fn a_folder_can_replace_a_file() {
        let (_dir, l) = layout();
        fs::remove_file(l.work.join("README.md")).unwrap();
        fs::create_dir(l.work.join("README.md")).unwrap();
        fs::write(l.work.join("README.md/part"), "x\n").unwrap();
        // The new path is free only once the file is gone.
        for _ in 0..2 {
            let list = changes(&l).unwrap().0;
            apply(&l, &reviewed(&list)).unwrap();
        }
        assert!(l.original.join("README.md/part").exists());
        assert!(changes(&l).unwrap().0.is_empty());
    }

    #[test]
    fn a_rename_that_changes_only_case_is_applied() {
        let (_dir, l) = layout();
        fs::rename(l.work.join("README.md"), l.work.join("readme.md")).unwrap();
        for _ in 0..2 {
            let list = changes(&l).unwrap().0;
            apply(&l, &reviewed(&list)).unwrap();
        }
        let names = names(&open_root(&l.original).unwrap()).unwrap();
        assert!(names.iter().any(|n| n == "readme.md"), "{names:?}");
        assert!(changes(&l).unwrap().0.is_empty());
    }

    #[test]
    fn a_locked_folder_in_the_original_keeps_the_rest_reviewable() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        fs::write(l.work.join("README.md"), "agent\n").unwrap();
        fs::write(l.work.join("src/lib.rs"), "agent\n").unwrap();
        let src = l.original.join("src");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o000)).unwrap();
        let list = changes(&l);
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        let list = list.unwrap().0;
        assert!(list[0].applicable && !list[0].conflict);
        assert!(list[1].conflict && !list[1].applicable);
    }

    #[test]
    fn deep_folders_are_compared_and_deleted() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        // Deeper than the descriptor limit and longer than PATH_MAX.
        let mut dir = open_root(&l.work).unwrap();
        for _ in 0..280 {
            let name = OsStr::new("deep");
            // SAFETY: valid descriptor and name.
            unsafe { libc::mkdirat(dir.as_raw_fd(), c"deep".as_ptr(), 0o755) };
            dir = open_subdir(&dir, name).unwrap();
        }
        let flags = libc::O_WRONLY | libc::O_CREAT;
        open_at(&dir, OsStr::new("file"), flags, 0o600).unwrap();
        assert_eq!(changes(&l).unwrap().0.len(), 1);
        fs::set_permissions(&l.work, fs::Permissions::from_mode(0o000)).unwrap();
        reset(&l).unwrap();
        assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
    }

    /// The service runs with 256 descriptors. Run the tests under
    /// `ulimit -n 256` to check that limit here.
    #[test]
    fn many_folders_are_compared_and_deleted() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        for n in 0..600 {
            let dir = l.original.join(format!("packages/{n}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("index"), "x").unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        }
        reset(&l).unwrap();
        for n in 0..600 {
            fs::write(l.work.join(format!("packages/{n}/index")), "agent").unwrap();
        }
        assert_eq!(changes(&l).unwrap().0.len(), 600);
        reset(&l).unwrap();
        assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
        for n in 0..600 {
            let dir = l.original.join(format!("packages/{n}"));
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn a_project_locked_in_finder_gets_a_copy() {
        let (_dir, l) = layout();
        let flags = |path: &Path, value: &str| {
            let done = std::process::Command::new("/usr/bin/chflags")
                .arg(value)
                .arg(path)
                .status();
            assert!(done.unwrap().success());
        };
        let locked = [l.original.join("README.md"), l.original.join("src")];
        for path in locked.iter().chain([&l.original]) {
            flags(path, "uchg");
        }
        let first = reset(&l);
        let second = reset(&l);
        let left = fs::read_dir(l.work.parent().unwrap()).unwrap().count();
        let kept = fs::write(l.original.join("README.md"), "x").is_err();
        for path in [&l.original].into_iter().chain(&locked) {
            flags(path, "nouchg");
        }
        assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
        assert_eq!(left, 2);
        assert!(kept, "The original stays locked");
        assert!(changes(&l).unwrap().0.is_empty());
    }

    #[test]
    fn a_save_at_the_moment_of_the_exchange_is_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = open_root(dir.path()).unwrap();
        let file = dir.path().join("file");
        let name = OsStr::new("file");
        let old = Content {
            size: 4,
            exec: false,
            hash: Sha256::digest("base").into(),
        };
        let cases: [(Option<&Content>, Next); 3] = [
            (Some(&old), Some((b"next", false))),
            (Some(&old), None),
            (None, Some((b"next", false))),
        ];
        for (old, next) in cases {
            fs::write(&file, "save").unwrap();
            let error = exchange(&root, name, old, next).unwrap_err();
            assert_eq!(error.to_string(), CONFLICT);
            assert_eq!(fs::read_to_string(&file).unwrap(), "save");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        fs::write(&file, "base").unwrap();
        exchange(&root, name, Some(&old), Some((b"next", false))).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "next");
        fs::write(&file, "base").unwrap();
        exchange(&root, name, Some(&old), None).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_interrupted_copy_is_made_again() {
        let (_dir, l) = layout();
        // Stopped between the two clones, or between the two removals.
        fs::remove_dir_all(&l.work).unwrap();
        fs::write(l.base.join("README.md"), "older state\n").unwrap();
        create(&l).unwrap();
        assert!(changes(&l).unwrap().0.is_empty());
        assert_eq!(
            fs::read_to_string(l.work.join("README.md")).unwrap(),
            "hello\n"
        );
    }

    #[test]
    fn a_reset_never_leaves_part_of_the_copy_in_use() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        // Tools such as Go keep read-only folders, which cannot be emptied.
        let locked = l.work.join("cache");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("module"), "x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        fs::write(l.work.join("README.md"), "agent\n").unwrap();
        let result = reset(&l);
        assert!(result.is_ok(), "{result:?}");
        assert!(!l.work.join("cache").exists());
        assert!(changes(&l).unwrap().0.is_empty());
        assert_eq!(fs::read_dir(l.work.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    fn links_are_shown_but_never_followed_or_applied() {
        let (dir, l) = layout();
        let secret = dir.path().join("secret");
        fs::write(&secret, "private").unwrap();
        // A job replaces a folder with a link to a secret location.
        fs::remove_dir_all(l.work.join("src")).unwrap();
        std::os::unix::fs::symlink(dir.path(), l.work.join("src")).unwrap();
        std::os::unix::fs::symlink(&secret, l.work.join("key")).unwrap();
        let list = changes(&l).unwrap().0;
        assert!(
            list.iter()
                .all(|c| c.diff.as_deref().is_none_or(|d| !d.contains("private")))
        );
        let link = list.iter().find(|c| c.path == "key").unwrap();
        assert_eq!(link.status, "symlink");
        let files: Vec<(String, String)> = list
            .iter()
            .map(|c| (c.path.clone(), c.digest.clone()))
            .collect();
        let done = apply(&l, &files).unwrap();
        assert!(!done.applied.iter().any(|p| p == "key" || p == "src"));
        assert!(!l.original.join("key").exists());
    }

    #[test]
    fn hooks_and_build_scripts_are_flagged_and_git_is_ignored() {
        let (_dir, l) = layout();
        fs::create_dir_all(l.work.join(".git/hooks")).unwrap();
        fs::write(l.work.join(".git/hooks/pre-commit"), "evil").unwrap();
        fs::write(l.work.join("build.rs"), "fn main() {}\n").unwrap();
        let list = changes(&l).unwrap().0;
        assert_eq!(entries(&list), [("build.rs", "added")]);
        assert!(list[0].runs_code);
        assert!(
            apply(&l, &[(".git/hooks/pre-commit".into(), "x".into())])
                .unwrap()
                .applied
                .is_empty()
        );
    }

    #[test]
    fn case_and_invisible_variants_of_git_are_ignored() {
        let (_dir, l) = layout();
        fs::create_dir_all(l.work.join(".Git/hooks")).unwrap();
        fs::write(l.work.join(".Git/config"), "[core]\nfsmonitor = evil\n").unwrap();
        fs::create_dir_all(l.work.join("TARGET")).unwrap();
        fs::write(l.work.join("TARGET/out"), "x").unwrap();
        assert!(changes(&l).unwrap().0.is_empty());
        assert!(clean(".GIT/config").is_err());
        assert!(clean(".g\u{200c}it/config").is_err());
    }

    #[test]
    fn large_and_binary_files_are_listed_but_not_applicable() {
        let (_dir, l) = layout();
        fs::write(l.work.join("blob.bin"), [0u8, 159, 146, 150]).unwrap();
        let big = fs::File::create(l.work.join("huge")).unwrap();
        big.set_len(MAX_CONTENT + 1).unwrap();
        let list = changes(&l).unwrap().0;
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|c| !c.applicable && c.diff.is_none()));
    }

    #[test]
    fn refresh_follows_the_original_and_keeps_the_copy_history() {
        let (_dir, l) = layout();
        fs::create_dir_all(l.work.join(".git")).unwrap();
        fs::write(l.work.join(".git/HEAD"), "ref: refs/heads/agent\n").unwrap();
        fs::write(l.original.join("README.md"), "owner edit\n").unwrap();
        fs::write(l.original.join("added.txt"), "new\n").unwrap();
        fs::remove_file(l.original.join("src/lib.rs")).unwrap();
        refresh(&l).unwrap();
        assert_eq!(
            fs::read_to_string(l.work.join("README.md")).unwrap(),
            "owner edit\n"
        );
        assert!(l.work.join("added.txt").exists() && !l.work.join("src/lib.rs").exists());
        assert!(l.work.join(".git/HEAD").exists());
        assert!(changes(&l).unwrap().0.is_empty());
    }

    #[test]
    fn mode_changes_keep_the_owner_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, l) = layout();
        fs::set_permissions(l.work.join("README.md"), fs::Permissions::from_mode(0o755)).unwrap();
        let list = changes(&l).unwrap().0;
        assert_eq!(entries(&list), [("README.md", "mode")]);
        assert!(list[0].runs_code);
        apply(&l, &[("README.md".into(), list[0].digest.clone())]).unwrap();
        let mode = fs::metadata(l.original.join("README.md"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111 & (mode & 0o444) >> 2);
    }
}
