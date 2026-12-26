use crate::*;
use rusqlite::OptionalExtension;
use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

#[cfg(test)]
pub async fn handle(app: &App, cmd: &str, a: &Value, id: &str) -> Result<Value> {
    dispatch(app, cmd, a.clone(), id).await
}

pub async fn dispatch(app: &App, cmd: &str, args: Value, id: &str) -> Result<Value> {
    if cmd == "service.diagnostics" {
        return Ok(app.diagnostics.snapshot(app));
    }
    let started = std::time::Instant::now();
    let result = command(app, cmd, args, id).await;
    app.diagnostics.ipc(cmd, started.elapsed(), &result);
    result
}

async fn command(app: &App, cmd: &str, args: Value, id: &str) -> Result<Value> {
    let a = &args;
    if cmd == "service.status" {
        return Ok(json!({"running": !app.shutdown.is_cancelled()}));
    }
    if let Some(op) = cmd.strip_prefix("update.") {
        ensure!(
            matches!(op, "check" | "install" | "cancel"),
            "Invalid update command"
        );
        return app.updates.command(app, op).await;
    }
    availability::refresh_if_due(app);
    if cmd == "snapshot" {
        if let Err(e) = approvals::sweep(app) {
            app.diagnostics.error("approval.sweep", &e);
        }
        if app.updates.draining() {
            app.updates.command(app, "poll").await?;
        }
        return snapshot::read(app, args).await;
    }
    if cmd == "snapshot.wait" {
        return wait_for_change(app, a).await;
    }
    if matches!(
        cmd,
        "instructions.get" | "instructions.set" | "prompt.list" | "prompt.save" | "prompt.delete"
    ) {
        let app = app.clone();
        let cmd = cmd.to_owned();
        let id = id.to_owned();
        return tokio::task::spawn_blocking(move || {
            let _activity = app.updates.activity()?;
            match cmd.as_str() {
                "instructions.get" => guidance::settings(&app.home),
                "instructions.set" => app.instruction_writer.save(&app, &id, &args),
                _ => prompts::command(&app, &cmd, &args),
            }
        })
        .await?;
    }
    let _activity = if cmd == "broker.next" {
        None
    } else {
        Some(app.updates.activity()?)
    };
    match cmd {
        "broker.visibility" => {
            app.broker.visibility(a);
            return Ok(json!({}));
        }
        "broker.next" => {
            app.broker.visibility(a);
            app.broker.arrived(app, id)?;
            return Ok(app.broker.next(app, a["hold_ms"].as_u64()).await);
        }
        "broker.reply" => return app.broker.reply(args),
        "wake.refresh" => return calendar::refresh(app).await,
        "stop" => return Ok(json!({})),
        "claude.get" => return Ok(json!({"enabled":guidance::claude(&app.db.lock())?})),
        "protected.get" => return Ok(json!({"enabled":protected_mode(&app.db.lock())?})),
        "tip.get" => return tips::command(app, "get", a).await,
        "tip.set" => return tips::command(app, "set", a).await,
        "tip.today" => return tips::command(app, "today", a).await,
        "chat.search" => return find::search(app, a).await,
        "history.around" => return find::around(&app.db.lock(), a),
        "history.after" => return find::after(&app.db.lock(), a),
        "history.before" => return history::before(&app.db.lock(), a),
        "usage.breakdown" => return usage::breakdown(app).await,
        "usage.workflow_summary" => return workflow::summary(app, a).await,
        "workflow.get" => return workflow::status(app).await,
        "workflow.set" => return workflow::set(app, a),
        "workflow.later" => return workflow::later(app, a).await,
        "chat.export" => return export::chat(app, a).await,
        "attachment.image" => return sources::attachment_image(app, a).await,
        "memory.history" => return sources::memory_history(app, a),
        "activity.transcript" => return activity::transcript(&app.db.lock(), a),
        "job.control" => {
            let (run, job) = (required(a, "run")?, required(a, "job")?);
            tools::control_job(app, run, job, a).await?;
            return Ok(json!({}));
        }
        "command.full" | "source" => return sources::viewer(app, a, cmd == "command.full").await,
        "approval.decide" => return approvals::decide(app, a).await,
        "project.changes" | "project.apply" | "project.discard" | "project.trust" => {
            return copies::command(app, cmd, a).await;
        }
        "rewind.preview" | "rewind.apply" | "rewind.undo" => {
            // A rewind moves runs out of their chat, so note review runs first.
            if cmd == "rewind.apply" {
                workflow::settle(app);
            }
            return rewind::command(app, cmd, a).await;
        }
        "thread.result" => return chats::result(&app.db.lock(), required(a, "thread")?),
        "run.thread" => {
            return one(
                &app.db.lock(),
                "SELECT json_object('thread',thread) FROM runs WHERE id=?",
                [required(a, "run")?],
            );
        }
        _ => {}
    }
    if let Some(op) = cmd.strip_prefix("remote.") {
        return remote::command(app, op, a).await;
    }
    if let Some(op) = cmd.strip_prefix("git.") {
        return git::command(app, op, a).await;
    }
    if let Some(op) = cmd.strip_prefix("document.") {
        return documents::command(app, op, args).await;
    }
    if let Some(op) = cmd.strip_prefix("mcp.") {
        return connections::command(app, op, a).await;
    }
    if let Some((kind, op)) = cmd.split_once('.')
        && matches!(kind, "provider" | "gmail")
    {
        return account(app, kind, op, a).await;
    }
    // Disk access stays outside the transaction. Its error waits until a retried
    // command had the chance to return its receipt.
    let mut task = Value::Null;
    let resolved = if matches!(cmd, "schedule.create" | "schedule.update") {
        task = a.clone();
        triggers::resolve(app, &mut task).await
    } else {
        Ok(())
    };
    let mut cancel = vec![];
    let mut retired = vec![];
    // A finished review must count before its chat goes away.
    if matches!(cmd, "thread.delete" | "project.delete") {
        workflow::settle(app);
    }
    let mut cleanup = None;
    let files = if matches!(cmd, "send" | "chat.start" | "steer" | "followup.queue") {
        uploads::prepare(app, a).await
    } else {
        Ok(Vec::new())
    };
    let draft = if cmd == "followup.retract" {
        uploads::DraftFiles::prepare(app, a).await
    } else {
        Ok(uploads::DraftFiles::default())
    };
    let attached = files.as_ref().is_ok_and(|files| !files.is_empty());
    let _project = if matches!(cmd, "project.folders" | "project.delete") {
        Some(copies::lease(required(a, "project")?).await)
    } else {
        None
    };
    let retirement = match cmd {
        "thread.delete" => {
            Some(maintenance::Retired::reserve(app, required(a, "thread")?, false).await)
        }
        "project.delete" => {
            Some(maintenance::Retired::reserve(app, required(a, "project")?, true).await)
        }
        _ => None,
    };
    // A repeated create must not allocate a second private workspace while
    // the first caller is waiting to publish its receipt.
    let _creation = if cmd == "project.create" {
        Some(copies::lease(&format!("create:{id}")).await)
    } else {
        None
    };
    let excerpts = if matches!(cmd, "context.compact" | "memory.edit" | "memory.undo") {
        notes::prepare(app, cmd, a, id).await
    } else {
        Ok(helix_memory::Excerpts::default())
    };
    let change = folders::change(app, cmd, a, id).await;
    let (prepared, failed) = match folders::for_command(app, cmd, a, id).await {
        Ok(project) => (project, None),
        Err(error) => (None, Some(error)),
    };
    // Even a project chat may later be detached. Wait for retirement of a
    // former local workspace at the same client-generated ID. Local launches
    // already own this lease. Acquire project before chat, as deletion does.
    let chat_lease = if cmd == "chat.start" && a["project"].is_string() && prepared.is_some() {
        Some(copies::lease(&format!("chats:{}", required(a, "thread")?)).await)
    } else {
        None
    };
    // A literal /compact consumes the same selected excerpts as the context
    // command, but publishes them as a new run in the existing chat.
    let compaction = if cmd == "send"
        && a["text"].as_str().is_some_and(|s| s.trim() == "/compact")
        && !attached
        && a["context"].as_array().is_none_or(Vec::is_empty)
    {
        prepare_compaction(app, required(a, "thread")?, id)
            .await
            .map(Some)
    } else {
        Ok(None)
    };
    let committed = commit(app, cmd, a, id, prepared.as_ref(), |db, folder| {
        let key = digest(format!("{cmd}:{a}"));
        if let Some(v) = find(db, "SELECT response FROM receipts WHERE id=? AND command=?", params![id, key])? {
            if cmd == "claude.set" {
                return Ok(json!({"enabled":guidance::claude(db)?}));
            }
            if cmd == "protected.set" {
                return Ok(json!({"enabled":protected_mode(db)?}));
            }
            let receipt: Value = serde_json::from_str(&v)?;
            if cmd == "memory.edit" && receipt.get("conflict").is_some() {
                return notes::replay_conflict(app, db, a);
            }
            if cmd.starts_with("schedule.") && !matches!(cmd, "schedule.run_now" | "schedule.delete") {
                return helix_calendar::command(db, "get", receipt, now());
            }
            return Ok(receipt);
        }
        ensure!(!app.instruction_writer.reserved(id) && find(db, "SELECT id FROM receipts WHERE id=?", [id])?.is_none(), "Command was already used for another action.");
        if let Some(error) = failed {
            return Err(error);
        }
        if id.starts_with("remote:") {
            remote::check_target(app, db, cmd, a)?;
        }
        let result = match cmd {
            "claude.set" => {
                let enabled = a["enabled"].as_bool().context("Expected enabled as a boolean.")?;
                db.execute("UPDATE instruction_settings SET claude=? WHERE singleton=1", [enabled])?;
                json!({"enabled":enabled})
            }
            "protected.set" => {
                let enabled = a["enabled"].as_bool().context("Expected enabled as a boolean.")?;
                db.execute("UPDATE service_settings SET protected=? WHERE singleton=1", [enabled])?;
                json!({"enabled":enabled})
            }
            "project.create" => change?.context("Missing project folder")?.create(db, a)?,
            "project.folders" => folders::edit(&change?.context("Missing project folders")?, app, db, a, &mut retired)?,
            "thread.create" => chats::create(db, &a["project"], a["title"].as_str().unwrap_or("New Chat"))?,
            "chat.start" => {
                // First send and its thread are one transaction. A rejected
                // submission leaves the original draft entirely in the UI.
                chats::insert(db, required(a, "thread")?, &a["project"], "New Chat")?;
                send(app, db, a, files, false, folder)?
            }
            "thread.assign" => chats::assign(app, db, a)?,
            "thread.pin" => chats::pin(db, a)?,
            "thread.rename" => chats::rename(db, a)?,
            "project.delete" | "thread.delete" => {
                let project=cmd=="project.delete";
                let plan = retirement.context("Missing retirement plan")??;
                plan.validate(db,required(a,if project {"project"} else {"thread"})?,project)?;
                cleanup = Some(plan);
                remove(app, db, a, project, &mut retired)?
            },
            "send" => send_with_compaction(app, db, a, files, false, folder, compaction?)?,
            "context.compact" => compact_context(app, db, a, &excerpts?)?,
            "memory.edit" | "memory.undo" => notes::command(app, db, cmd, a, &excerpts?)?,
            "followup.queue" => followups::queue(app, db, a, files, id, folder)?,
            "followup.edit" => followups::edit(db, a)?,
            "followup.retract" => {
                let reply = followups::retract(db, a)?;
                if let Err(error) = &draft { bail!("{error}"); }
                reply
            },
            "answer" => {
                answer(db, a)?;
                json!({})
            }
            "wake" => waits::wake(db, a, id)?,
            "steer" | "cancel" | "pause" | "resume" => control(app, db, cmd, a, files, id, &mut cancel)?,
            "artifact_state" => {
                let (id, revision) = (required(a, "artifact_id")?, a["revision"].as_i64().context("Missing revision")?);
                let manifest = one(db, "SELECT manifest FROM artifacts WHERE id=? AND revision=?", params![id, revision])?;
                artifact::state(&manifest, &a["state"])?;
                db.execute("UPDATE artifacts SET state=? WHERE id=? AND revision=?", params![a["state"].to_string(), id, revision])?;
                // Mark the corresponding timeline item dirty so a delta includes the new state.
                db.execute(
                    "UPDATE events SET data=data WHERE run=(SELECT run FROM artifacts WHERE id=?1)
                    AND kind='artifact' AND json_extract(data,'$.artifact_id')=?1",
                    [id],
                )?;
                json!({})
            }
            _ if cmd.starts_with("schedule.") => {
                let op = &cmd[9..];
                let a = if matches!(op, "create" | "update") {
                    resolved?;
                    if op == "create" && a["project"].is_null() {
                        task["project"] = json!(calendar::TASK_FOLDER);
                    }
                    &task
                } else {
                    a
                };
                if matches!(op, "create" | "update") {
                    let project = required(a, "project")?;
                    ensure!(project == calendar::TASK_FOLDER || find(db, "SELECT id FROM projects WHERE id=?", [project])?.is_some(), "Choose a current project or a task folder");
                    calendar::check_mode(app, db, op, a)?;
                }
                let mut data = if op == "run_now" {
                    calendar::run_now(app, db, a, folder)?
                } else {
                    helix_calendar::command(db, op, a.clone(), now())?
                };
                if op == "history" {
                    // The thread index narrows the lookup. Later user turns in
                    // that chat are separate roots and do not belong to this run.
                    let mut usage = db.prepare_cached(
                        "SELECT sum(input),sum(output),sum(cached),sum(missing)
                         FROM runs WHERE thread=(SELECT thread FROM runs WHERE id=?1)
                         AND root_run=?1 HAVING count(*)>0"
                    )?;
                    for item in data.as_array_mut().into_iter().flatten() {
                        item["result"] = json!(find(db, "SELECT substr(text,1,400) FROM events WHERE run=? AND kind IN ('assistant','error') ORDER BY id DESC LIMIT 1", [s(&item["run_id"])])?);
                        item["usage"] = usage.query_row([s(&item["run_id"])], |row| Ok(json!({
                            "input": row.get::<_, i64>(0)?, "output": row.get::<_, i64>(1)?,
                            "cached": row.get::<_, i64>(2)?, "missing": row.get::<_, i64>(3)?
                        }))).optional()?.unwrap_or_default();
                    }
                } else if !matches!(op, "list" | "get") {
                    calendar::retire(db, &mut cancel)?;
                }
                data
            }
            _ => bail!("Unknown service command"),
        };
        if !matches!(cmd, "schedule.list" | "schedule.get" | "schedule.history" | "artifact_state") {
            // Keep idempotency receipts free of prompts, account metadata and removed data.
            let receipt = match cmd {
                "memory.edit" if result.get("conflict").is_some() => json!({"conflict":true}),
                "schedule.create" | "schedule.update" | "schedule.pause" | "schedule.resume" |
                "schedule.cancel" | "project.create" | "thread.create" | "thread.assign" | "thread.pin" |
                "followup.retract" => json!({"id":result["id"]}),
                _ => result.clone(),
            };
            db.execute("INSERT INTO receipts VALUES(?,?,?)", params![id, key, receipt.to_string()])?;
        }
        Ok(result)
    }).await;
    drop(chat_lease);
    drop(prepared);
    // A transaction that failed may have left an archive copy that no row owns.
    // The collector skips active copies and rechecks each settled ticket.
    if attached && committed.is_err() {
        let result = store::sweep_archive(app).await;
        if let Err(e) = result {
            app.diagnostics.error("uploads.unsent", &e);
        }
    }
    let mut value = committed?;
    if let Ok(draft) = draft {
        draft.publish(&mut value);
    }
    if matches!(cmd, "followup.queue" | "followup.retract" | "followup.edit") {
        app.followup_changed.notify_waiters();
    }
    for run in cancel {
        app.cancel_tasks(&run);
    }
    match cmd {
        "send" | "chat.start" | "steer" | "followup.queue" => {
            documents::context::mark(app, documents::context::parse(a)?, true).await;
        }
        "followup.retract" => {
            let items = documents::context::parse(&value)?;
            documents::context::mark(app, items, false).await;
        }
        _ => {}
    }
    if cmd == "protected.set" && a["enabled"] == true {
        // Jobs and MCP servers started before the switch run unconfined.
        // Stop them so no shell or server keeps access protected mode removes.
        for job in app.jobs.lock().values() {
            job.cancel();
        }
        for call in app.unconfined.lock().values() {
            call.cancel();
        }
        let runs: Vec<String> = app.active.lock().keys().cloned().collect();
        for run in runs {
            app.broker.release(&run);
        }
        // Project servers can outlive every active run. Drain the whole pool
        // without holding its lock while waiting for processes to exit.
        let extensions = std::mem::take(&mut *app.extensions.lock());
        extensions.shutdown().await;
    }
    if !retired.is_empty() {
        // Detach the original and its reviewed copy together. A new project
        // can be opened at the same path while the old processes exit.
        let closing: Vec<_> = {
            let mut pool = app.extensions.lock();
            retired
                .iter()
                .map(|folder| pool.release_project(folder))
                .collect()
        };
        for closed in closing {
            closed.await;
        }
    }
    if let Some(cleanup) = cleanup {
        cleanup.clean(app).await;
    }
    // Withdrawn and cancelled messages leave their copies to remove.
    if matches!(cmd, "followup.retract" | "cancel" | "steer") {
        let pending = find(&app.db.lock(), "SELECT id FROM memory_unlink LIMIT 1", [])?;
        if pending.is_some() {
            // The command is committed. Startup cleans up what remains.
            let result = store::sweep_archive(app).await;
            if let Err(e) = result {
                app.diagnostics.error("uploads.withdrawn", &e);
            }
        }
    }
    if matches!(cmd, "thread.delete" | "project.delete") {
        rewind::prune(app).await?;
        tips::prune(app).await?;
        store::sweep_archive(app).await?;
    }
    if cmd.starts_with("schedule.")
        || matches!(cmd, "project.delete" | "cancel" | "resume" | "wake")
    {
        app.schedule.notify_one();
        app.triggers.notify();
    }
    app.dispatch.notify_one();
    Ok(value)
}

