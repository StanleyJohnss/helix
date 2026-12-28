//! Claim ready work, run it within the concurrency limit and settle its final state.
use super::drive;
use crate::{
    App, Service, clip, commands,
    store::{Run, finish},
    workspace,
};
use anyhow::Result;
use rusqlite::Connection;
use std::time::Duration;

pub async fn dispatch(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    loop {
        if app.shutdown.is_cancelled() {
            break;
        }
        let claim = claim(&app);
        if let Err(e) = &claim {
            app.diagnostics.error("run.claim", e);
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = app.dispatch.notified() => {},
            // Enqueuing work and freeing slots both signal dispatch. Only
            // a failed claim needs a retry without another transition.
            _ = tokio::time::sleep(Duration::from_secs(30)), if claim.is_err() => {},
        }
    }
}

const MAX_RUNNING: usize = 8;

/// Store the end of finished work. A full disk or another storage error can
/// pass, and without this row nothing would pick the work up again before a
/// restart. Other errors repeat every time, so they are returned.
pub async fn settle<T>(
    app: &Service,
    mut change: impl FnMut(&Connection) -> Result<T>,
) -> Result<T> {
    let mut delay = Duration::from_millis(100);
    loop {
        match app.transaction(&mut change) {
            Err(error) if storage_failure(&error) && !app.shutdown.is_cancelled() => {
                app.diagnostics.error("run.settle", &error);
                #[cfg(test)]
                app.retrying_storage.notify_one();
                tokio::select! {
                    _ = app.shutdown.cancelled() => {},
                    _ = tokio::time::sleep(delay) => {},
                }
                delay = (delay * 2).min(Duration::from_secs(30));
            }
            result => return result,
        }
    }
}

fn storage_failure(error: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::*;
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<rusqlite::Error>()?.sqlite_error_code())
        .any(|code| {
            matches!(
                code,
                DiskFull
                    | SystemIoFailure
                    | DatabaseBusy
                    | DatabaseLocked
                    | ReadOnly
                    | CannotOpen
                    | OutOfMemory
            )
        })
}

