//! Finish deferred records and collect only committed, unreserved archive entries.
use super::{directory, object_path, reservations, searchable, staging_name};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use uuid::Uuid;

/// Only the derived search file for a message or signal may await sync.
/// The ID and complete replay items commit in the same transaction.
pub struct RecordSync {
    id: String,
    staging: String,
}

impl RecordSync {
    pub fn pending(db: &Connection) -> Result<bool> {
        Ok(db
            .prepare_cached("SELECT 1 FROM memory_pending_sync LIMIT 1")?
            .exists([])?)
    }

    pub fn batch(db: &Connection) -> Result<Vec<Self>> {
        let staging = staging_name(db)?;
        Ok(db
            .prepare_cached("SELECT id FROM memory_pending_sync")?
            .query_map([], |r| {
                Ok(Self {
                    id: r.get(0)?,
                    staging: staging.clone(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn load(&self, db: &Connection) -> Result<Option<(String, String)>> {
        Ok(db
            .prepare_cached(
                "SELECT items,digest FROM memory_blocks WHERE id=? AND id IN memory_pending_sync AND kind IN ('user','signal')"
            )?
            .query_row([&self.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// Called by the blocking worker without a database lock.
    pub fn sync(&self, root: &Path, items: &str, digest: &str) -> Result<()> {
        let path = object_path(root, &self.id)?;
        // A power loss can roll back an unsynced WAL receipt. Keep a
        // store-specific ticket so startup can also reclaim that orphan.
        let ticket = directory(root, &self.staging)?.join(&self.id);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(ticket)
        {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        fill_record(&path, items, digest)?.sync_all()?;
        Ok(())
    }

    /// One WAL commit for the whole drain. A crash before acknowledgement
    /// leaves only replayable work, including any already synced copies.
    pub fn finish_batch(db: &Connection, saved: &[Self]) -> Result<()> {
        let ids = saved.iter().map(|record| &record.id).collect::<Vec<_>>();
        db.prepare_cached(
            "DELETE FROM memory_pending_sync WHERE id IN (SELECT value FROM json_each(?))",
        )?
        .execute([serde_json::to_string(&ids)?])?;
        Ok(())
    }

    fn finish(&self, db: &Connection) -> Result<()> {
        db.prepare_cached("DELETE FROM memory_pending_sync WHERE id=?")?
            .execute([&self.id])?;
        Ok(())
    }

    /// Only at startup under the single-writer lease. A crash can leave a
    /// partially written or absent file. Never rebuild an acknowledged source.
    pub fn recover(db: &Connection, root: &Path) -> Result<()> {
        let mut result = Ok(());
        for record in Self::batch(db)? {
            // Keep the first error for diagnostics, but repair independent copies.
            if let Err(error) = record.recover_one(db, root)
                && result.is_ok()
            {
                result = Err(error);
            }
        }
        result
    }

    fn recover_one(&self, db: &Connection, root: &Path) -> Result<()> {
        if let Some((items, digest)) = self.load(db)? {
            self.sync(root, &items, &digest)?;
        }
        self.finish(db)
    }
}

fn fill_record(path: &Path, items: &str, digest: &str) -> Result<File> {
    // The service serializes publishing a pending copy with unlinking it.
    // The only other caller is startup recovery under the service lease.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "Invalid evidence file."
    );
    if metadata.len() != 0 {
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        if format!("{:x}", hash.finalize()) == digest {
            return Ok(file);
        }
        file.rewind()?;
    }
    {
        let items: Vec<Value> = serde_json::from_str(items)?;
        let bytes = searchable(&items);
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == digest,
            "Cannot recover archive text."
        );
        if metadata.len() != 0 {
            file.set_len(0)?;
        }
        if let Err(error) = file.write_all(&bytes) {
            file.set_len(0)?;
            return Err(error.into());
        }
    }
    Ok(file)
}

/// Settle interrupted writes and committed revocations. Run outside a transaction
/// while the service holds its single-writer lease. Safe to retry.
pub fn collect(db: &Connection, root: &Path) -> Result<()> {
    let plan = Collection::plan(db)?;
    plan.remove(root, |id| Collection::retained(db, id))?;
    plan.finish(db)
}

/// Snapshot committed tombstones. Ticket ownership must be checked later,
/// after observing a completed writer, since a new copy can commit meanwhile.
pub struct Collection {
    staging: String,
    ids: Vec<String>,
}

impl Collection {
    pub fn plan(db: &Connection) -> Result<Self> {
        ensure!(
            db.is_autocommit(),
            "Commit revocations before collecting evidence."
        );
        let ids = db
            .prepare("SELECT id FROM memory_unlink")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            staging: staging_name(db)?,
            ids,
        })
    }

    pub fn retained(db: &Connection, id: &str) -> Result<bool> {
        Ok(db.prepare_cached(
            "SELECT 1 FROM memory_blocks WHERE id=?1 UNION ALL SELECT 1 FROM memory_held WHERE id=?1"
        )?.exists([id])?)
    }

    pub fn remove(&self, root: &Path, retained: impl Fn(&str) -> Result<bool>) -> Result<()> {
        for entry in fs::read_dir(directory(root, &self.staging)?)? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !Uuid::parse_str(&id).is_ok_and(|uuid| uuid.to_string() == id) {
                continue;
            }
            if reservations().contains(&id) {
                continue;
            }
            let ticket = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path())
            {
                Ok(file) => file,
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ELOOP) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let metadata = ticket.metadata()?;
            if !metadata.is_file() || metadata.len() != 0 {
                continue;
            }
            match ticket.try_lock() {
                Ok(()) => (),
                Err(fs::TryLockError::WouldBlock) => continue,
                Err(error) => return Err(error.into()),
            }
            if !retained(&id)? {
                unlink(root, &id)?;
            }
            // A writer that gave up may have removed its own ticket meanwhile.
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => (),
            }
        }
        for id in &self.ids {
            unlink(root, id)?;
        }
        Ok(())
    }

    pub fn finish(self, db: &Connection) -> Result<()> {
        if !self.ids.is_empty() {
            db.execute(
                "DELETE FROM memory_unlink WHERE id IN (SELECT value FROM json_each(?))",
                [serde_json::to_string(&self.ids)?],
            )?;
        }
        Ok(())
    }
}

fn unlink(root: &Path, id: &str) -> Result<()> {
    match fs::remove_file(object_path(root, id)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Move one completed thread inside the service's ownership transaction.
/// Children use their own thread keys. The service moves each child separately.
pub fn reassign_thread(db: &Connection, from: &str, to: &str, thread: &str) -> Result<()> {
    ensure!(
        !thread.is_empty() && !from.is_empty() && !to.is_empty(),
        "Missing chat or scope."
    );
    if from == to {
        return Ok(());
    }
    db.execute_batch("SAVEPOINT memory_move")?;
    let result = (|| -> Result<()> {
        let occupied: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_blocks WHERE project=?1 AND thread=?2
             UNION ALL SELECT 1 FROM memory_revisions WHERE project=?1 AND thread=?2)",
            [to, thread],
            |r| r.get(0),
        )?;
        ensure!(
            !occupied,
            "The destination already contains this chat's memory."
        );
        db.execute(
            "UPDATE memory_blocks SET project=?, shared=0 WHERE project=? AND thread=?",
            [to, from, thread],
        )?;
        db.execute(
            "UPDATE memory_revisions SET project=? WHERE project=? AND thread=?",
            [to, from, thread],
        )?;
        db.execute(
            "DELETE FROM memory_scope_limits WHERE project=? AND thread=?",
            [from, thread],
        )?;
        db.execute(
            "INSERT INTO memory_scope_limits(project,thread,through_revision)
             SELECT project,thread,max(revision) FROM memory_revisions
             WHERE project=? AND thread=? GROUP BY project,thread",
            [to, thread],
        )?;
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO memory_move")?;
    }
    db.execute_batch("RELEASE memory_move")?;
    result
}

pub fn delete_thread(db: &Connection, root: &Path, project: &str, thread: &str) -> Result<()> {
    revoke(db, root, project, Some(thread))
}

pub fn delete_project(db: &Connection, root: &Path, project: &str) -> Result<()> {
    revoke(db, root, project, None)
}

fn revoke(db: &Connection, root: &Path, project: &str, thread: Option<&str>) -> Result<()> {
    db.execute_batch("SAVEPOINT memory_delete")?;
    let result = (|| -> Result<()> {
        db.execute(
            "DELETE FROM memory_scope_limits WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        db.execute(
            "DELETE FROM memory_revisions WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        db.execute(
            "DELETE FROM memory_blocks WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO memory_delete")?;
    }
    db.execute_batch("RELEASE memory_delete")?;
    result?;
    if db.is_autocommit() {
        collect(db, root)?;
    }
    Ok(())
}