async fn commit(
    app: &App,
    cmd: &str,
    args: &Value,
    id: &str,
    folder: Option<&folders::Prepared>,
    apply: impl FnOnce(&Connection, Option<&folders::Prepared>) -> Result<Value>,
) -> Result<Value> {
    if cmd == "followup.queue" {
        followups::submit(app, args, id, apply).await
    } else {
        app.transaction(|db| apply(db, folder))
    }
}

async fn account(app: &App, kind: &str, op: &str, a: &Value) -> Result<Value> {
    if app.fixture {
        ensure!(
            op == "status",
            "Account changes are disabled in the isolated test build"
        );
        return Ok(app.profiles.lock()[kind].clone());
    }
    if op == "logout" {
        let profiles = app.profiles.lock().clone();
        let account = a["account"].as_str().unwrap_or_default();
        if kind == "gmail" {
            ensure!(
                profiles[kind]["account"] == account
                    || (account.is_empty() && profiles[kind]["connected"] != true),
                "Gmail account changed. Refresh Settings."
            );
        } else {
            ensure!(
                !account.is_empty(),
                "Choose the ChatGPT account to sign out."
            );
        }
        if !account.is_empty() {
            // Refuse new work for this profile before cancelling existing owners.
            {
                let mut profiles = app.profiles.lock();
                if kind == "gmail" {
                    profiles["gmail"]["connected"] = json!(false);
                } else if let Some(profiles) = profiles["provider"]["accounts"].as_array_mut() {
                    for profile in profiles.iter_mut().filter(|p| p["id"] == account) {
                        profile["connected"] = json!(false);
                    }
                }
            }
            app.changed();
            // Gmail disconnect cancels mail operations through its own session token.
            if kind == "provider" {
                let mut cancel = vec![];
                app.transaction(|db| {
                for id in rows(db, "SELECT json_quote(id) FROM runs WHERE account=? AND parent IS NULL AND status IN ('ready','running','waiting','paused')", [account])? {
                    cancel_tree(db, s(&id), &mut cancel)?;
                }
                Ok(())
            })?;
                for id in cancel {
                    app.cancel_tasks(&id);
                }
            }
        }
    }
    let result = if kind == "provider" {
        let p = app.provider.as_ref().context("ChatGPT is unavailable")?;
        if op == "status" {
            availability::refresh_after_request(app);
            return Ok(app.profiles.lock()["provider"].clone());
        }
        let result = p.command(op, a.clone()).await;
        if op == "limits" {
            // A reading arriving during sign-out cannot reconnect the account.
            availability::refresh_after_request(app);
            return result;
        }
        {
            let mut profiles = app.profiles.lock();
            profiles["provider"] = p.status();
        }
        result
    } else {
        let g = app.gmail.as_ref().context("Gmail is unavailable")?;
        let result = match op {
            "cancel_login" => {
                if let Some(cancel) = app.login.lock().remove(kind) {
                    cancel.cancel();
                }
                g.command("status", json!({})).await
            }
            "login" => {
                let token = app.shutdown.child_token();
                {
                    let mut logins = app.login.lock();
                    ensure!(!logins.contains_key(kind), "Sign-in already in progress");
                    logins.insert(kind.to_owned(), token.clone());
                }
                let result = tokio::select! {
                    _ = token.cancelled() => Err(anyhow::anyhow!("Gmail sign-in cancelled.")),
                    r = g.command(op, a.clone()) => r,
                };
                app.login.lock().remove(kind);
                result
            }
            _ => g.command(op, a.clone()).await,
        };
        if let Ok(status) = &result {
            app.profiles.lock()["gmail"] = status.clone();
        }
        result
    };
    app.changed();
    app.schedule.notify_one();
    app.triggers.notify();
    if (kind, op) == ("gmail", "login") {
        app.triggers.signed_in();
    }
    result
}

