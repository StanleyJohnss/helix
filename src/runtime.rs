use crate::*;

pub async fn dispatch(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    loop {
        if app.shutdown.is_cancelled() {
            break;
        }
        if let Err(e) = claim(&app) {
            eprintln!("Unable to schedule work: {}", e);
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = app.dispatch.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(30)) => {},
        }
    }
}

fn claim(app: &App) -> Result<()> {
    let ready = app.transaction(|db| {
        let mut selected = vec![];
        if app.updates.draining() {
            return Ok(selected);
        }
        for run in rows(
            db,
            "SELECT json_quote(id) FROM runs WHERE status='ready' ORDER BY started,rowid",
            [],
        )? {
            let id = s(&run);
            if app.active.lock().contains_key(id) {
                continue;
            }
            db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
            selected.push(id.to_owned());
            if selected.len() == 32 {
                break;
            }
        }
        Ok(selected)
    })?;
    for id in ready {
        let token = app.shutdown.child_token();
        app.active.lock().insert(id.clone(), token.clone());
        let app = app.clone();
        tokio::spawn(async move {
            let result = drive(&app, &id, &token).await;
            if let Err(error) = result
                && !token.is_cancelled()
            {
                let message = clip(&error.to_string(), 2048);
                let _ = app.transaction(|db| {
                    let run = Run::get(db, &id)?;
                    if run.status == "running" {
                        finish(db, &id, "failed", Some(&message))?;
                        let mut cancel = vec![];
                        commands::cancel_tree(db, &id, &mut cancel)?;
                        for child in cancel {
                            app.cancel_tasks(&child);
                        }
                    }
                    Ok(())
                });
            }
            app.active.lock().remove(&id);
            if find(&app.db.lock(), "SELECT status FROM runs WHERE id=?", [&id])
                .ok()
                .flatten()
                .is_some_and(|v| matches!(v.as_str(), "failed" | "completed" | "cancelled"))
            {
                app.cancel_tasks(&id);
            }
            app.dispatch.notify_one();
            app.schedule.notify_one();
        });
    }
    Ok(())
}

pub(super) fn receive(app: &Service, db: &Connection, r: &Run) -> Result<()> {
    let history = r.history(db, &app.root);
    let incoming = rows(
        db,
        "SELECT json_object('id',seq,'kind',kind,'source',source,'data',json(payload)) FROM inbox WHERE run=? AND NOT consumed ORDER BY seq",
        [&r.id],
    )?;
    let wake = if incoming.is_empty() {
        None
    } else {
        pending_signal(db, &r.id)?
    };
    for row in incoming {
        let key = format!("signal:{}", s(&row["source"]));
        match s(&row["kind"]) {
            "followup" => {
                followups::include(app, db, r, &row)?;
                continue;
            }
            "answer" | "approval" => {
                history.user(&key, &format!("Answer to Ask: {}", row["data"]))?;
            }
            "steer" => {
                history.user(&key, required(&row["data"], "text")?)?;
            }
            _ => {
                history.signal(&key, &row)?;
            }
        }
        db.execute(
            "UPDATE inbox SET consumed=1 WHERE seq=?",
            [row["id"].as_i64()],
        )?;
    }
    if let Some(signal) = wake {
        waits::resume(db, &r.id, &signal)?;
    }
    db.execute(
        "UPDATE runs SET wait_for=NULL,wake_at=NULL WHERE id=?",
        [&r.id],
    )?;
    Ok(())
}