fn claim(app: &App) -> Result<()> {
    let ready = app.transaction(|db| {
        let mut selected = vec![];
        if app.updates.draining() {
            return Ok(selected);
        }
        // At most 8 runs are active at once, however many are ready.
        let running: usize = db
            .prepare_cached("SELECT count(*) FROM runs WHERE status='running'")?
            .query_row([], |row| row.get(0))?;
        let available = MAX_RUNNING.saturating_sub(running);
        if available == 0 {
            return Ok(selected);
        }
        {
            // An interrupt may still be unwinding. Fetch enough rows to skip
            // every active run without materializing the entire ready backlog.
            let active = app.active.lock();
            let mut query = db.prepare_cached(
                "SELECT id,fork_pending,first_chat_turn FROM (
                    SELECT id,0 AS fork_pending,started,rowid AS seq,
                           CASE WHEN parent IS NULL AND turns=0 THEN thread END AS first_chat_turn
                    FROM runs WHERE status='ready'
                    UNION ALL
                    SELECT id,1,started,rowid,NULL FROM runs WHERE fork_pending
                ) ORDER BY started,seq LIMIT ?",
            )?;
            let mut previous = db.prepare_cached(
                "SELECT id FROM runs WHERE thread=? AND parent IS NULL AND status='completed'
                 ORDER BY rowid DESC LIMIT 1",
            )?;
            let jobs = app.jobs.lock();
            let mut ready = query.query([available + active.len() + jobs.len()])?;
            while let Some(row) = ready.next()? {
                let id = row.get_ref(0)?.as_str()?;
                let publishing: bool = row.get(1)?;
                if active.contains_key(id) {
                    continue;
                }
                // A new lead can be queued between the previous commit and
                // socket handoff. Its predecessor wakes dispatch after release.
                if !active.is_empty()
                    && let Some(thread) = row.get_ref(2)?.as_str_or_null()?
                    && let Some(lead) = previous.query([thread])?.next()?
                    && active.contains_key(lead.get_ref(0)?.as_str()?)
                {
                    continue;
                }
                // A terminal agent can still be reaping its last process.
                if publishing {
                    let prefix = format!("{id}:");
                    if jobs.keys().any(|key| key.starts_with(&prefix)) {
                        continue;
                    }
                }
                selected.push((id.to_owned(), publishing));
                if selected.len() == available {
                    break;
                }
            }
        }
        for (id, publishing) in &selected {
            if *publishing {
                continue;
            }
            db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
        }
        Ok(selected)
    })?;
    for (id, publishing) in ready {
        let token = app.shutdown.child_token();
        app.active.lock().insert(id.clone(), token.clone());
        let app = app.clone();
        tokio::spawn(async move {
            let result = if publishing {
                workspace::publish(&app, &id).await
            } else {
                drive(&app, &id, &token).await
            };
            if let Err(error) = result
                && !token.is_cancelled()
            {
                app.diagnostics.error("run.failed", &error);
                let message = clip(&error.to_string(), 2048);
                let _ = settle(&app, |db| {
                    let run = Run::get(db, &id)?;
                    if run.status == "running" {
                        finish(db, &id, "failed", Some(&message))?;
                        // Stop the failed owner's workers as well, before a
                        // late receipt can race the cancellation transaction.
                        let mut cancel = vec![id.clone()];
                        commands::cancel_tree(db, &id, &mut cancel)?;
                        for owner in cancel {
                            app.cancel_tasks(&owner);
                        }
                    }
                    Ok(())
                })
                .await;
            }
            let terminal = {
                let db = app.db.lock();
                db.query_row(
                    "SELECT status, account FROM runs WHERE id=?",
                    [&id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .ok()
            };
            if let Some((status, account)) = terminal
                && matches!(status.as_str(), "failed" | "completed" | "cancelled")
            {
                // A completed lead run can leave long-lived background jobs
                // (such as `caffeinate` or a dev server) running and stoppable.
                // Child runs have already waited for their jobs. Their lead
                // can continue them on the same socket until its own exit.
                if status == "completed" {
                    app.release_run(&id);
                    if let Some(provider) = &app.provider {
                        provider.handoff(&account, &id);
                    }
                } else {
                    app.cancel_tasks(&id);
                }
            }
            // Keep deletion from removing the run before its sessions are released.
            app.active.lock().remove(&id);
            app.updates.recheck_deferred();
            app.dispatch.notify_one();
            app.schedule.notify_one();
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        now, required, s,
        store::{find, rows},
        tools, uuid,
    };
    use rusqlite::params;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn next_lead_waits_for_chat_socket_handoff() -> Result<()> {
        let (_tmp, app, lead) = crate::tests::setup().await?;
        app.active
            .lock()
            .insert(lead.id.clone(), app.shutdown.child_token());
        app.transaction(|db| finish(db, &lead.id, "completed", None))?;
        let next = commands::handle(
            &app,
            "send",
            &json!({"thread":lead.thread,"text":"Continue the report."}),
            &uuid(),
        )
        .await?;
        let id = required(&next, "run")?;
        claim(&app)?;
        assert_eq!(Run::get(&app.db.lock(), id)?.status, "ready");
        app.active.lock().remove(&lead.id);
        claim(&app)?;
        assert_eq!(Run::get(&app.db.lock(), id)?.status, "running");
        app.shutdown.cancel();
        Ok(())
    }

    #[tokio::test]
    async fn lead_request_failure_keeps_work_until_wake_or_stop() -> Result<()> {
        for stop in [true, false] {
            let (tmp, app, lead) = crate::tests::setup().await?;
            let child = uuid();
            tools::execute(
                &app,
                &lead,
                &child,
                "agent",
                json!({"task": r#"fixture:[["Child receipt"]]"#}),
                &app.shutdown,
            )
            .await?;
            let job = uuid();
            let token = app.shutdown.child_token();
            app.jobs
                .lock()
                .insert(format!("{}:{job}", lead.id), token.clone());
            app.transaction(|db| {
                // Only dispatch the lead. Hold the agent and job in flight.
                db.execute("UPDATE runs SET status='running' WHERE id=?", [&child])?;
                db.execute("UPDATE runs SET status='ready' WHERE id=?", [&lead.id])?;
                db.execute(
                    "UPDATE events SET text=? WHERE run=? AND kind='user'",
                    params![r#"fixture:[[{"drop":5,"midway":true},"Done"]]"#, lead.id],
                )?;
                db.execute(
                    "INSERT INTO jobs(id,run,revision,args,status,started)
                     VALUES(?,?,1,'{}','running',?)",
                    params![job, lead.id, now()],
                )?;
                Ok(())
            })?;
            claim(&app)?;
            tokio::time::timeout(Duration::from_secs(5), app.schedule.notified()).await?;
            let wait: i64 = app.transaction(|db| {
                assert_eq!(Run::get(db, &lead.id)?.status, "waiting");
                Run::get(db, &child)?.check_effect(db)?;
                let mut callback = lead.clone();
                callback.job = Some(job.clone());
                callback.check(db)?;
                assert!(!token.is_cancelled());
                Ok(db.query_row(
                    "SELECT max(id) FROM events WHERE run=?
                     AND json_extract(data,'$.phase')='waiting'",
                    [&lead.id],
                    |row| row.get(0),
                )?)
            })?;
            if stop {
                commands::handle(&app, "cancel", &json!({"run":lead.id}), &uuid()).await?;
                assert!(token.is_cancelled());
                assert_eq!(Run::get(&app.db.lock(), &child)?.status, "cancelled");
                continue;
            }
            drive(&app, &child, &app.shutdown).await?;
            assert_eq!(Run::get(&app.db.lock(), &child)?.status, "completed");
            drop(app);

            // The restart records an interrupted job. Neither receipt may
            // resubmit the failed prompt before the owner wakes the lead.
            let app = Service::open(tmp.path().canonicalize()?, true).await?;
            assert_eq!(Run::get(&app.db.lock(), &lead.id)?.status, "waiting");
            let args = json!({"run":lead.id,"account":lead.account,"revision":lead.revision,"wait_id":wait});
            commands::handle(&app, "wake", &args, &uuid()).await?;
            app.transaction(|db| {
                assert_eq!(Run::get(db, &lead.id)?.status, "ready");
                db.execute("UPDATE runs SET status='running' WHERE id=?", [&lead.id])?;
                crate::runtime::receive(&app, db, &lead)?;
                let replay = serde_json::to_string(&lead.history(db, &app.root).replay_items()?)?;
                assert_eq!(replay.matches("Child receipt").count(), 1);
                assert_eq!(replay.matches("Interrupted by service restart").count(), 1);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_child_stops_its_jobs_and_descendants_but_wakes_the_parent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let start = commands::handle(
            &app,
            "chat.start",
            &json!({"thread":uuid(),"text":"Check the report."}),
            &uuid(),
        )
        .await?;
        let parent = required(&start, "run")?;
        let child = uuid();
        let nested = uuid();
        for (owner, id) in [(parent, &child), (child.as_str(), &nested)] {
            let run = app.transaction(|db| {
                db.execute("UPDATE runs SET status='running' WHERE id=?", [owner])?;
                Run::get(db, owner)
            })?;
            // The tool refuses grandchildren. Build the descendant tree directly.
            let mut run = run;
            run.parent = None;
            tools::execute(
                &app,
                &run,
                id,
                "agent",
                // The child keeps one request after reserving its own child.
                json!({"task":"Inspect", "budget":if owner == parent { 3 } else { 1 }}),
                &app.shutdown,
            )
            .await?;
        }
        // Hold the worker receipts back until the failure transaction is visible.
        // The cancellation tokens are the same ones used by live jobs.
        let job = |owner: &str| -> Result<CancellationToken> {
            let id = uuid();
            let token = app.shutdown.child_token();
            app.db.lock().execute(
                "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{}','running',?)",
                params![id,owner,now()],
            )?;
            app.jobs
                .lock()
                .insert(format!("{owner}:{id}"), token.clone());
            Ok(token)
        };
        let lead_job = job(parent)?;
        let child_job = job(&child)?;
        let nested_job = job(&nested)?;
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='waiting',wait_for='child' WHERE id=?", [parent])?;
            db.execute("UPDATE runs SET status='waiting',wait_for='job' WHERE id=?", [&nested])?;
            db.execute("UPDATE runs SET status='ready',turns=budget WHERE id=?", [&child])?;
            db.execute(
                "INSERT INTO effects(id,run,revision,account,request,status) VALUES(?,?,1,'fixture','{}','executing')",
                params![uuid(),child],
            )?;
            Ok(())
        })?;

        // Run the actual request-budget failure path without dispatching the woken parent.
        claim(&app)?;
        tokio::time::timeout(Duration::from_secs(5), app.schedule.notified()).await?;
        let db = app.db.lock();
        assert_eq!(Run::get(&db, parent)?.status, "ready");
        assert_eq!(Run::get(&db, &child)?.status, "failed");
        assert_eq!(Run::get(&db, &nested)?.status, "cancelled");
        let signals = rows(
            &db,
            "SELECT payload FROM inbox WHERE run=? AND kind='child'",
            [parent],
        )?;
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0]["child"], child);
        assert!(s(&signals[0]["error"]).contains("request budget"));
        assert!(child_job.is_cancelled() && nested_job.is_cancelled() && !lead_job.is_cancelled());
        let jobs = rows(
            &db,
            "SELECT json_array(run,status) FROM jobs ORDER BY rowid",
            [],
        )?;
        assert_eq!(
            jobs,
            [
                json!([parent, "running"]),
                json!([child, "cancelled"]),
                json!([nested, "cancelled"])
            ]
        );
        assert_eq!(
            find(&db, "SELECT status FROM effects WHERE run=?", [&child])?.as_deref(),
            Some("unknown")
        );
        Ok(())
    }
}
