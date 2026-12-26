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
            eprintln!("Unable to expire approvals: {e}");
        }
        if app.updates.draining() {
            app.updates.command(app, "poll").await?;
        }
        return snapshot(app, a);
    }
    if cmd == "snapshot.wait" {
        return wait_for_change(app, a).await;
    }
    let _activity = if cmd == "broker.next" {
        None
    } else {
        Some(app.updates.activity()?)
    };
    match cmd {
        "broker.next" => {
            app.broker.arrived(app, id)?;
            return Ok(app.broker.next(app, a["hold_ms"].as_u64()).await);
        }
        "broker.reply" => return app.broker.reply(args),
        "wake.refresh" => return calendar::refresh(app).await,
        "stop" => return Ok(json!({})),
        "instructions.get" => return guidance::settings(&app.home, None),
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
        "prompt.list" | "prompt.save" | "prompt.delete" => return prompts::command(app, cmd, a),
        "chat.export" => return export::chat(app, a).await,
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
    let files = if matches!(cmd, "send" | "chat.start" | "steer" | "followup.queue") {
        uploads::prepare(app, a).await
    } else {
        Ok(Vec::new())
    };
    let attached = files.as_ref().is_ok_and(|files| !files.is_empty());
    let committed = app.transaction(|db| {
        let key = digest(format!("{cmd}:{a}"));
        if let Some(v) = find(db, "SELECT response FROM receipts WHERE id=? AND command=?", params![id, key])? {
            if cmd == "instructions.set" {
                return guidance::settings(&app.home, None);
            }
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
        ensure!(find(db, "SELECT id FROM receipts WHERE id=?", [id])?.is_none(), "Command was already used for another action.");
        if id.starts_with("remote:") {
            remote::check_target(app, db, cmd, a)?;
        }
        let result = match cmd {
            "instructions.set" => guidance::settings(&app.home, Some(a))?,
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
            "project.create" => folders::create(app, db, a)?,
            "project.folders" => folders::edit(app, db, a, &mut retired)?,
            "thread.create" => chats::create(db, &a["project"], a["title"].as_str().unwrap_or("New Chat"))?,
            "chat.start" => {
                // First send and its thread are one transaction. A rejected
                // submission leaves the original draft entirely in the UI.
                chats::insert(db, required(a, "thread")?, &a["project"], "New Chat")?;
                send(app, db, a, files, false)?
            }
            "thread.assign" => chats::assign(app, db, a)?,
            "thread.pin" => chats::pin(db, a)?,
            "thread.rename" => chats::rename(db, a)?,
            "project.delete" | "thread.delete" => remove(app, db, a, cmd == "project.delete", &mut retired)?,
            "send" => send(app, db, a, files, false)?,
            "context.compact" => compact_context(app, db, a)?,
            "memory.edit" | "memory.undo" => notes::command(app, db, cmd, a)?,
            "followup.queue" => followups::queue(app, db, a, files, id)?,
            "followup.retract" => followups::retract(db, a)?,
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
                    calendar::run_now(app, db, a)?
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
                "instructions.set" => json!({}),
                "memory.edit" if result.get("conflict").is_some() => json!({"conflict":true}),
                "schedule.create" | "schedule.update" | "schedule.pause" | "schedule.resume" |
                "schedule.cancel" | "project.create" | "thread.create" | "thread.assign" | "thread.pin" |
                "followup.retract" => json!({"id":result["id"]}),
                _ => result.clone(),
            };
            db.execute("INSERT INTO receipts VALUES(?,?,?)", params![id, key, receipt.to_string()])?;
        }
        Ok(result)
    });
    // A transaction that failed may have left an archive copy that no row owns.
    // Copies still being written keep their tickets locked, and nothing else
    // is inside a transaction while the database is locked here.
    if attached
        && committed.is_err()
        && let Err(e) = helix_memory::collect(&app.db.lock(), &app.root)
    {
        eprintln!("Unable to remove unsent attachments: {e}");
    }
    let value = committed?;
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
    // Withdrawn and cancelled messages leave their copies to remove.
    if matches!(cmd, "followup.retract" | "cancel" | "steer") {
        let db = app.db.lock();
        if find(&db, "SELECT id FROM memory_unlink LIMIT 1", [])?.is_some() {
            // The command is committed. Startup cleans up what remains.
            if let Err(e) = helix_memory::collect(&db, &app.root) {
                eprintln!("Unable to remove withdrawn attachments: {e}");
            }
        }
    }
    if matches!(cmd, "thread.delete" | "project.delete") {
        rewind::prune(app)?;
        tips::prune(app)?;
        helix_memory::collect(&app.db.lock(), &app.root)?;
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
            "SELECT json_array(r.id,r.status,t.project,r.parent) FROM runs r JOIN threads t ON t.id=r.thread WHERE {term}=?"
        ),
        [id],
    )?;
    for r in &owned {
        ensure!(
            matches!(s(&r[1]), "completed" | "failed" | "cancelled")
                && !app.active.lock().contains_key(s(&r[0])),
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
fn compact_context(app: &Service, db: &Connection, args: &Value) -> Result<Value> {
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

/// Start a run for the service itself. The owner's messages go through
/// [`command`], which reads their attachments before the database is locked.
pub fn new_run(app: &Service, db: &Connection, a: &Value, scheduled: bool) -> Result<Value> {
    send(app, db, a, uploads::load(&a["files"]), scheduled)
}

fn send(
    app: &Service,
    db: &Connection,
    a: &Value,
    files: Result<Vec<uploads::Loaded>>,
    scheduled: bool,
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
    let path = if let Some(cwd) = &worktree {
        cwd.clone()
    } else if scope[0].is_null() {
        let task = if scheduled {
            Some(required(a, "id")?)
        } else {
            None
        };
        chats::workspace(db, &app.root, thread, task)?
    } else {
        let original = PathBuf::from(scope[1].as_str().context("Project folder is unavailable")?);
        ensure!(original.is_dir(), "Project folder has moved");
        copies::cwd(app, db, s(&scope[0]), &original)?
    };
    ensure!(path.is_dir(), "Project folder has moved");
    helix_worker::project_root(&path, &app.root)?;
    // Read parent AGENTS.md files from this branch, including when the
    // selected folder is a subdirectory of a repository.
    let original = worktree
        .as_deref()
        .or_else(|| scope[1].as_str().map(Path::new))
        .unwrap_or(&path);
    let instructions = guidance::project(db, app, original, &path)?;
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
    let id = uuid();
    let at = now();
    // Bind before inserting this run so clean copies can refresh while idle.
    if let Some(project) = scope[0].as_str() {
        folders::bind(app, db, project, &id)?;
    }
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
        let result = r.context(db, &app.root)?.command(json!({"op":"compact"}))?;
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
    let mut data = json!({"source_id":source,"files":names,"paths":paths,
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
            let mut data = json!({"correction":true,"source":source,"files":names,"paths":paths});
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
    let timeout = tokio::time::sleep(Duration::from_secs(due.min(25)));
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

fn snapshot(app: &App, a: &Value) -> Result<Value> {
    let db = app.db.lock();
    let cursor = app.cursor.load(Ordering::Acquire);
    if a["cursor"] == cursor {
        return Ok(json!({"cursor":cursor,"unchanged":true}));
    }
    // The interface already has both lists as of `lists_after`, whichever chat
    // it shows. Send the rows that changed and the IDs that are gone.
    let lists_after = a["lists_after"]
        .as_i64()
        .filter(|after| (app.instance..=cursor).contains(after));
    let mut projects = rows(
        &db,
        "SELECT json_object('id',id,'seq',rowid,'name',name,'path',path,'created',created,
                'folders',json((SELECT json_group_array(path ORDER BY rowid) FROM project_folders WHERE project=projects.id)))
         FROM projects WHERE ?1 IS NULL OR id IN (SELECT id FROM list_edits WHERE kind='project' AND cursor>?1)
         ORDER BY created,rowid",
        [lists_after],
    )?;
    for project in &mut projects {
        copies::describe(app, project);
    }
    let threads = match lists_after {
        Some(previous) => chats::changed(&db, previous)?,
        None => chats::list(&db, None)?,
    };
    let mut thread = match a["thread"].as_str() {
        Some(id) => find(&db, "SELECT id FROM threads WHERE id=?", [id])?,
        None => None,
    };
    if thread.is_none() && a["draft"] != true {
        thread = find(
            &db,
            "SELECT id FROM threads ORDER BY updated DESC,rowid DESC LIMIT 1",
            [],
        )?;
    }
    let thread = thread.as_deref();
    let previous = a["cursor"].as_i64().unwrap_or_default();
    // Rewinding removes rows, which a delta cannot express.
    let mut after = a["after_event"].as_i64().filter(|n| {
        *n > 0
            && thread == a["thread"].as_str()
            && (app.instance..cursor).contains(&previous)
            && previous >= app.rewound.load(Ordering::Acquire)
    });
    let page = history::snapshot(&db, thread, &mut after, previous, a["windowed"] == true)?;
    // Only the native window opts in. A page reset or a service restart
    // always sends the complete run list along with the fresh history.
    let runs_after = (after.is_some() && a["run_deltas"] == true).then_some(previous);
    let selection = if runs_after.is_some() {
        // Stages of live runs also depend on calls, jobs and open questions.
        "rowid IN (
            SELECT rowid FROM runs WHERE thread=?1 AND status IN ('ready','running','paused','waiting')
            UNION ALL
            SELECT r.rowid FROM run_edits d CROSS JOIN runs r ON r.id=d.run
            WHERE d.cursor>?2 AND r.thread=?1
        )"
    } else {
        "thread=?1"
    };
    let query = format!(
        "SELECT json_object('id',id,'thread',thread,'parent',parent,'root_run',root_run,'status',status,'revision',revision,
        'model',model,'context_window',context_window,
        'started',started,'ended',ended,'mode',mode,'effort',effort,
        'speed',(SELECT coalesce(json_extract(e.data,'$.speed'),if(json_extract(e.data,'$.fast'),'priority')) FROM events e
            WHERE e.run=runs.root_run AND e.kind='user' ORDER BY e.id LIMIT 1),'account',account,'gmail',gmail,'cwd',cwd,
        'wait_for',CASE WHEN status='waiting' THEN wait_for END,'wake_at',CASE WHEN status='waiting' THEN wake_at END,
        'wait_id',CASE WHEN status='waiting' THEN (SELECT max(e.id) FROM events e WHERE e.run=runs.id
            AND e.revision=runs.revision AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting') END,
        'wait_note',CASE WHEN status='waiting' THEN (
            SELECT json_extract(e.data,'$.wait_note') FROM events e WHERE e.run=runs.id AND e.revision=runs.revision
            AND e.kind='status' AND json_extract(e.data,'$.phase')='waiting' ORDER BY e.id DESC LIMIT 1
        ) END,
        'error',error,'deadline',deadline,'usage',json_object('input',input,'output',output,'cached',cached,'missing',missing))
        FROM runs WHERE {selection} ORDER BY rowid"
    );
    let mut runs = if let Some(previous) = runs_after {
        rows(&db, &query, params![thread, previous])?
    } else {
        rows(&db, &query, [thread])?
    };
    usage::measure(&db, &mut runs)?;
    for run in &mut runs {
        if let Some(stage) = activity::stage(&db, run)? {
            run["stage"] = json!(stage);
        }
    }
    // The most recent measured model can belong to an older, unchanged
    // root. Do not derive the context ring from a partial run list.
    let root = find(
        &db,
        "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
        [thread],
    )?;
    let context = if let Some(root) = root {
        let (id, model, window): (String, Option<String>, Option<u64>) = db.prepare_cached(
            "SELECT id,model,context_window FROM runs WHERE id=coalesce((
                 SELECT id FROM runs r WHERE thread=?1 AND parent IS NULL
                 AND EXISTS(SELECT 1 FROM requests WHERE run=r.id AND kind='model' AND status='completed' AND attempts=1 AND input IS NOT NULL)
                 ORDER BY rowid DESC LIMIT 1
             ),?2)"
        )?.query_row(params![thread, root], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let last = inference::last_request(&db, &id, model.as_deref(), window, &app.root)?;
        let revision: i64 = db.query_row(
            "SELECT coalesce(max(revision),0) FROM memory_revisions
             WHERE thread=?1 AND project=(SELECT coalesce(project,'chat:'||id) FROM threads WHERE id=?1)",
            [thread], |row| row.get(0))?;
        json!({"run":root,"revision":revision,"last_request":last})
    } else {
        Value::Null
    };
    let subagents = activity::subagents(&db, thread)?;
    let followups = followups::list(&db, thread)?;
    let pending_pastes = rows(
        &db,
        "SELECT DISTINCT json_quote(path) FROM pending_uploads WHERE path LIKE '%/draft-images/%/Pasted image.png'",
        [],
    )?;
    let background_commands = activity::commands(&db, thread)?;
    let questions = rows(
        &db,
        "SELECT json_object('id',q.id,'run',q.run,'thread',r.thread,'status',q.status,'items',json(items),
        'answers',json(answers))
        FROM questions q JOIN runs r ON r.id=q.run WHERE r.thread=? OR q.status='open' ORDER BY q.rowid",
        [thread],
    )?;
    let schedules = helix_calendar::command(&db, "list", json!({}), now())?;
    let approvals = approvals::pending(&db)?;
    let bytes: i64 = db.query_row("SELECT bytes FROM archive_size", [], |r| r.get(0))?;
    let bytes = bytes
        + ["history.sqlite3", "history.sqlite3-wal"]
            .iter()
            .filter_map(|file| app.root.join(file).metadata().ok())
            .map(|m| m.len() as i64)
            .sum::<i64>();
    let profiles = app.profiles.lock();
    let mut reply = json!({"cursor":cursor,"update":app.updates.state(),"events_after":after,
        "runs_after":runs_after,"lists_after":lists_after,"page_events":history::MAX_EVENTS,"has_earlier":after.is_none().then_some(page.earlier),
        "thread":thread,"wake":*app.wake.lock(),"provider":profiles["provider"],
        "gmail":profiles["gmail"],"bytes":bytes,"fixture":app.fixture});
    // Move large arrays into the reply. json! on an existing Value tree
    // serializes every string and map into a second allocation.
    if let Some(previous) = lists_after {
        reply["projects_removed"] = Value::Array(history::removed(&db, "project", previous)?);
        reply["threads_removed"] = Value::Array(history::removed(&db, "thread", previous)?);
    }
    reply["projects"] = Value::Array(projects);
    reply["rewind"] = thread.map_or(Value::Null, |id| rewind::latest(app, id));
    reply["threads"] = Value::Array(threads);
    reply["runs"] = Value::Array(runs);
    reply["events"] = Value::Array(page.events);
    reply["kept"] = Value::Array(page.kept);
    reply["context_state"] = context;
    reply["subagents"] = Value::Array(subagents);
    reply["background_commands"] = Value::Array(background_commands);
    reply["followups"] = Value::Array(followups);
    reply["pending_pastes"] = Value::Array(pending_pastes);
    reply["questions"] = Value::Array(questions);
    reply["approvals"] = Value::Array(approvals);
    reply["artifacts"] = Value::Array(page.artifacts);
    reply["schedules"] = schedules;
    Ok(reply)
}
