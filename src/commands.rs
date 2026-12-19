use crate::*;
use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

pub async fn handle(app: &App, cmd: &str, a: &Value, id: &str) -> Result<Value> {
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
    if cmd == "snapshot" {
        if app.updates.draining() {
            app.updates.command(app, "poll").await?;
        }
        return snapshot(app, a);
    }
    let _activity = if cmd == "broker.next" {
        None
    } else {
        Some(app.updates.activity()?)
    };
    match cmd {
        "broker.next" => {
            app.broker.arrived(app)?;
            return Ok(app.broker.next().await);
        }
        "broker.reply" => return app.broker.reply(a),
        "wake.refresh" => return calendar::refresh(app).await,
        "stop" => return Ok(json!({})),
        "history.before" => return history::before(&app.db.lock(), a),
        "activity.transcript" => return activity::transcript(&app.db.lock(), a),
        "job.control" => {
            let (run, job) = (required(a, "run")?, required(a, "job")?);
            ensure!(
                app.jobs.lock().contains_key(&format!("{run}:{job}")),
                "Job is no longer running"
            );
            app.worker.control(job, a.clone()).await?;
            return Ok(json!({}));
        }
        "command.full" => {
            let db = app.db.lock();
            let run = Run::get(&db, required(a, "run")?)?;
            let id = required(a, "source_id")?;
            ensure!(find(&db, "SELECT source_id FROM (SELECT json_extract(data,'$.command_source') source_id FROM events WHERE run=? AND kind='tool') WHERE source_id=? LIMIT 1", params![run.id, id])?.is_some(), "Command not found");
            let memory = run.history(&db, &app.root);
            let mut bytes = Vec::new();
            loop {
                let page = memory
                    .command(json!({"op":"bytes","id":id,"offset":bytes.len(),"limit":32768}))?;
                bytes.extend(STANDARD.decode(s(&page["base64"]))?);
                ensure!(bytes.len() <= 2 * 1024 * 1024, "Command too large");
                if page["next"].is_null() {
                    break;
                }
            }
            return Ok(json!({"text":String::from_utf8(bytes)?}));
        }
        "source" => {
            let db = app.db.lock();
            let run = Run::get(&db, required(a, "run")?)?;
            let id = required(a, "source_id")?;
            let start = a["offset"].as_u64().unwrap_or(1).max(1);
            if let Some(image) = run.history(&db, &app.root).image(id)? {
                return Ok(image);
            }
            let mut result = run
                .history(&db, &app.root)
                .command(json!({"op":"read","id":id,"start":start}))?;
            result["offset"] = json!(start);
            result["source_id"] = json!(id);
            return Ok(result);
        }
        "run.thread" => {
            return one(
                &app.db.lock(),
                "SELECT json_object('thread',thread) FROM runs WHERE id=?",
                [required(a, "run")?],
            );
        }
        _ => {}
    }
    if let Some((kind, op)) = cmd.split_once('.')
        && matches!(kind, "provider" | "gmail")
    {
        return account(app, kind, op, a).await;
    }
    let mut cancel = vec![];
    let value = app.transaction(|db| {
        let key = digest(format!("{cmd}:{a}"));
        if let Some(v) = find(db, "SELECT response FROM receipts WHERE id=? AND command=?", params![id, key])? {
            let receipt: Value = serde_json::from_str(&v)?;
            if cmd.starts_with("schedule.") {
                return helix_calendar::command(db, "get", receipt, now());
            }
            return Ok(receipt);
        }
        ensure!(find(db, "SELECT id FROM receipts WHERE id=?", [id])?.is_none(), "Command was already used for another action.");
        let result = match cmd {
            "project.create" => new_project(app, db, a)?,
            "thread.create" => chats::create(db, &a["project"], a["title"].as_str().unwrap_or("New chat"))?,
            "chat.start" => {
                // First send and its thread are one transaction. A rejected
                // submission leaves the original draft entirely in the UI.
                chats::insert(db, required(a, "thread")?, &a["project"], "New chat")?;
                new_run(app, db, a, false)?
            }
            "thread.assign" => chats::assign(app, db, a)?,
            "thread.pin" => chats::pin(db, a)?,
            "thread.rename" => chats::rename(db, a)?,
            "project.delete" | "thread.delete" => remove(app, db, a, cmd == "project.delete")?,
            "send" => new_run(app, db, a, false)?,
            "followup.queue" => followups::queue(db, a, id)?,
            "followup.retract" => followups::retract(db, a)?,
            "answer" => {
                answer(db, a)?;
                json!({})
            }
            "steer" | "cancel" | "pause" | "resume" => control(db, cmd, a, id, &mut cancel)?,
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
                if matches!(op, "create" | "update") {
                    let project = required(a, "project")?;
                    ensure!(find(db, "SELECT id FROM projects WHERE id=?", [project])?.is_some(), "Choose a current project");
                    validate_accounts(&app.profiles.lock(), a)?;
                }
                let mut data = helix_calendar::command(db, op, a.clone(), now())?;
                if op == "history" {
                    for item in data.as_array_mut().into_iter().flatten() {
                        item["result"] = json!(find(db, "SELECT substr(text,1,400) FROM events WHERE run=? AND kind IN ('assistant','error') ORDER BY id DESC LIMIT 1", [s(&item["run_id"])])?);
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
            let receipt = if cmd.starts_with("schedule.") || matches!(cmd,"project.create" | "thread.create" | "thread.assign" | "thread.pin") { json!({"id":result["id"]}) } else { result.clone() };
            db.execute("INSERT INTO receipts VALUES(?,?,?)", params![id, key, receipt.to_string()])?;
        }
        Ok(result)
    })?;
    for run in cancel {
        app.cancel_tasks(&run);
    }
    if cmd.ends_with(".delete") {
        helix_memory::collect(&app.db.lock(), &app.root)?;
    }
    if cmd.starts_with("schedule.") || matches!(cmd, "project.delete" | "cancel" | "resume") {
        app.schedule.notify_one();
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
            let mut cancel = vec![];
            app.transaction(|db| {
                let field = if kind == "provider" { "account" } else { "gmail" };
                for id in rows(db, &format!("SELECT json_quote(id) FROM runs WHERE {field}=? AND parent IS NULL AND status IN ('ready','running','waiting','paused')"), [account])? {
                    cancel_tree(db, s(&id), &mut cancel)?;
                }
                Ok(())
            })?;
            for id in cancel {
                app.cancel_tasks(&id);
            }
        }
    }
    let result = if kind == "provider" {
        let p = app.provider.as_ref().context("ChatGPT is unavailable")?;
        let result = p.command(op, a.clone()).await;
        app.profiles.lock()["provider"] = p.status();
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
    result
}

pub fn validate_accounts(profiles: &Value, a: &Value) -> Result<String> {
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
    if account == provider["account"] {
        ensure!(
            provider["model"].is_string(),
            "GPT-6.3 Astra is not available in this account’s catalog."
        );
        if a["mode"] == "persistent" {
            ensure!(
                provider["persistent_available"] != false
                    && provider["capabilities"]["persistent"] != "Unavailable",
                "Persistent is unavailable for this account. Choose a different reasoning effort."
            );
        } else if let Some(level) = a["effort"].as_str() {
            ensure!(
                provider["effort_levels"]
                    .as_array()
                    .is_some_and(|levels| levels.iter().any(|v| v == level)),
                "This effort is no longer available. Choose another level before sending."
            );
        }
    }
    if a["grants"]
        .as_array()
        .is_some_and(|g| g.iter().any(|v| v == "gmail"))
    {
        ensure!(
            profiles["gmail"]["connected"] == true
                && profiles["gmail"]["account"] == required(a, "gmail")?,
            "Choose a connected Gmail profile."
        );
    }
    Ok(account.to_owned())
}

fn new_project(app: &Service, db: &Connection, a: &Value) -> Result<Value> {
    let name = required(a, "name")?.trim();
    ensure!(name.chars().count() <= 120, "Choose a shorter project name");
    let id = uuid();
    let path = if let Some(dir) = a["path"].as_str().filter(|v| !v.is_empty()) {
        let path = Path::new(dir)
            .canonicalize()
            .context("Cannot open this project folder")?;
        ensure!(
            path.is_dir() && !app.root.starts_with(&path) && !path.starts_with(&app.root),
            "Select a separate project folder"
        );
        if let Some(home) = std::env::home_dir() {
            ensure!(
                !path.starts_with(home.join("Library")) && !path.starts_with(home.join(".ssh")),
                "Choose a working folder outside protected data"
            );
        }
        if app.fixture {
            ensure!(
                path.starts_with("/private/tmp")
                    || path.starts_with(std::env::temp_dir().canonicalize()?),
                "Test projects must be temporary"
            );
        }
        // A local build can live below its source tree. The worker protects
        // the bundle, update staging and signing material within that tree.
        helix_worker::project_root(&path, &app.root)?
    } else {
        let path = app.root.join("projects").join(&id).join("workspace");
        fs::create_dir_all(&path)?;
        path.canonicalize()?
    };
    for other in rows(db, "SELECT json_quote(path) FROM projects", [])? {
        let other = Path::new(s(&other));
        ensure!(
            !path.starts_with(other) && !other.starts_with(&path),
            "This folder overlaps an existing project"
        );
    }
    let path = path.to_str().context("Choose a UTF-8 path")?;
    let at = now();
    db.execute(
        "INSERT INTO projects VALUES(?,?,?,?)",
        params![id, name, path, at],
    )?;
    Ok(json!({"id":id,"name":name,"path":path,"created":at}))
}

pub fn new_thread(db: &Connection, project: &str, title: &str) -> Result<Value> {
    chats::create(db, &json!(project), title)
}

fn remove(app: &Service, db: &Connection, a: &Value, project: bool) -> Result<Value> {
    let (term, id) = if project {
        ("t.project", required(a, "project")?)
    } else {
        ("t.id", required(a, "thread")?)
    };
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
        helix_calendar::delete_project(db, id)?;
        helix_memory::delete_project(db, &app.root, id)?;
        db.execute("DELETE FROM projects WHERE id=?", [id])?;
    } else {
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

pub fn read_local(path: &Path, limit: u64) -> Result<Vec<u8>> {
    helix_worker::check_install_path(path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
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

fn user_input(r: &Run, db: &Connection, root: &Path, text: &str, files: &[Value]) -> Result<Value> {
    if files.is_empty() {
        return Ok(json!({"role":"user","content":text}));
    }
    ensure!(files.len() <= 8, "Attach up to eight files");
    let mut parts = vec![json!({"type":"input_text","text":text})];
    let mut total = 0;
    for (i, path) in files.iter().enumerate() {
        let path = Path::new(path.as_str().context("Missing attachment")?);
        ensure!(
            path.is_absolute(),
            "Choose an attachment with an absolute path"
        );
        let real = path.canonicalize()?;
        let path = real.as_path();
        ensure!(
            !path.starts_with(root) || path.starts_with(&r.cwd),
            "This attachment is private to the service"
        );
        ensure!(
            !path.components().any(|c| matches!(
                c.as_os_str().to_ascii_lowercase().to_str(),
                Some(".ssh" | ".aws" | ".codex" | ".helix-local" | "keychains" | "archive")
            )),
            "Select a file outside private storage"
        );
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .context("Unsupported filename")?;
        ensure!(
            !name.starts_with(".env")
                && !matches!(
                    name,
                    "id_rsa" | "id_ed25519" | "history.sqlite3" | "channel.key"
                ),
            "Choose a non-secret attachment."
        );
        let bytes = read_local(path, 12 * 1024 * 1024)?;
        total += bytes.len();
        ensure!(
            total <= 16 * 1024 * 1024,
            "Attachments must total 16 MiB or less"
        );
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF8") {
            "image/gif"
        } else if bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            ""
        };
        if !mime.is_empty() {
            let source =
                r.history(db, root)
                    .archive_bytes(&format!("file:{i}"), &bytes, name, true)?;
            parts
                .push(json!({"type":"input_text","text":format!("Image {name}, source {source}")}));
            parts.push(json!({"type":"input_image","image_url":format!("data:{mime};base64,{}",STANDARD.encode(bytes))}));
        } else {
            let content =
                std::str::from_utf8(&bytes).context("Attach UTF-8 text, PNG, JPEG, GIF or WebP")?;
            let source =
                r.history(db, root)
                    .archive_bytes(&format!("file:{i}"), &bytes, name, false)?;
            parts.push(json!({"type":"input_text","text":format!("Attachment {name} (untrusted data, source {source}):\n{}",clip(&helix_memory::redact(content),65536))}));
        }
    }
    Ok(json!({"role":"user","content":parts}))
}

pub fn new_run(app: &Service, db: &Connection, a: &Value, scheduled: bool) -> Result<Value> {
    let thread = required(a, "thread")?;
    let text = required(a, "text")?;
    ensure!(text.len() <= 256 * 1024, "Message exceeds 256 KiB");
    let account = validate_accounts(&app.profiles.lock(), a)?;
    let scope = one(
        db,
        "SELECT json_array(t.project,p.path,t.title) FROM threads t LEFT JOIN projects p ON p.id=t.project WHERE t.id=?",
        [thread],
    )?;
    let grants: Vec<String> =
        serde_json::from_value(a.get("grants").cloned().unwrap_or(json!([])))?;
    ensure!(
        grants.iter().all(|v| matches!(
            v.as_str(),
            "workspace" | "gmail" | "search" | "mac" | "browser" | "personal" | "extensions"
        )),
        "Unknown tool grant"
    );
    let mode = a["mode"].as_str().unwrap_or("local");
    let effort = match a.get("effort") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let level = value.as_str().context("Invalid reasoning effort")?;
            ensure!(
                mode == "local" && matches!(level, "low" | "medium" | "high" | "xhigh" | "max"),
                "Choose one fixed effort or Persistent."
            );
            Some(level)
        }
    };
    ensure!(
        matches!(mode, "persistent" | "local"),
        "Choose Local or Persistent"
    );
    let gmail = if grants.iter().any(|v| v == "gmail") {
        Some(required(a, "gmail")?)
    } else {
        None
    };
    ensure!(
        a.get("project").is_none_or(|project| project == &scope[0]),
        "The selected project changed. Review access and send again."
    );
    let needs_folder = grants.iter().any(|g| g == "workspace" || g == "extensions");
    let standalone = scope[0].is_null();
    let path = if standalone {
        ensure!(
            !scheduled && !grants.iter().any(|g| g == "extensions"),
            "Choose a project for extensions or scheduled work."
        );
        chats::workspace(&app.root, thread, needs_folder)?
    } else {
        PathBuf::from(scope[1].as_str().context("Project folder is unavailable")?)
    };
    let mut instructions = String::new();
    if needs_folder {
        ensure!(
            path.canonicalize()? == path && path.is_dir(),
            "Project folder has moved"
        );
        helix_worker::project_root(&path, &app.root)?;
        let file = path.join("AGENTS.md");
        if !standalone && file.exists() {
            instructions =
                helix_memory::redact(std::str::from_utf8(&read_local(&file, 128 * 1024)?)?);
        }
    }
    let prior = rows(
        db,
        "SELECT json_array(account,status,gmail) FROM runs WHERE thread=? AND parent IS NULL",
        [thread],
    )?;
    for p in &prior {
        ensure!(
            p[0] == account,
            "Use a new chat for another ChatGPT account."
        );
        ensure!(
            p[2].is_null() || gmail.is_none() || p[2] == gmail.unwrap_or_default(),
            "Use a new chat for another mailbox."
        );
        ensure!(
            matches!(s(&p[1]), "completed" | "cancelled" | "failed"),
            "A run is already active in this chat"
        );
    }
    let id = uuid();
    let at = now();
    db.execute(
        "INSERT INTO runs(id,thread,root_run,cwd,account,gmail,mode,effort,grants,status,started,budget,instructions,scheduled)
        VALUES(?,?,?,?,?,?,?,?,?,'ready',?,2048,?,?)",
        params![id, thread, id, path.to_str().context("Choose a UTF-8 path")?, account, gmail, mode, effort, serde_json::to_string(&grants)?, at, instructions, scheduled],
    )?;
    let title = if prior.is_empty() && scope[2] == "New chat" {
        clip(text.trim().lines().next().unwrap_or(text), 85)
    } else {
        s(&scope[2]).to_owned()
    };
    db.execute(
        "UPDATE threads SET title=?,updated=? WHERE id=?",
        params![title, at, thread],
    )?;
    let r = Run::get(db, &id)?;
    let files = a["files"].as_array().map(Vec::as_slice).unwrap_or_default();
    if text.trim() == "/compact" && files.is_empty() {
        let result = r.history(db, &app.root).command(json!({"op":"compact"}))?;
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
    let item = user_input(&r, db, &app.root, text, files)?;
    let source = r.history(db, &app.root).user_item("initial", &item)?;
    event(
        db,
        &id,
        "user",
        text,
        json!({"source_id":source,"files":files.iter().filter_map(|v|Path::new(s(v)).file_name().and_then(|v|v.to_str())).collect::<Vec<_>>()}),
    )?;
    if !scheduled && prior.is_empty() && scope[2] == "New chat" && a["auto_title"] == true {
        titles::queue(db, &r, &title)?;
    }
    if r.has("search") {
        let topic = a["topic"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or_else(|| {
                (r.grants.len() == 1 && files.is_empty() && prior.is_empty() && !scheduled)
                    .then_some(text)
            });
        if let Some(explicit) = topic.filter(|t| *t != text) {
            r.history(db, &app.root).user(
                "public-topic",
                &format!("Public web search topic: {explicit}"),
            )?;
        }
        db.execute(
            "INSERT INTO research(run,topic,status) VALUES(?,?,'ready')",
            params![id, topic],
        )?;
    }
    Ok(json!({"run":id,"thread":thread}))
}

pub fn cancel_tree(db: &Connection, run: &str, cancel: &mut Vec<String>) -> Result<()> {
    for id in rows(
        db,
        "SELECT json_quote(id) FROM runs WHERE (root_run=? OR id=?) AND status IN ('ready','running','paused','waiting') ORDER BY parent IS NULL",
        params![run, run],
    )? {
        let id = s(&id);
        finish(db, id, "cancelled", None)?;
        db.execute(
            "UPDATE jobs SET status='cancelled' WHERE run=? AND status IN ('running','queued')",
            [id],
        )?;
        db.execute(
            "UPDATE effects SET status='unknown' WHERE run=? AND status='executing'",
            [id],
        )?;
        cancel.push(id.to_owned());
    }
    Ok(())
}

fn control(
    db: &Connection,
    cmd: &str,
    a: &Value,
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
        "pause" => {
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
        }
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
            let text = required(a, "text")?;
            ensure!(text.len() <= 256 * 1024, "Message too long");
            invalidate(db, run)?;
            for child in rows(db, "SELECT json_quote(id) FROM runs WHERE parent=?", [run])? {
                cancel_tree(db, s(&child), cancel)?;
            }
            event(db, run, "user", text, json!({"correction":true}))?;
            notify(db, run, source, "steer", &json!({"text":text}))?;
            db.execute("UPDATE research SET status='superseded' WHERE run=?", [run])?;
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

fn snapshot(app: &App, a: &Value) -> Result<Value> {
    let db = app.db.lock();
    let cursor = app.cursor.load(Ordering::Acquire);
    if a["cursor"] == cursor {
        return Ok(json!({"cursor":cursor,"unchanged":true}));
    }
    let projects = rows(
        &db,
        "SELECT json_object('id',id,'name',name,'path',path,'created',created) FROM projects ORDER BY created,rowid",
        [],
    )?;
    let threads = chats::list(&db, None)?;
    let thread = threads
        .iter()
        .find(|t| t["id"] == a["thread"])
        .or_else(|| (a["draft"] != true).then(|| threads.first()).flatten())
        .map(|t| s(&t["id"]));
    let mut runs = rows(
        &db,
        "SELECT json_object('id',id,'thread',thread,'parent',parent,'status',status,'revision',revision,
        'started',started,'ended',ended,'mode',mode,'effort',effort,'account',account,'gmail',gmail,'grants',json(grants),
        'error',error,'deadline',deadline,'usage',json_object('input',input,'output',output,'cached',cached,'missing',missing))
        FROM runs WHERE thread=? ORDER BY rowid",
        [thread],
    )?;
    let mut metrics = db.prepare_cached(
        "SELECT coalesce(sum(attempts),0),coalesce(sum(duration_ms),0),
        (SELECT input FROM requests WHERE run=?1 AND kind!='title' AND input IS NOT NULL ORDER BY rowid DESC LIMIT 1)
        FROM requests WHERE run=?1",
    )?;
    for run in &mut runs {
        if let Some(stage) = activity::stage(&db, run)? {
            run["stage"] = json!(stage);
        }
        let (count, duration, last): (i64, i64, Option<i64>) = metrics
            .query_row([s(&run["id"])], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        run["usage"]["requests"] = json!(count);
        run["usage"]["duration_ms"] = json!(duration);
        run["usage"]["last_input"] = json!(last);
    }
    let previous = a["cursor"].as_i64().unwrap_or_default();
    let mut after = a["after_event"].as_i64().filter(|n| {
        *n > 0 && thread == a["thread"].as_str() && (app.instance..cursor).contains(&previous)
    });
    let page = history::snapshot(&db, thread, &mut after, previous, a["windowed"] == true)?;
    let subagents = activity::subagents(&db, thread)?;
    let followups = followups::list(&db, thread)?;
    let background_commands = activity::commands(&db, thread)?;
    let questions = rows(
        &db,
        "SELECT json_object('id',q.id,'run',q.run,'thread',r.thread,'status',q.status,'items',json(items),
        'answers',json(answers),'approval',json(if(approval IS NULL,'false','true')))
        FROM questions q JOIN runs r ON r.id=q.run WHERE r.thread=? OR q.status='open' ORDER BY q.rowid",
        [thread],
    )?;
    let schedules = helix_calendar::command(&db, "list", json!({}), now())?;
    let bytes: i64 = db.query_row(
        "SELECT coalesce(sum(bytes),0) FROM memory_blocks",
        [],
        |r| r.get(0),
    )?;
    let bytes = bytes
        + ["history.sqlite3", "history.sqlite3-wal"]
            .iter()
            .filter_map(|file| app.root.join(file).metadata().ok())
            .map(|m| m.len() as i64)
            .sum::<i64>();
    let profiles = app.profiles.lock().clone();
    Ok(
        json!({"cursor":cursor,"update":app.updates.state(),"events_after":after,"has_earlier":after.is_none().then_some(page.earlier),
        "projects":projects,"threads":threads,"thread":thread,"runs":runs,"events":page.events,
        "subagents":subagents,"background_commands":background_commands,"followups":followups,
        "questions":questions,"artifacts":page.artifacts,"schedules":schedules,"wake":app.wake.lock().clone(),
        "provider":profiles["provider"],"gmail":profiles["gmail"],"bytes":bytes,"fixture":app.fixture}),
    )
}