pub fn validate_accounts(app: &Service, a: &Value) -> Result<(String, Value)> {
    let profiles = app.profiles.lock();
    let provider = &profiles["provider"];
    let account = a["account"].as_str().unwrap_or(s(&provider["account"]));
    ensure!(
        !account.is_empty()
            && provider["accounts"]
                .as_array()
                .is_some_and(|accounts| accounts.iter().any(|p| p["id"] == account
                    && p["connected"] == true
                    && p["plan_enabled"] != false
                    && p["usage_limited"] != true)),
        "Connect a ChatGPT account with plan usage available."
    );
    let requested = match a.get("model") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_str().context("Invalid ChatGPT model.")?),
    };
    let model = if account == provider["account"] {
        let slug = requested
            .or_else(|| provider["model"].as_str())
            .context("GPT-6.3 Astra is unavailable. Choose a model from this account’s catalog.")?;
        provider["models"]
            .as_array()
            .and_then(|models| models.iter().find(|m| m["slug"] == slug))
            .context("This model is no longer available. Choose another model before sending.")?
            .clone()
    } else {
        // Background tasks retain their own registration when the user
        // switches the active profile in the interface.
        app.provider
            .as_ref()
            .context("ChatGPT is unavailable.")?
            .model_status(account, requested)?
    };
    if !a["speed"].is_null() {
        ensure!(
            a["mode"] != "persistent",
            "Persistent has no speed setting."
        );
        ensure!(
            model["speed_tiers"]
                .as_array()
                .is_some_and(|tiers| tiers.iter().any(|t| t["id"] == a["speed"])),
            "This speed is unavailable for the selected model. Choose another before sending."
        );
    }
    if a["mode"] == "persistent" {
        ensure!(
            a["effort"].is_null(),
            "Choose one fixed effort or Persistent."
        );
        ensure!(
            model["persistent_available"] != false
                && model["capabilities"]["persistent"] != "Unavailable",
            "Persistent is unavailable for this model. Choose a different reasoning effort."
        );
    } else if !a["effort"].is_null() {
        ensure!(
            model["effort_levels"]
                .as_array()
                .is_some_and(|levels| levels.contains(&a["effort"])),
            "This effort is unavailable for the selected model. Choose another level before sending."
        );
    }
    Ok((account.to_owned(), model))
}

