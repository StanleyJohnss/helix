//! Service-owned temporary files. The filesystem name is an opaque allocation
//! token, never a model argument, chat ID, project path or retained attachment.
use crate::{
    App, Connection, Duration, Path, Result, diagnostics::Database, ensure, now, params, uuid,
};
use anyhow::Context;
use helix_worker::{Scratch, Worker};
use rusqlite::OptionalExtension;
use std::{ffi::CString, fs::TryLockError, io, os::fd::AsRawFd};

const RETENTION: i64 = 30 * 24 * 60 * 60;

pub fn init(db: &Connection) -> Result<()> {
    // On explicit history deletion keep only the random allocation and its
    // verified end time. An unknown owner or end time never authorizes deletion.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS scratch_spaces (
            token TEXT PRIMARY KEY, run TEXT UNIQUE REFERENCES runs(id) ON DELETE SET NULL,
            identity TEXT NOT NULL, created INTEGER NOT NULL, retired INTEGER
         );
         CREATE TRIGGER IF NOT EXISTS scratch_retire BEFORE DELETE ON runs
         WHEN OLD.status IN ('completed','failed','cancelled') AND OLD.ended IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM jobs WHERE run=OLD.id AND status IN ('queued','running'))
         BEGIN
            UPDATE scratch_spaces SET retired=OLD.ended WHERE run=OLD.id;
         END;",
    )?;
    Ok(())
}

pub fn worker(app: &App, run: &str, base: &Worker) -> Result<Worker> {
    base.with_scratch(assign(&app.db, &app.home, &app.root, run, now())?)
}

// Keep existing allocations where running jobs expect them. The recorded
// identity includes the original root and scratch parent, even if both
// locations contain a directory with the same token.
fn registered(home: &Path, legacy: &Path, token: &str, identity: &str) -> Result<Scratch> {
    [home, legacy]
        .into_iter()
        .filter_map(|root| Scratch::open(root, token).ok())
        .find(|space| space.identity() == identity)
        .context("Scratch folder unavailable or changed")
}

fn active(db: &Connection, run: &str) -> Result<()> {
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN runs owner ON owner.id=r.root_run
         WHERE r.id=? AND ((r.status IN ('running','ready','waiting')
          AND owner.status IN ('running','ready','waiting'))
          OR (r.status='completed' AND r.parent IS NULL AND NOT r.scheduled AND EXISTS(
              SELECT 1 FROM jobs j WHERE j.run=r.id AND j.revision=r.revision
              AND j.status='running' AND json_extract(j.args,'$.op')='bash'))))",
            [run],
            |row| row.get::<_, bool>(0)
        )?,
        "Task is no longer active"
    );
    Ok(())
}