async fn drive(app: &App, id: &str, cancel: &CancellationToken) -> Result<()> {
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let r = Run::get(&app.db.lock(), id)?;
        if r.status != "running" {
            return Ok(());
        }
        if app.updates.draining() {
            // No in-flight call here. A queued turn retains its original call IDs across the swap.
            app.transaction(|db| {
                db.execute(
                    "UPDATE runs SET status='ready' WHERE id=? AND status='running'",
                    [id],
                )?;
                Ok(())
            })?;
            return Ok(());
        }
        let turn = find(&app.db.lock(), "SELECT id FROM turns WHERE run=?", [id])?;
        if let Some(turn) = turn {
            if !execute_turn(app, &r, &turn, cancel).await? {
                return Ok(());
            }
            continue;
        }
        if r.deadline.is_some_and(|t| t <= now()) {
            bail!(
                "The native Persistent deadline has expired. Start a new run with your preferred mode."
            );
        }
        ensure!(
            r.turns < r.budget,
            "The run reached its request budget. Review the activity before continuing."
        );
        let request = app.transaction(|db| {
            r.check(db)?;
            receive(app, db, &r)?;
            inference::request(&r, db, app)
        })?;
        let turn = uuid();
        let response = inference::respond(app, &r, &turn, request, cancel, false).await?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        app.transaction(|db| {
            let state = Run::get(db, &r.id)?;
            if state.revision != r.revision || !matches!(state.status.as_str(), "running" | "paused") {
                return Ok(());
            }
            let output = response["output"].as_array().context("Provider response has no output")?;
            ensure!(output.len() <= 1024 && !output.is_empty(), "No usable output from ChatGPT");
            inference::record(db, &r, &turn, &response, false)?;
            db.execute("INSERT INTO turns VALUES(?,?,?,?)", params![turn, id, r.revision, response["output"].to_string()])?;
            db.execute("UPDATE runs SET turns=turns+1 WHERE id=?", [id])?;
            for item in output.iter().filter(|v| v["type"] == "function_call") {
                let name = required(item, "name")?;
                let call = required(item, "call_id")?;
                let args = required(item, "arguments")?;
                ensure!(item["namespace"].is_null() || item["namespace"] == "helix", "Unrecognized tool namespace");
                db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES(?,?,?,?,?,?,?,'pending')", params![uuid(), id, turn, call, name, args, r.revision])?;
            }
            Ok(())
        })?;
        titles::after_response(app, &r, &response);
    }
}