pub fn new_thread(db: &Connection, project: &str, title: &str) -> Result<Value> {
    chats::create(db, &json!(project), title)
}

fn remove(
    app: &Service,
    db: &Connection,
    a: &Value,
    project: bool,
    retired: &mut Vec<PathBuf>,
) -> Result<Value> {
    let (term, id) = if project {
        ("t.project", required(a, "project")?)
    } else {
        ("t.id", required(a, "thread")?)
    };
    git::worktree::before_delete(app, db, id, project)?;
    let owned = rows(
        db,
        &format!(
            "SELECT json_array(r.id,r.status,t.project,r.parent,r.fork_pending) FROM runs r JOIN threads t ON t.id=r.thread WHERE {term}=?"
        ),
        [id],
    )?;
    for r in &owned {
        ensure!(
            matches!(s(&r[1]), "completed" | "failed" | "cancelled")
                && r[4] == 0
                && !app.active.lock().contains_key(s(&r[0]))
                && !app.jobs.lock().keys().any(|key| key
                    .split_once(':')
                    .is_some_and(|(owner, _)| owner == s(&r[0]))),
            "Stop active work first"
        );
    }
    if project {
        if let Some(path) = find(db, "SELECT path FROM projects WHERE id=?", [id])? {
            let copy = app.root.join("projects").join(id).join("workspace");
            if copy != Path::new(&path) {
                retired.push(copy);
            }
            retired.push(PathBuf::from(path));
        }
        for folder in folders::paths(db, id)? {
            folders::retire(app, id, s(&folder), retired);
        }
        helix_calendar::delete_project(db, id)?;
        helix_memory::delete_project(db, &app.root, id)?;
        db.execute("DELETE FROM projects WHERE id=?", [id])?;
    } else {
        // A chat may also have a private folder from before it joined a
        // project. Its project and scheduled task folders can still be shared.
        retired.push(app.root.join("chats").join(id).join("workspace"));
        let project = chats::scope(
            id,
            &one(
                db,
                "SELECT json_quote(project) FROM threads WHERE id=?",
                [id],
            )?,
        );
        for r in &owned {
            helix_calendar::delete_run(db, s(&r[0]))?;
            if !r[3].is_null() {
                helix_memory::delete_thread(db, &app.root, &project, s(&r[0]))?;
            }
        }
        helix_memory::delete_thread(db, &app.root, &project, id)?;
        db.execute("DELETE FROM threads WHERE id=?", [id])?;
    }
    Ok(json!({}))
}

