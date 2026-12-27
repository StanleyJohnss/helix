//! Once a day, while the service is awake. All time comparisons are UTC.
//! A project stays intact while any of its run families is still open.
use super::*;

const DAY: i64 = 86_400;
const RETENTION: i64 = 30 * DAY;
const RECEIPTS: i64 = 10_000;

pub fn collect(app: &App, at: i64) -> Result<()> {
    forks::recover(app)?;
    let day = at.div_euclid(DAY);
    let cutoff = at.saturating_sub(RETENTION);
    let projects = {
        let db = app.db.lock();
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace_maintenance WHERE day>=?)",
            [day],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        rows(
            &db,
            "SELECT json_quote(project) FROM workspace_forks WHERE discarded IS NULL AND touched<?1
             UNION SELECT json_quote(project) FROM workspace_snapshots WHERE NOT pinned AND created<?1
             UNION SELECT json_quote(project) FROM workspace_prune",
            [cutoff],
        )?
    };
    for project in projects {
        if app.shutdown.is_cancelled() || app.updates.draining() {
            return Ok(());
        }
        if retire(app, s(&project), cutoff).is_err() {
            eprintln!("Some workspace data could not be retired. Helix will retry cleanup.");
        }
    }
    // A client repeats a command within moments, never thousands later.
    app.db.lock().execute(
        "DELETE FROM receipts WHERE rowid<=(SELECT max(rowid) FROM receipts)-?",
        [RECEIPTS],
    )?;
    // Saved evidence leaves an empty ticket that otherwise waits for a restart.
    crate::store::collect_archive(app)?;
    app.db.lock().execute(
        "INSERT INTO workspace_maintenance(singleton,day) VALUES(1,?)
         ON CONFLICT(singleton) DO UPDATE SET day=max(day,excluded.day)",
        [day],
    )?;
    Ok(())
}

fn retire(app: &App, project: &str, cutoff: i64) -> Result<()> {
    let gate = app.workspaces.gate(project);
    let Ok(_guard) = gate.try_lock() else {
        return Ok(());
    };
    let forks = {
        let db = app.db.lock();
        let busy: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN runs owner ON r.root_run=owner.id WHERE owner.cwd=?
             AND (r.status IN ('ready','running','waiting','paused') OR r.fork_pending
               OR EXISTS(SELECT 1 FROM jobs j WHERE j.run=r.id AND j.status IN ('queued','running'))))",
            [project],
            |row| row.get(0),
        )?;
        if busy {
            return Ok(());
        }
        rows(
            &db,
            "SELECT json_quote(f.id) FROM workspace_forks f
             WHERE f.project=? AND f.touched<? AND f.discarded IS NULL AND f.pending IS NULL
             AND NOT EXISTS(SELECT 1 FROM workspace_snapshots s WHERE s.pinned AND
                 (s.fork=f.id OR s.id=f.base_snapshot))",
            params![project, cutoff],
        )?
    };
    for id in forks {
        let id = s(&id);
        if forks::lookup(app, project, id)
            .and_then(|f| forks::remove(app, id, &f))
            .is_err()
        {
            eprintln!("An unavailable, busy or replaced workspace fork was left in place.");
        }
    }
    let keep = app.transaction(|db| {
        let expired = db.execute(
            "DELETE FROM workspace_snapshots AS s WHERE project=?1 AND NOT pinned AND created<?2
             AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.id=s.run AND (r.ended IS NULL OR r.ended>=?2))
             AND NOT EXISTS(SELECT 1 FROM workspace_forks f WHERE f.base_snapshot=s.id AND f.discarded IS NULL)",
            params![project, cutoff],
        )?;
        if expired > 0 {
            db.execute("INSERT OR IGNORE INTO workspace_prune VALUES(?)", [project])?;
        } else if find(db, "SELECT project FROM workspace_prune WHERE project=?", [project])?.is_none() {
            return Ok(None);
        }
        let mut statement = db.prepare(
            "SELECT id FROM workspace_snapshots WHERE project=?1
             UNION ALL SELECT 'turn-'||c.baseline FROM workspace_changes c
             JOIN workspace_snapshots s ON s.id=c.baseline WHERE s.project=?1"
        )?;
        let retained = statement
            .query_map([project], |r| r.get(0))?
            .collect::<rusqlite::Result<BTreeSet<String>>>()?;
        Ok(Some(retained))
    })?;
    if let Some(keep) = keep {
        let repo = repository(app, project);
        if repo.try_exists()? {
            let git = Shadow::open(&repo)?;
            git.reconcile(&keep)?;
            git.gc()?;
        }
        app.db
            .lock()
            .execute("DELETE FROM workspace_prune WHERE project=?", [project])?;
    }
    Ok(())
}