// A complete output + all its results is the smallest replayable unit of model history.
// The intent is durable before a tool starts. An uncertain operation is never replayed.
async fn execute_turn(app: &App, r: &Run, turn: &str, cancel: &CancellationToken) -> Result<bool> {
    let calls = rows(
        &app.db.lock(),
        "SELECT json_array(id,name,args,revision) FROM calls WHERE turn=? AND status='pending' ORDER BY rowid",
        [turn],
    )?;
    for call in calls {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        let (id, name, args) = (s(&call[0]), s(&call[1]), s(&call[2]));
        let parsed: Value = serde_json::from_str(args).unwrap_or(Value::Null);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let active = app.transaction(|db| {
            r.check(db)?;
            if call[3] != r.revision {
                db.execute(
                    "UPDATE calls SET status='skipped',result=? WHERE id=?",
                    params![
                        json!({"error":"Superseded by a user correction"}).to_string(),
                        id
                    ],
                )?;
                return Ok(false);
            }
            db.execute(
                "UPDATE calls SET status='executing',started=? WHERE id=?",
                params![now_ms, id],
            )?;
            let command = parsed["command"]
                .as_str()
                .or(parsed["script"].as_str())
                .or(parsed["patch"].as_str())
                .map(str::to_owned);
            let command_ref = if let Some(text) = command.as_ref().filter(|text| text.len() > 16384)
            {
                Some(r.history(db, &app.root).archive_bytes(
                    &format!("command:{id}"),
                    text.as_bytes(),
                    "Command",
                    false,
                )?)
            } else {
                None
            };
            let summary = command.as_deref().map(|v| clip(v, 16384));
            event(
                db,
                &r.id,
                "tool",
                tools::title(name, &parsed),
                json!({"tool":name,"command":summary,"command_source":command_ref,"operation_id":id,
                    "op":parsed["op"],"activity":activity(name,&parsed),"status":"running"}),
            )?;
            Ok(true)
        })?;
        if !active {
            continue;
        }
        // Help returns built-in documentation. Keep just the recognized topic
        // and the displayed text when transient call payloads are cleared.
        let topic = (name == "help").then(|| match s(&parsed["name"]) {
            topic @ ("workspace" | "memory" | "gmail" | "schedule" | "artifact" | "screen"
            | "extensions" | "agent" | "wait") => topic.to_owned(),
            _ => "tools".to_owned(),
        });
        let result = tools::execute(app, r, id, name, parsed, cancel).await;
        let data = match result {
            Ok(value) => value,
            Err(e) => {
                json!({"error":clip(&e.to_string(),2048),"operation_id":id})
            }
        };
        app.transaction(|db| {
            let status = if data.get("error").is_some() {
                "error"
            } else {
                "done"
            };
            db.execute(
                "UPDATE calls SET status=?,result=? WHERE id=?",
                params![status, data.to_string(), id],
            )?;
            let preview = if (topic.is_some() || name == "extensions") && status == "done" {
                Some(clip(&serde_json::to_string_pretty(&data)?, 16384))
            } else {
                data["preview"]
                    .as_str()
                    .or(data["error"].as_str())
                    .map(|v| clip(v, 16384))
            };
            let label = if status == "error" {
                "Tool error"
            } else if data["ok"] == false {
                "Command failed"
            } else {
                "Result"
            };
            let outcome = if cancel.is_cancelled() || data["stop_reason"] == "cancelled" {
                "cancelled"
            } else if status == "error" || data["ok"] == false {
                "failed"
            } else if data["status"] == "queued" {
                "running"
            } else {
                "success"
            };
            let mut receipt = json!({
                "tool":name, "status":outcome, "error":data["error"],
                "duration_ms":(chrono::Utc::now().timestamp_millis()-now_ms).max(0),
                "source_id":data["source_id"], "job":data["job"], "operation_id":id,
                "output":preview, "exit_code":data["exit_code"]
            });
            if let Some(topic) = topic {
                receipt["topic"] = json!(topic);
            }
            event(db, &r.id, "result", label, receipt)?;
            Ok(())
        })?;
    }
    if cancel.is_cancelled() {
        return Ok(false);
    }
    app.transaction(|db| {
        r.check(db)?;
        let output = one(db, "SELECT output FROM turns WHERE id=?", [turn])?;
        let mut results = vec![];
        let mut wait_note = None;
        for row in rows(db, "SELECT json_array(call_id,json(result),name) FROM calls WHERE turn=? ORDER BY rowid", [turn])? {
            let result = &row[1];
            ensure!(!result.is_null(), "Missing tool result");
            if row[2] == "wait" && result["waiting_for"].is_string() {
                wait_note = result["wait_note"].as_str().map(str::to_owned);
            }
            let output = if result["image_base64"].is_string() {
                let mut meta = result.clone();
                let image = meta.as_object_mut().unwrap().remove("image_base64").unwrap();
                json!([{"type":"input_text","text":meta.to_string()},
                    {"type":"input_image","image_url":format!("data:{};base64,{}",s(&meta["mime_type"]),s(&image))}])
            } else {
                json!(result.to_string())
            };
            results.push(json!({"type":"function_call_output","call_id":row[0],"output":output}));
        }
        r.history(db, &app.root).exchange(turn, output.as_array().context("Invalid output")?, &results)?;
        db.execute("DELETE FROM turns WHERE id=?", [turn])?;
        // The versioned archive now owns the payload. Keep only call identity and outcome.
        db.execute("UPDATE calls SET result=NULL,args='{}' WHERE turn=?", [turn])?;
        let waiting = find(db, "SELECT wait_for FROM runs WHERE id=? AND wait_for IS NOT NULL", [&r.id])?.is_some();
        if !waiting && !results.is_empty() {
            return Ok(true);
        }
        if pending(db, &r.id)? {
            return Ok(true);
        }
        if waiting || waits::outstanding(db, r, "any")? {
            waits::enter(db, &r.id, wait_note.as_deref())?;
        } else {
            finish(db, &r.id, "completed", None)?;
        }
        Ok(false)
    })
}

// This label is presentation metadata only.
// Avoid assigning a single file operation to a pipeline or a shell program.
fn activity(tool: &str, args: &Value) -> &'static str {
    if tool != "workspace" {
        return "";
    }
    match s(&args["op"]) {
        "image" => "image",
        "patch" => "edit",
        "wait_file" => "wait",
        "bash" => {
            let command = s(&args["command"]);
            if command.contains(['|', ';', '<', '>', '&', '\n', '\r', '\x60', '$', '(', ')']) {
                return "command";
            }
            let mut words = command.split_ascii_whitespace();
            let Some(program) = words
                .next()
                .and_then(|p| Path::new(p).file_name())
                .and_then(|n| n.to_str())
            else {
                return "command";
            };
            match program {
                "cat" | "head" | "tail" if words.any(|w| !w.starts_with('-')) => "read",
                "rg" | "grep" | "egrep" | "fgrep" | "find" | "fd" => "search",
                _ => "command",
            }
        }
        _ => "command",
    }
}