/// Reads a resolved path. A link that appears in it after the caller's checks
/// is refused.
pub fn read_local(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "The selected file exceeds the local size limit or is not a regular file"
    );
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "File grew beyond the attachment size limit"
    );
    Ok(bytes)
}

pub(super) fn project_guidance(file: &Path) -> String {
    const PREFIX: usize = 128 * 1024;
    // Project files are writable by confined jobs, and this read runs in
    // the unconfined service. Refuse a symlinked AGENTS.md so a job cannot
    // point it at a secret and have the service send it to the model.
    let read = || -> Result<Vec<u8>> {
        let input = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(file)?;
        ensure!(input.metadata()?.is_file(), "Not a regular file");
        helix_worker::check_install_path(&file.canonicalize()?)?;
        let mut data = Vec::new();
        input.take((PREFIX + 1) as u64).read_to_end(&mut data)?;
        Ok(data)
    };
    if fs::symlink_metadata(file).is_err() {
        return String::new();
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let Ok(data) = read() else {
        return format!(
            "Could not read the project {name}. Check it in the workspace before making changes."
        );
    };
    let prefix = String::from_utf8_lossy(&data[..data.len().min(PREFIX)]);
    let incomplete = data.len() > PREFIX || matches!(prefix, std::borrow::Cow::Owned(_));
    let mut text = prefix[..prefix.floor_char_boundary(PREFIX)].to_string();
    if incomplete {
        text.push_str(&format!("\n\n[The project {name} was truncated or contains non-UTF-8 bytes. Read the original with workspace before making changes.]"));
    }
    text
}

// Only change replay for the next request. An existing request, tool, wait
// or queued message stays with its owner, even during a long-running task.
fn compact_context(
    app: &Service,
    db: &Connection,
    args: &Value,
    excerpts: &helix_memory::Excerpts,
) -> Result<Value> {
    let id = required(args, "run")?;
    let base = args["base"].as_i64().context("Missing context revision.")?;
    let latest = find(
        db,
        "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
        [required(args, "thread")?],
    )?;
    ensure!(
        latest.as_deref() == Some(id),
        "The chat has changed. Reopen the context window and try again."
    );
    let result = Run::get(db, id)?
        .context(db, &app.root)?
        .with_excerpts(excerpts)
        .command(json!({"op":"compact","base":base}))?;
    event(
        db,
        id,
        "activity",
        "Compacted context",
        json!({"tool":"memory","op":"compact","revision":result["revision"]}),
    )?;
    Ok(json!({"revision":result["revision"],"prefix_changed":result["prefix_changed"]}))
}

/// Test setup can insert a complete run in one fixture transaction.
#[cfg(test)]
pub fn new_run(app: &Service, db: &Connection, a: &Value, scheduled: bool) -> Result<Value> {
    send(
        app,
        db,
        a,
        uploads::load(&a["files"]),
        scheduled,
        folders::fixture(app, db, a, scheduled)?.as_ref(),
    )
}

async fn prepare_compaction(
    app: &App,
    thread: &str,
    receipt: &str,
) -> Result<(String, helix_memory::Excerpts)> {
    let id = uuid();
    let excerpts = helix_memory::Excerpts::default();
    {
        let db = app.db.lock();
        if find(&db, "SELECT id FROM receipts WHERE id=?", [receipt])?.is_none()
            && let Some(last) = find(
                &db,
                "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
                [thread],
            )?
        {
            // The lead's selection belongs to its thread. Bind the read to the
            // future run ID and revalidate the project and access at commit.
            let mut owner = Run::get(&db, &last)?;
            owner.id.clone_from(&id);
            owner.root_run.clone_from(&id);
            owner
                .context(&db, &app.root)?
                .with_excerpts(&excerpts)
                .prepare_note_excerpts(false)?;
        }
    }
    Ok((
        id,
        sources::read_excerpts(excerpts, &CancellationToken::new()).await?,
    ))
}

pub(super) fn send(
    app: &Service,
    db: &Connection,
    a: &Value,
    files: Result<Vec<uploads::Loaded>>,
    scheduled: bool,
    prepared: Option<&folders::Prepared>,
) -> Result<Value> {
    send_with_compaction(app, db, a, files, scheduled, prepared, None)
}

fn send_with_compaction(
    app: &Service,
    db: &Connection,
    a: &Value,
    files: Result<Vec<uploads::Loaded>>,
    scheduled: bool,
    prepared: Option<&folders::Prepared>,
    compaction: Option<(String, helix_memory::Excerpts)>,
) -> Result<Value> {
    let thread = required(a, "thread")?;
    ensure!(
        !app.rewinding.lock().contains(thread),
        "This chat is being rewound. Try again in a moment."
    );
    let text = uploads::text(a)?;
    let selected = documents::context::parse(a)?;
    let prior = rows(
        db,
        "SELECT json_array(account,status,gmail,model) FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid",
        [thread],
    )?;
    // A follow-up without a model keeps the last explicit choice. Only a
    // new chat or a legacy Astra conversation can use the profile default.
    let inherited;
    let selection = if a["model"].is_null()
        && let Some(last) = prior.last()
    {
        inherited = json!({"account":a["account"],"model":last[3],"mode":a["mode"],"effort":a["effort"],"speed":a["speed"]});
        &inherited
    } else {
        a
    };
    let (account, model) = validate_accounts(app, selection)?;
    let scope = one(
        db,
        "SELECT json_array(t.project,p.path,t.title) FROM threads t LEFT JOIN projects p ON p.id=t.project WHERE t.id=?",
        [thread],
    )?;
    let mode = a["mode"].as_str().unwrap_or("local");
    let effort = a["effort"].as_str();
    ensure!(
        matches!(mode, "persistent" | "local"),
        "Choose Local or Persistent"
    );
    ensure!(
        a.get("project").is_none_or(|project| project == &scope[0]),
        "The selected project changed. Check the folder and send again."
    );
    let worktree = git::worktree::cwd(db, a, &scope[0])?;
    let (id, excerpts) = compaction.unwrap_or_else(|| (uuid(), helix_memory::Excerpts::default()));
    let prepared =
        prepared.context("The selected project changed. Check the folder and send again.")?;
    let (path, instructions) = if scope[0].is_null() {
        let task = if scheduled {
            Some(required(a, "id")?)
        } else {
            None
        };
        prepared.bind_local(app, db, thread, task)?
    } else {
        prepared.bind(db, s(&scope[0]), s(&scope[1]), &id, worktree.as_deref())?
    };
    for p in &prior {
        ensure!(
            p[0] == account,
            "Use a new chat for another ChatGPT account."
        );
        ensure!(
            matches!(s(&p[1]), "completed" | "cancelled" | "failed"),
            "A run is already active in this chat"
        );
    }
    // A different connected mailbox must never redirect this chat's mail.
    // A disconnected mailbox does not block non-mail work.
    let profiles = app.profiles.lock();
    let mail = &profiles["gmail"];
    let gmail = prior
        .iter()
        .find_map(|p| p[2].as_str())
        .or_else(|| a["gmail"].as_str())
        .or_else(|| {
            mail["account"]
                .as_str()
                .filter(|_| mail["connected"] == true)
        })
        .map(str::to_owned);
    drop(profiles);
    let at = now();
    db.execute(
        "INSERT INTO runs(id,thread,root_run,cwd,account,gmail,mode,effort,model,context_window,grants,status,started,budget,instructions,scheduled)
        VALUES(?,?,?,?,?,?,?,?,?,?,'[]','ready',?,2048,?,?)",
        params![id, thread, id, path.to_str().context("Choose a UTF-8 path")?, account, gmail, mode, effort,
            required(&model,"slug")?, model["context_window"].as_i64(), at, instructions, scheduled],
    )?;
    let mut files = uploads::capture(&app.root, &path, files)?;
    let title = if prior.is_empty() && matches!(scope[2].as_str(), Some("New Chat" | "New chat")) {
        let subject = selected.first().map(documents::context::title);
        clip(
            text.trim()
                .lines()
                .next()
                .or_else(|| files.first().map(uploads::Upload::name))
                .or(subject.as_deref())
                .unwrap_or("New Chat"),
            85,
        )
    } else {
        s(&scope[2]).to_owned()
    };
    db.execute(
        "UPDATE threads SET title=?,updated=? WHERE id=?",
        params![title, at, thread],
    )?;
    let r = Run::get(db, &id)?;
    if text.trim() == "/compact" && files.is_empty() && selected.is_empty() {
        let result = r
            .context(db, &app.root)?
            .with_excerpts(&excerpts)
            .command(json!({"op":"compact"}))?;
        event(db, &id, "user", text, json!({}))?;
        event(
            db,
            &id,
            "assistant",
            "Context rebuilt from saved instructions, notes and source references. Originals remain available.",
            result,
        )?;
        finish(db, &id, "completed", None)?;
        return Ok(json!({"run":id,"thread":thread}));
    }
    let source = uploads::record(&r, db, &app.root, "initial", text, &mut files, &selected)?;
    uploads::seen(app, &r.thread, &files);
    // Run::get reads the speed back from this message for the whole task.
    let (names, paths) = uploads::listed(&files);
    let mut data = json!({"source_id":source,"files":names,"paths":paths,"screens":uploads::screens(&files),
        "speed":a["speed"]});
    if !selected.is_empty() {
        data["context"] = json!(selected);
    }
    event(db, &id, "user", text, data)?;
    if !scheduled
        && !text.trim().is_empty()
        && prior.is_empty()
        && matches!(scope[2].as_str(), Some("New Chat" | "New chat"))
        && a["auto_title"] == true
    {
        titles::queue(db, &r, &title)?;
    }
    Ok(json!({"run":id,"thread":thread}))
}

pub fn cancel_tree(db: &Connection, run: &str, cancel: &mut Vec<String>) -> Result<()> {
    for id in rows(
        db,
        "WITH RECURSIVE tree(id,depth) AS (
           SELECT id,0 FROM runs WHERE id=? UNION ALL
           SELECT r.id,t.depth+1 FROM runs r JOIN tree t ON r.parent=t.id
         ) SELECT json_quote(r.id) FROM runs r JOIN tree t ON r.id=t.id
             WHERE r.status IN ('ready','running','paused','waiting') ORDER BY t.depth DESC",
        [run],
    )? {
        let id = s(&id);
        finish(db, id, "cancelled", None)?;
        cancel.push(id.to_owned());
    }
    Ok(())
}

