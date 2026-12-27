//! Stage writes and check the displaced file before committing a change to
//! the original. A concurrent save by the owner must survive the exchange.

use super::{
    CONFLICT,
    access::{
        Kind, errno, keeps_modes, last_error, open_at, open_parent, rename_at, spare_name, stat_at,
        unlink_at,
    },
    tree::hash_at,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::Write,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
};

/// The exact content a file must still have before it is replaced. Size and
/// time are not enough: sync tools restore timestamps.
pub(super) struct Content {
    pub(super) size: u64,
    pub(super) exec: bool,
    pub(super) hash: [u8; 32],
}

impl Content {
    pub(super) fn at(&self, dir: &OwnedFd, name: &OsStr) -> bool {
        stat_at(dir, name).is_ok_and(|meta| {
            meta.is_some_and(|m| {
                m.is_file() && m.size == self.size && (m.exec() == self.exec || !keeps_modes(dir))
            })
        }) && hash_at(dir, name).is_ok_and(|hash| hash == self.hash)
    }
}

pub(super) fn write_file(root: &OwnedFd, rel: &Path, data: &[u8], exec: bool) -> Result<()> {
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

fn unsupported(error: &anyhow::Error) -> bool {
    matches!(
        errno(error),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL)
    )
}

/// New content and whether it is executable, or nothing for a deletion.
pub(super) type Next<'a> = Option<(&'a [u8], bool)>;

/// Put `next` in place of `old`, or delete `old`. What was there is moved
/// aside and compared first, so a save by the owner at any moment survives.
pub(super) fn exchange(
    dir: &OwnedFd,
    name: &OsStr,
    old: Option<&Content>,
    next: Next,
) -> Result<()> {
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

pub(super) fn remove_file(root: &OwnedFd, rel: &Path) -> Result<()> {
    let dir = open_parent(root, rel, false)?;
    let name = rel.file_name().context("Empty path")?;
    match stat_at(&dir, name)? {
        None => Ok(()),
        Some(m) if m.kind == Kind::File => unlink_at(&dir, name, 0),
        Some(_) => bail!("Not a regular file"),
    }
}
