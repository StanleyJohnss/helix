//! Descriptor-relative filesystem operations shared by scans, edits and cleanup.

use super::hex;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, CString, OsStr, OsString},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::OpenOptionsExt,
        },
    },
    path::Path,
};

pub(super) fn cstr(name: &OsStr) -> Result<CString> {
    Ok(CString::new(name.as_bytes())?)
}

pub(super) fn last_error(what: &str) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::last_os_error()).context(what.to_owned())
}

/// Never follows a link in place of the folder itself. Resolve the owner's
/// original first; the copy and its base are never links.
pub(super) fn open_root(path: &Path) -> Result<OwnedFd> {
    Ok(std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .context("Cannot open folder")?
        .into())
}

pub(super) fn open_at(
    dir: &OwnedFd,
    name: &OsStr,
    flags: i32,
    mode: libc::c_uint,
) -> Result<OwnedFd> {
    let name = cstr(name)?;
    // SAFETY: dir and the NUL-terminated name outlive openat. The promoted
    // mode argument is always present, including when flags contains O_CREAT.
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

pub(super) fn open_subdir(dir: &OwnedFd, name: &OsStr) -> Result<OwnedFd> {
    open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)
}

/// Open the folder that holds `rel`, without following any symlink.
pub(super) fn open_parent(root: &OwnedFd, rel: &Path, create: bool) -> Result<OwnedFd> {
    let mut dir = dup(root)?;
    let parts: Vec<&OsStr> = rel.iter().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir = match open_subdir(&dir, part) {
            Ok(next) => next,
            Err(_) if create && stat_at(&dir, part)?.is_none() => {
                let name = cstr(part)?;
                // SAFETY: dir stays open and name is a live, NUL-terminated component.
                if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
                    return Err(last_error("Cannot create folder"));
                }
                let created = open_subdir(&dir, part)?;
                // The service runs with umask 077; new project folders get
                // the usual permissions.
                // SAFETY: created owns the open directory for the duration of fchmod.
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

pub(super) fn dup(fd: &OwnedFd) -> Result<OwnedFd> {
    Ok(fd.try_clone()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Link,
    Dir,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Meta {
    pub(super) kind: Kind,
    pub(super) size: u64,
    mtime: (i64, i64),
    pub(super) mode: u32,
    pub(super) device: i32,
}

impl Meta {
    pub(super) fn is_file(&self) -> bool {
        self.kind == Kind::File
    }

    pub(super) fn exec(&self) -> bool {
        self.mode & 0o111 != 0
    }

    pub(super) fn same_stat(&self, other: &Meta) -> bool {
        self.kind == other.kind
            && self.size == other.size
            && self.mtime == other.mtime
            && self.exec() == other.exec()
    }
}

pub(super) fn stat_at(dir: &OwnedFd, name: &OsStr) -> Result<Option<Meta>> {
    let name = cstr(name)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: dir and the NUL-terminated name stay live. st provides aligned,
    // writable storage for one stat and is read only on success.
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            st.as_mut_ptr(),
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
    // SAFETY: fstatat returned zero and initialized st.
    let st = unsafe { st.assume_init() };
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

pub(super) fn names(dir: &OwnedFd) -> Result<Vec<OsString>> {
    // A duplicate would share its position, so a second listing would be empty.
    list(open_subdir(dir, OsStr::new("."))?)
}

fn list(fd: OwnedFd) -> Result<Vec<OsString>> {
    struct Directory(*mut libc::DIR);
    impl Drop for Directory {
        fn drop(&mut self) {
            // SAFETY: this is the sole owner of the successful fdopendir result.
            unsafe { libc::closedir(self.0) };
        }
    }

    // SAFETY: fd is open. fdopendir takes ownership only on success, when
    // we transfer the descriptor to the stream without closing it ourselves.
    let stream = unsafe { libc::fdopendir(fd.as_raw_fd()) };
    ensure!(!stream.is_null(), last_error("Cannot list folder"));
    let _ = fd.into_raw_fd();
    let stream = Directory(stream);
    let mut out = Vec::new();
    loop {
        // SAFETY: __error points to this thread's errno. We have exclusive
        // access to the live directory stream until Directory drops.
        let entry = unsafe {
            *libc::__error() = 0;
            libc::readdir(stream.0)
        };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            match error.raw_os_error() {
                Some(0) => return Ok(out),
                Some(libc::EINTR) => continue,
                _ => return Err(error).context("Cannot list folder"),
            }
        }
        // SAFETY: readdir provides d_namlen bytes before the terminator.
        // A record may be shorter than a full dirent. Borrow only those
        // bytes, and copy them before readdir or closedir can invalidate it.
        let name = unsafe {
            std::slice::from_raw_parts(
                (&raw const (*entry).d_name).cast::<u8>(),
                usize::from((*entry).d_namlen),
            )
        };
        if name != b"." && name != b".." {
            out.push(OsString::from_vec(name.to_vec()));
        }
    }
}

pub(super) fn read_link_at(dir: &OwnedFd, name: &OsStr) -> Result<OsString> {
    let name = cstr(name)?;
    link_target(dir, &name, libc::PATH_MAX as usize)
}

fn link_target(dir: &OwnedFd, name: &CStr, capacity: usize) -> Result<OsString> {
    let mut buf = vec![0u8; capacity];
    loop {
        // SAFETY: dir and the C string stay live. readlinkat writes at most
        // buf.len() bytes to the uniquely borrowed buffer, without a NUL.
        let len = unsafe {
            libc::readlinkat(
                dir.as_raw_fd(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        ensure!(len >= 0, last_error("Cannot read link"));
        if (len as usize) < buf.len() {
            buf.truncate(len as usize);
            return Ok(OsString::from_vec(buf));
        }
        // A full buffer is indistinguishable from a truncated target.
        buf.resize(buf.len() * 2, 0);
    }
}

/// FAT and exFAT keep no executable bit: every file there looks executable.
pub(super) fn keeps_modes(dir: &OwnedFd) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor is open and fstatfs fills the struct when it
    // returns 0. Copy the fixed-size name before the struct goes away.
    let kind = unsafe {
        if libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return true;
        }
        info.assume_init().f_fstypename.map(|v| v as u8)
    };
    !kind.starts_with(b"msdos\0") && !kind.starts_with(b"exfat\0")
}

pub(super) fn unlink_at(dir: &OwnedFd, name: &OsStr, flags: i32) -> Result<()> {
    let name = cstr(name)?;
    // SAFETY: dir stays open and name is a live, NUL-terminated component.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } != 0 {
        return Err(last_error("Cannot delete file"));
    }
    Ok(())
}

pub(super) fn rename_at(dir: &OwnedFd, from: &OsStr, to: &OsStr, flags: u32) -> Result<()> {
    let (from, to, fd) = (cstr(from)?, cstr(to)?, dir.as_raw_fd());
    // SAFETY: dir owns fd and both C strings remain live through the rename.
    if unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), flags) } != 0 {
        return Err(last_error("Cannot replace file"));
    }
    Ok(())
}

pub(super) fn errno(error: &anyhow::Error) -> Option<i32> {
    error.downcast_ref::<std::io::Error>()?.raw_os_error()
}

pub(super) fn spare_name() -> OsString {
    OsString::from(format!(
        ".helix-apply-{}-{}",
        std::process::id(),
        rand_suffix()
    ))
}

pub(super) fn rand_suffix() -> String {
    let mut bytes = [0u8; 8];
    // SAFETY: bytes is exclusively borrowed and writable for all eight bytes.
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    hex(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::net::UnixStream};

    #[test]
    fn failed_directory_stream_closes_the_descriptor() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        peer.set_nonblocking(true).unwrap();
        assert!(list(socket.into()).is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0, "expected EOF");
    }

    #[test]
    fn a_full_readlink_buffer_does_not_clip_the_target() {
        let tmp = tempfile::tempdir().unwrap();
        let target = OsStr::from_bytes(b"nested/long-\xff-name");
        std::os::unix::fs::symlink(target, tmp.path().join("link")).unwrap();
        let dir = open_root(tmp.path()).unwrap();
        assert_eq!(link_target(&dir, c"link", 8).unwrap(), target);
    }
}