pub fn pause_tree(db: &Connection, run: &str) -> Result<()> {
    for child in rows(
        db,
        "SELECT json_quote(id) FROM runs WHERE (id=? OR root_run=?) AND status IN ('ready','running','waiting')",
        params![run, run],
    )? {
        let id = s(&child);
        db.execute(
            "INSERT OR REPLACE INTO suspended SELECT id,status FROM runs WHERE id=?",
            [id],
        )?;
        db.execute("UPDATE runs SET status='paused' WHERE id=?", [id])?;
        event(db, id, "status", "Paused", json!({}))?;
    }
    Ok(())
}

fn control(
    app: &Service,
    db: &Connection,
    cmd: &str,
    a: &Value,
    files: Result<Vec<uploads::Loaded>>,
    source: &str,
    cancel: &mut Vec<String>,
) -> Result<Value> {
    let run = required(a, "run")?;
    let r = Run::get(db, run)?;
    ensure!(
        !matches!(r.status.as_str(), "completed" | "cancelled" | "failed"),
        "Run already ended"
    );
    match cmd {
        "cancel" => cancel_tree(db, run, cancel)?,
        "pause" => pause_tree(db, run)?,
        "resume" => {
            ensure!(r.status == "paused", "This run is not paused");
            for child in rows(
                db,
                "SELECT json_quote(id) FROM runs WHERE (id=? OR root_run=?) AND status='paused'",
                params![run, run],
            )? {
                let id = s(&child);
                let waiting = find(db, "SELECT prior FROM suspended WHERE run=?", [id])?.as_deref()
                    == Some("waiting")
                    && !pending(db, id)?;
                db.execute(
                    "UPDATE runs SET status=? WHERE id=?",
                    params![if waiting { "waiting" } else { "ready" }, id],
                )?;
                db.execute("DELETE FROM suspended WHERE run=?", [id])?;
                event(db, id, "status", "Resumed", json!({}))?;
            }
        }
        "steer" => {
            ensure!(
                a.get("revision").is_none_or(|v| v == r.revision)
                    && a.get("account").is_none_or(|v| v == &r.account),
                "The task changed. Review it before interrupting."
            );
            let text = uploads::text(a)?;
            let selected = documents::context::parse(a)?;
            let mut files = uploads::capture(&app.root, &r.cwd, files)?;
            invalidate(db, run)?;
            for child in rows(db, "SELECT json_quote(id) FROM runs WHERE parent=?", [run])? {
                cancel_tree(db, s(&child), cancel)?;
            }
            let (names, paths) = uploads::listed(&files);
            let mut data = json!({"correction":true,"source":source,"files":names,"paths":paths,"screens":uploads::screens(&files)});
            let mut message = json!({"text":text});
            if !selected.is_empty() {
                data["context"] = json!(selected);
                message["context"] = json!(selected);
            }
            event(db, run, "user", text, data)?;
            notify(db, run, source, "steer", &message)?;
            uploads::stage(db, run, source, &mut files)?;
            cancel.push(run.to_owned());
            db.execute(
                "UPDATE runs SET status='ready' WHERE id=? AND status='running'",
                [run],
            )?;
        }
        _ => unreachable!(),
    }
    Ok(json!({}))
}

