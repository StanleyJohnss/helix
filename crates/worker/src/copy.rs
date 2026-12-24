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
    ensure!(
        std::fs::symlink_metadata(&layout.work).is_err(),
        "The working copy already exists"
    );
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
        let signing = layout.base.join(SIGNING);
        if std::fs::symlink_metadata(&signing).is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir_all(&signing)?;
        }
        clone_tree(&layout.base, &partial)?;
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
    match std::fs::rename(path, partial(path)) {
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

/// Some tools keep read-only folders, which must be unlocked first.
fn remove_tree(path: &Path) -> Result<()> {
    if std::fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    let mut stack = vec![open_root(path)?];
    while let Some(dir) = stack.pop() {
        // SAFETY: valid descriptor.
        unsafe { libc::fchmod(dir.as_raw_fd(), 0o700) };
        for name in names(&dir)? {
            if stat_at(&dir, &name)?.is_some_and(|m| m.kind == Kind::Dir) {
                let entry = cstr(&name)?;
                // SAFETY: valid descriptor and name; links are not followed.
                unsafe {
                    libc::fchmodat(
                        dir.as_raw_fd(),
                        entry.as_ptr(),
                        0o700,
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                };
                stack.push(open_subdir(&dir, &name)?);
            }
        }
    }
    Ok(std::fs::remove_dir_all(path)?)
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
    let paths: BTreeSet<&PathBuf> = src.keys().chain(dst.keys()).collect();
    for rel in paths {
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
    }))
}

fn names(dir: &OwnedFd) -> Result<Vec<OsString>> {
    let fd = dup(dir)?;
    // SAFETY: fdopendir takes ownership of the duplicated descriptor.
    let stream = unsafe { libc::fdopendir(std::os::fd::IntoRawFd::into_raw_fd(fd)) };
    ensure!(!stream.is_null(), last_error("Cannot list folder"));
    let mut out = Vec::new();
    loop {
        // SAFETY: stream is a valid open directory stream.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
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

/// A folder tree opened once, read only through descriptors.
pub(crate) struct Tree {
    root: OwnedFd,
}

impl Tree {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            root: open_root(path)?,
        })
    }

    fn meta(&self, rel: &Path) -> Result<Option<Meta>> {
        let Ok(dir) = open_parent(&self.root, rel, false) else {
            return Ok(None);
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
        let fd = open_at(
            &dir,
            rel.file_name().context("Empty path")?,
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        )?;
        let mut file = File::from(fd);
        ensure!(file.metadata()?.is_file(), "Not a regular file");
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher)?;
        Ok(hasher.finalize().into())
    }

    fn link(&self, rel: &Path) -> Result<OsString> {
        let dir = open_parent(&self.root, rel, false)?;
        read_link_at(&dir, rel.file_name().context("Empty path")?)
    }

    /// Every file, link and special entry outside skipped folders.
    pub(crate) fn walk(&self) -> Result<BTreeMap<PathBuf, Meta>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![(dup(&self.root)?, PathBuf::new())];
        let mut seen = 0usize;
        while let Some((dir, prefix)) = stack.pop() {
            for name in names(&dir)? {
                seen += 1;
                ensure!(
                    seen <= MAX_ENTRIES,
                    "The project has too many files to compare"
                );
                let Some(meta) = stat_at(&dir, &name)? else {
                    continue;
                };
                let rel = prefix.join(&name);
                match meta.kind {
                    Kind::Dir if skipped(&name) => {}
                    Kind::Dir => {
                        if let Ok(sub) = open_subdir(&dir, &name) {
                            stack.push((sub, rel));
                        }
                    }
                    _ => {
                        out.insert(rel, meta);
                    }
                }
            }
        }
        Ok(out)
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
            if am.size != bm.size || am.exec() != bm.exec() || am.size > MAX_CONTENT {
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
    let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
    let mut out = Vec::new();
    let mut diff_bytes = 0usize;
    let mut truncated = false;
    for rel in paths {
        let (b, w) = (before.get(rel), after.get(rel));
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
        if link || special {
            if out.len() >= MAX_FILES {
                truncated = true;
                break;
            }
            change.status = if link { "symlink" } else { "binary" };
            change.digest = "unavailable".into();
            change.note = Some(if link {
                "Symbolic links are not applied. Create it yourself if you want it.".into()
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
        let current = original.meta(rel)?;
        change.conflict = match (b, current.as_ref()) {
            (None, None) => false,
            (Some(bm), Some(om)) => !same_file(&base, bm, &original, om, rel)?,
            _ => true,
        };
        if change.conflict {
            change.applicable = false;
            change.note = Some(CONFLICT.into());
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
    write_checked(root, rel, data, exec, || Ok(()))
}

/// `check` runs after the new content is on disk, just before it takes the
/// place of the current file.
fn write_checked(
    root: &OwnedFd,
    rel: &Path,
    data: &[u8],
    exec: bool,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let dir = open_parent(root, rel, true)?;
    let name = rel.file_name().context("Empty path")?;
    let existing = stat_at(&dir, name)?;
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
    let tmp = OsString::from(format!(
        ".helix-apply-{}-{}",
        std::process::id(),
        rand_suffix()
    ));
    let fd = open_at(
        &dir,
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
        check()?;
        let (from, to) = (cstr(&tmp)?, cstr(name)?);
        // SAFETY: valid descriptor and names.
        if unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) }
            != 0
        {
            return Err(last_error("Cannot replace file"));
        }
        Ok(())
    })();
    if written.is_err() {
        let tmp = cstr(&tmp)?;
        // SAFETY: valid descriptor and name.
        unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
    }
    written
}

fn remove_file(root: &OwnedFd, rel: &Path) -> Result<()> {
    let dir = open_parent(root, rel, false)?;
    let name = rel.file_name().context("Empty path")?;
    match stat_at(&dir, name)? {
        None => Ok(()),
        Some(m) if m.kind == Kind::File => {
            let name = cstr(name)?;
            // SAFETY: valid descriptor and name.
            if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                return Err(last_error("Cannot delete file"));
            }
            Ok(())
        }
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
    let unchanged = |rel: &Path| -> Result<()> {
        let same = match (base.meta(rel)?, original.meta(rel)?) {
            (None, None) => true,
            (Some(b), Some(o)) => same_file(&base, &b, &original, &o, rel)?,
            _ => false,
        };
        ensure!(same, CONFLICT);
        Ok(())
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
        let outcome = if change.status == "deleted" {
            unchanged(&rel)
                .and_then(|()| remove_file(&original.root, &rel))
                .and_then(|()| remove_file(&base.root, &rel))
        } else {
            (|| -> Result<()> {
                // Read once and check these exact bytes against the review.
                let data = work.read(&rel, MAX_CONTENT)?;
                let exec = work.meta(&rel)?.is_some_and(|m| m.exec());
                ensure!(
                    self::digest(&data, exec) == *digest,
                    "Changed since review; refresh"
                );
                write_checked(&original.root, &rel, &data, exec, || unchanged(&rel))?;
                write_file(&base.root, &rel, &data, exec)
            })()
        };
        match outcome {
            Ok(()) => result.applied.push(path.clone()),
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