// Only scratch assignment needs serialization while opening a directory.
// A cancellation or run deletion during creation must still win.
fn assign(db: &Database, home: &Path, legacy: &Path, run: &str, at: i64) -> Result<Scratch> {
    static ASSIGN: parking_lot::Mutex<()> = parking_lot::const_mutex(());
    let _assign = ASSIGN.lock();
    let registration: Option<(String, String)> = {
        let db = db.lock();
        active(&db, run)?;
        db.query_row(
            "SELECT token,identity FROM scratch_spaces WHERE run=?",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    };
    if let Some((token, identity)) = &registration {
        // A command may delete the whole folder as its own cleanup.
        let gone = [home, legacy].iter().all(|root| {
            std::fs::symlink_metadata(root.join("scratch").join(token))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        });
        if !gone {
            let existing = registered(home, legacy, token, identity)?;
            active(&db.lock(), run)?;
            return Ok(existing);
        }
    }
    let token = uuid();
    let space = Scratch::create(home, &token).context("Cannot create scratch folder")?;
    let result = (|| -> Result<()> {
        let db = db.lock();
        active(&db, run)?;
        db.execute(
            "INSERT INTO scratch_spaces(token,run,identity,created) VALUES(?,?,?,?)
             ON CONFLICT(run) DO UPDATE SET token=excluded.token,identity=excluded.identity,created=excluded.created",
            params![token, run, space.identity(), at],
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        if space.verify().is_ok() {
            let _ = std::fs::remove_dir(space.path());
        }
        return Err(error);
    }
    Ok(space)
}

pub async fn monitor(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    while !app.shutdown.is_cancelled() {
        let service = app.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            let _activity = service.updates.activity()?;
            if !service.updates.draining() && !service.shutdown.is_cancelled() {
                crate::export::sweep(&service.root.join("exports"));
                let workspace = crate::workspace::collect(&service, now());
                collect(&service.db, &service.home, &service.root, now(), |id| {
                    service.active.lock().contains_key(id)
                        || service
                            .jobs
                            .lock()
                            .keys()
                            .any(|key| key.split_once(':').is_some_and(|(run, _)| run == id))
                })?;
                workspace?;
                if let Err(error) = crate::maintenance::daily(&service) {
                    service.diagnostics.error("disk.maintenance", &error);
                }
            }
            Ok(())
        })
        .await;
        if !matches!(result, Ok(Ok(()))) && !app.shutdown.is_cancelled() {
            eprintln!("Workspace or scratch cleanup could not finish.");
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            // A clock check has no provider, network or power-management effects.
            _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
        }
    }
}

fn collect(
    db: &Database,
    home: &Path,
    legacy: &Path,
    at: i64,
    live: impl Fn(&str) -> bool,
) -> Result<usize> {
    let cutoff = at.saturating_sub(RETENTION);
    let tokens = {
        let db = db.lock();
        // Never enumerate the data root or adopt unknown entries by name.
        let mut stmt = db.prepare("SELECT token FROM scratch_spaces WHERE created<=?")?;
        stmt.query_map([cutoff], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut removed = 0;
    let mut skipped = false;
    for token in tokens {
        let registration: Option<(String,Option<String>)> = db.lock().query_row(
            "SELECT s.identity,s.run FROM scratch_spaces s
             LEFT JOIN runs r ON r.id=s.run LEFT JOIN runs owner ON owner.id=r.root_run
             WHERE s.token=?1 AND s.created<=?2 AND (
                (s.run IS NULL AND s.retired<=?2) OR
                (r.status IN ('completed','cancelled','failed') AND r.ended<=?2
                 AND owner.status IN ('completed','cancelled','failed')
                 AND NOT EXISTS (SELECT 1 FROM jobs WHERE run=r.id AND status IN ('queued','running')))
             )",
            params![token,cutoff], |row| Ok((row.get(0)?,row.get(1)?)),
        ).optional()?;
        let Some((identity, owner)) = registration else {
            continue;
        };
        if owner.as_deref().is_some_and(&live) {
            continue;
        }
        // Keep the SQLite writer available during the potentially large walk.
        // Terminal runs cannot be assigned new work. An existing worker still
        // holds a shared directory lock until its last job has released it.
        match purge(home, legacy, &token, &identity) {
            Ok(true) => {
                db.lock().execute(
                    "DELETE FROM scratch_spaces WHERE token=? AND identity=?",
                    params![token, identity],
                )?;
                removed += 1;
            }
            Ok(false) => (),
            Err(_) => skipped = true,
        }
    }
    if skipped {
        eprintln!("Some scratch folders were unavailable or changed and were left in place.");
    }
    Ok(removed)
}

fn purge(home: &Path, legacy: &Path, token: &str, identity: &str) -> Result<bool> {
    let space = registered(home, legacy, token, identity)?;
    match space.directory().try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(()) => (),
    }
    clear_directory(space.directory())?;
    let name = CString::new(token)?;
    space.verify()?;
    // SAFETY: the parent descriptor is still pinned and the token was checked
    // to be one UUID component. AT_REMOVEDIR cannot unlink a substituted link.
    if unsafe {
        libc::unlinkat(
            space.parent().as_raw_fd(),
            name.as_ptr(),
            libc::AT_REMOVEDIR,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(true)
}

pub(crate) fn clear_directory(directory: &std::fs::File) -> Result<()> {
    // SAFETY: removefile.h declares a directory fd, C path, optional opaque
    // state and 32-bit removefile_flags_t, returning an int status.
    unsafe extern "C" {
        fn removefileat(
            fd: libc::c_int,
            path: *const libc::c_char,
            state: *mut libc::c_void,
            flags: u32,
        ) -> libc::c_int;
    }
    // macOS removefile.h. Remove entries inside the already verified directory
    // without following links or opting into crossing mount points. Retain the
    // top directory until we have rechecked its name and filesystem identity.
    const RECURSIVE: u32 = 1;
    const KEEP_PARENT: u32 = 2;
    // SAFETY: the directory descriptor remains locked and open. "." is a
    // static NUL-terminated relative path and the optional state is null.
    if unsafe {
        removefileat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            std::ptr::null_mut(),
            RECURSIVE | KEEP_PARENT,
        )
    } != 0
    {
        // Tools leave read-only folders and locked files, such as Go's module
        // cache. Stopping here would keep half of the folder forever.
        return helix_worker::copy::empty(&directory.try_clone()?.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };

    const DAY: i64 = 86_400;
    const CHECK: i64 = 1_797_336_000; // 2026-12-15 UTC
    const OLD: i64 = CHECK - 31 * DAY;

    fn setup() -> Result<(tempfile::TempDir, PathBuf, Database)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute("INSERT INTO projects VALUES('p','test','workspace',0)", [])?;
        init(&db)?;
        let diagnostics = crate::diagnostics::Diagnostics::new(&root);
        Ok((temp, root, Database::new(db, diagnostics)))
    }

    fn start(db: &Database, root: &Path, id: &str, parent: Option<&str>) -> Result<PathBuf> {
        let owner = parent.unwrap_or(id);
        db.lock().execute(
            "INSERT OR IGNORE INTO threads VALUES(?,'p','test',0)",
            [owner],
        )?;
        db.lock().execute("INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,budget,instructions)
            VALUES(?1,?2,?3,?2,'workspace','test','local','[\"workspace\"]','running',?4,1,'test')",
            params![id,owner,parent,OLD])?;
        let space = assign(db, root, &root.join("legacy"), id, OLD)?;
        assert!(space.path().starts_with(root.join("scratch")));
        fs::write(space.path().join("temp"), "cache")?;
        Ok(space.path().to_path_buf())
    }

    #[test]
    fn a_deleted_folder_is_replaced_for_the_same_run() -> Result<()> {
        let (_temp, root, db) = setup()?;
        let home = root.join(".helix");
        fs::create_dir(&home)?;
        let first = start(&db, &home, "run", None)?;
        fs::remove_dir_all(&first)?;
        let second = assign(&db, &home, &root, "run", CHECK)?;
        assert!(second.path().is_dir() && second.path() != first);
        assert_eq!(fs::read_dir(second.path())?.count(), 0);
        assert_eq!(
            assign(&db, &home, &root, "run", CHECK)?.identity(),
            second.identity()
        );
        // Something else in its place is still refused.
        fs::remove_dir_all(second.path())?;
        fs::create_dir(second.path())?;
        assert!(assign(&db, &home, &root, "run", CHECK).is_err());
        Ok(())
    }

    #[test]
    fn collect_only_terminal_unleased_runs_after_thirty_days() -> Result<()> {
        let (_temp, root, db) = setup()?;
        let home = root.join(".helix");
        fs::create_dir(&home)?;
        let mut paths = std::collections::HashMap::new();
        for id in [
            "old", "boundary", "running", "waiting", "paused", "queued", "busy", "leased",
            "deleted",
        ] {
            paths.insert(id, start(&db, &home, id, None)?);
        }
        let child = start(&db, &home, "child", Some("waiting"))?;
        assert_ne!(child, paths["waiting"]);
        let lease = Worker::with_private_root(&root)?
            .with_scratch(assign(&db, &home, &root, "leased", OLD)?)?;
        {
            assert_eq!(
                assign(&db, &home, &root, "running", CHECK)?.path(),
                paths["running"]
            );
            let db = db.lock();
            db.execute(
                "UPDATE runs SET status=CASE WHEN id IN ('running','waiting','paused') THEN id
                ELSE 'completed' END,ended=CASE WHEN id='boundary' THEN ?1 ELSE ?2 END",
                params![CHECK - RETENTION + 3600, OLD],
            )?;
            db.execute("INSERT INTO jobs(id,run,revision,args,status,started) VALUES('j','queued',1,'{}','running',?)",[OLD])?;
            db.execute("DELETE FROM threads WHERE id='deleted'", [])?;
        }
        assert_eq!(collect(&db, &home, &root, CHECK, |id| id == "busy")?, 2);
        for (id, path) in &paths {
            assert_eq!(path.exists(), !matches!(*id, "old" | "deleted"), "{id}");
        }
        assert!(child.exists());
        drop(lease);
        init(&db.lock())?;
        assert_eq!(collect(&db, &home, &root, CHECK + 3600, |_| false)?, 3);
        for id in ["busy", "leased", "boundary"] {
            assert!(!paths[id].exists());
        }
        for id in ["paused", "running", "queued", "waiting"] {
            assert!(paths[id].exists());
        }
        Ok(())
    }

    #[test]
    fn legacy_runs_keep_their_own_files_until_expiry() -> Result<()> {
        let (_temp, root, db) = setup()?;
        let old = start(&db, &root, "legacy", None)?;
        let home = root.join(".helix");
        fs::create_dir(&home)?;
        let token = old.file_name().unwrap().to_str().unwrap();
        let unrelated = Scratch::create(&home, token)?;
        fs::write(unrelated.path().join("original"), "keep")?;
        let resumed = assign(&db, &home, &root, "legacy", CHECK)?;
        assert_eq!(resumed.path(), old);
        assert_eq!(fs::read_to_string(resumed.path().join("temp"))?, "cache");
        db.lock()
            .execute("UPDATE runs SET status='completed',ended=?", [OLD])?;
        assert_eq!(collect(&db, &home, &root, CHECK, |_| false)?, 1);
        assert!(!old.exists());
        assert_eq!(
            fs::read_to_string(unrelated.path().join("original"))?,
            "keep"
        );
        Ok(())
    }

    #[test]
    fn cleanup_never_adopts_substitutes_unknown_directories_or_link_targets() -> Result<()> {
        let (_temp, root, db) = setup()?;
        let legacy = root.join("legacy");
        let work = root.join("projects/p/workspace");
        fs::create_dir_all(&work)?;
        fs::write(work.join("original"), "user")?;
        let valid = start(&db, &root, "valid", None)?;
        symlink(&work, valid.join("link"))?;
        let linked = start(&db, &root, "linked", None)?;
        fs::rename(&linked, root.join("original-linked"))?;
        symlink(&work, &linked)?;
        let replaced = start(&db, &root, "replaced", None)?;
        fs::rename(&replaced, root.join("original-replaced"))?;
        let unknown = root.join("scratch").join(uuid());
        for path in [&replaced, &unknown] {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            fs::write(path.join("unknown"), "keep")?;
        }
        assert!(assign(&db, &root, &legacy, "linked", CHECK).is_err());
        assert!(assign(&db, &root, &legacy, "replaced", CHECK).is_err());
        db.lock()
            .execute("UPDATE runs SET status='cancelled',ended=?", [OLD])?;
        assert_eq!(collect(&db, &root, &legacy, CHECK, |_| false)?, 1);
        assert!(!valid.exists());
        assert!(linked.is_symlink());
        assert_eq!(fs::read_to_string(work.join("original"))?, "user");
        for path in [&replaced, &unknown] {
            assert_eq!(fs::read_to_string(path.join("unknown"))?, "keep");
        }
        Ok(())
    }
}