/// Answer once a snapshot would differ from the one at `cursor`. An idle
/// interface then has no reason to poll, and sees a change at once.
async fn wait_for_change(app: &App, a: &Value) -> Result<Value> {
    let seen = a["cursor"].as_i64().context("Missing cursor")?;
    // The timeout stops while the Mac sleeps. A wake or a clock change ends
    // the wait instead, so an expired approval or limit shows at once.
    let mut clock = app.power.subscribe();
    // Reading a snapshot also expires approvals and usage limits.
    let expires: Option<i64> = app.db.lock().query_row(
        "SELECT min(expires) FROM approvals WHERE status='pending'",
        [],
        |row| row.get(0),
    )?;
    let due = [expires, availability::next_reset(app)]
        .into_iter()
        .flatten()
        .map(|at| at.saturating_sub(now()).max(2) as u64)
        .min()
        .unwrap_or(u64::MAX);
    let hold = a["hold_ms"]
        .as_u64()
        .unwrap_or(25_000)
        .clamp(100, 3_600_000);
    let mut delay = Duration::from_millis(hold);
    if due != u64::MAX {
        delay = delay.min(Duration::from_secs(due.min(25)));
    }
    let timeout = tokio::time::sleep(delay);
    tokio::pin!(timeout);
    loop {
        // Register before the check, or a change in between is missed.
        let moved = app.moved.notified();
        tokio::pin!(moved);
        moved.as_mut().enable();
        if app.cursor.load(Ordering::Acquire) != seen {
            break;
        }
        tokio::select! {
            _ = &mut moved => {}
            _ = &mut timeout => break,
            _ = clock.changed() => break,
            _ = app.shutdown.cancelled() => break,
        }
    }
    Ok(json!({}))
}
