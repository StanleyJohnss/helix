//! Deferred user messages live in the owning run's inbox until the next model
//! request is assembled. Receipt, withdrawal and intake use the service writer.
use crate::*;

/// A normal follow-up never needs the project lease. If completion won the
/// writer, prepare the same folder as an ordinary send outside the lock. The
/// final transaction checks the receipt, owner and latest run again.
pub async fn submit(
    app: &App,
    args: &Value,
    id: &str,
    commit: impl FnOnce(&Connection, Option<&folders::Prepared>) -> Result<Value>,
) -> Result<Value> {
    enum Admission<F> {
        Done(Value),
        Prepare(String, F),
    }
    let admission = app.transaction(|db| {
        if let Some(thread) = find(
            db,
            "SELECT thread FROM runs WHERE id=? AND status='completed'
             AND NOT EXISTS(SELECT 1 FROM receipts WHERE id=?)",
            params![args["run"].as_str(), id],
        )? {
            owner(db, args, true)?;
            return Ok(Admission::Prepare(thread, commit));
        }
        commit(db, None).map(Admission::Done)
    })?;
    match admission {
        Admission::Done(result) => Ok(result),
        Admission::Prepare(thread, commit) => {
            let folder = folders::for_command(app, "send", &json!({"thread":thread}), id).await?;
            app.transaction(|db| commit(db, folder.as_ref()))
        }
    }
}

fn owner(db: &Connection, args: &Value, allow_completed: bool) -> Result<Run> {
    let run = Run::get(db, required(args, "run")?)?;
    let current = if allow_completed && run.status == "completed" {
        find(
            db,
            "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
            [&run.thread],
        )?
        .as_ref()
            == Some(&run.id)
    } else {
        matches!(
            run.status.as_str(),
            "running" | "ready" | "waiting" | "paused"
        ) && (!run.scheduled || helix_calendar::current(db, &run.id, now())?)
    };
    ensure!(
        current
            && run.parent.is_none()
            && run.root_run == run.id
            && args
                .get("thread")
                .is_none_or(|thread| thread == &run.thread)
            && args["revision"].as_i64() == Some(run.revision)
            && args["account"] == run.account,
        "This task has changed or ended. Check the conversation."
    );
    Ok(run)
}

fn delivery(args: &Value) -> Result<&str> {
    match args.get("delivery") {
        None => Ok("next_safe"),
        Some(value) => value
            .as_str()
            .filter(|v| matches!(*v, "next_safe" | "after_turn"))
            .context("Choose next_safe or after_turn."),
    }
}

// Carry this marker across queued messages, so withdrawing the last one
// can restore a wait even if the first was already withdrawn.
fn wakes(db: &Connection, r: &Run) -> Result<bool> {
    Ok(r.status == "waiting"
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM suspended WHERE run=?1 AND prior='waiting')
             OR EXISTS(SELECT 1 FROM inbox WHERE run=?1 AND kind='followup'
                AND consumed=0 AND json_extract(payload,'$.woke'))",
            [&r.id],
            |row| row.get::<_, bool>(0),
        )?)
}

pub fn queue(
    app: &Service,
    db: &Connection,
    args: &Value,
    files: Result<Vec<uploads::Loaded>>,
    id: &str,
    prepared: Option<&folders::Prepared>,
) -> Result<Value> {
    let r = owner(db, args, true)?;
    let delivery = delivery(args)?;
    let text = uploads::text(args)?;
    let selected = documents::context::parse(args)?;
    if r.status == "completed" {
        let next = json!({"thread":r.thread, "account":r.account, "model":r.model,
            "mode":r.mode, "effort":r.effort, "speed":r.speed, "text":text, "context":selected,
            "files":args["files"]});
        let mut reply = commands::send(app, db, &next, files, false, prepared)?;
        ensure!(
            Run::get(db, required(&reply, "run")?)?.cwd == r.cwd,
            "The task folder changed. Check the conversation."
        );
        reply["id"] = json!(id);
        return Ok(reply);
    }
    let mut files = uploads::capture(&app.root, &r.cwd, files)?;
    let woke = delivery == "next_safe" && wakes(db, &r)?;
    let source = format!("followup:{id}");
    let mut message = json!({"id":id,"run":r.id,"revision":r.revision,"account":r.account,
        "text":text,"at":now(),"status":"queued","delivery":delivery,"woke":woke,
        "files":args["files"].as_array().map(Vec::as_slice).unwrap_or_default()});
    if !files.is_empty() {
        // Classify the captured bytes once. The original paths may already be stale.
        message["has_media"] = json!(files.iter().any(|file| file.media_type().is_some()));
    }
    with_context(&mut message, &selected);
    notify(db, &r.id, &source, "followup", &message)?;
    uploads::stage(db, &r.id, &source, &mut files)?;
    Ok(json!({"id": id}))
}

/// Use the same queue and acknowledgement protocol as a user follow-up.
/// Attribute the instruction to the lead in both the wire item and the timeline.
pub fn from_lead(
    db: &Connection,
    child: &Run,
    id: &str,
    text: &str,
    continued: bool,
) -> Result<()> {
    let parent = child.parent.as_deref().context("Expected a child agent")?;
    let message = json!({"id":id,"run":child.id,"revision":child.revision,"account":child.account,
        "text":format!("[Helix follow-up from the lead agent]\n{text}"), "parent":parent,
        "continued":continued, "at":now(),"status":"queued","delivery":"next_safe","files":[]});
    notify(
        db,
        &child.id,
        &format!("followup:{id}"),
        "followup",
        &message,
    )
}

/// A steer cannot carry native audio or video. Images can lose the warm
/// prefix on an automatic successor. Only dispatch attachments known to
/// render as text, so later messages cannot overtake media or older uploads.
pub fn next_steer(db: &Connection, run: &str) -> Result<Option<Value>> {
    let Some(raw) = find(
        db,
        "SELECT payload FROM inbox WHERE run=? AND kind='followup' AND consumed=0
         AND json_extract(payload,'$.delivery') IS NOT 'after_turn'
         AND json_extract(payload,'$.status')='queued' ORDER BY seq LIMIT 1",
        [run],
    )?
    else {
        return Ok(None);
    };
    let message: Value = serde_json::from_str(&raw)?;
    if message["files"].as_array().is_some_and(|f| !f.is_empty()) && message["has_media"] != false {
        return Ok(None);
    }
    Ok(Some(message))
}

pub fn pending_safe(db: &Connection, run: &str) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM inbox WHERE run=? AND kind='followup' AND consumed=0
         AND json_extract(payload,'$.delivery') IS NOT 'after_turn'
         AND json_extract(payload,'$.status')='queued'",
        )?
        .exists([run])?)
}

/// Persist the boundary so a service restart before intake cannot skip it.
pub fn release(db: &Connection, run: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE inbox SET payload=json_set(payload,'$.delivery','next_safe')
         WHERE run=? AND kind='followup' AND consumed=0 AND json_extract(payload,'$.delivery')='after_turn'",
        [run],
    )? > 0)
}

/// An implicit wait for outstanding work has no wait_for. A soft wake
/// alone is retractable and cannot release messages parked for later.
pub fn release_on_wake(db: &Connection, run: &str) -> Result<()> {
    if db.prepare_cached(
        "SELECT 1 FROM inbox WHERE run=?1 AND consumed=0 AND kind='followup'
         AND json_extract(payload,'$.delivery')='after_turn'
         AND EXISTS(SELECT 1 FROM inbox WHERE run=?1 AND consumed=0 AND kind!='followup')
         AND ((SELECT wait_for FROM runs WHERE id=?1) IS NOT NULL OR
              (SELECT json_extract(data,'$.phase') FROM events WHERE run=?1 AND kind='status'
               AND json_extract(data,'$.phase') IN ('waiting','resume','timer') ORDER BY id DESC LIMIT 1)='waiting')",
    )?.exists([run])? {
        release(db,run)?;
    }
    Ok(())
}

/// Keep the selections with a message so they survive a restart and can
/// return to the draft.
fn with_context(data: &mut Value, selected: &[Value]) {
    if !selected.is_empty() {
        data["context"] = json!(selected);
    }
}

fn selected(message: &Value) -> &[Value] {
    message["context"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub fn list(db: &Connection, thread: Option<&str>) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_insert(json_remove(i.payload,'$.woke','$.has_image','$.has_media'),'$.delivery','next_safe') FROM inbox i JOIN runs r ON r.id=i.run
         WHERE r.thread=? AND r.parent IS NULL AND i.kind='followup' AND i.consumed=0
         ORDER BY i.seq",
        [thread],
    )
}

// One terminal transition wins. Never infer permission from the message body.
fn settle(db: &Connection, run: &str, id: &str, status: &str) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE inbox SET consumed=1,payload=json_remove(json_set(payload,'$.status',?1),'$.files')
             WHERE run=?2 AND source=?3 AND kind='followup' AND consumed=0",
            params![status, run, format!("followup:{id}")],
        )? == 1,
        "This follow-up is no longer queued."
    );
    if status != "included" {
        uploads::discard(db, run, &format!("followup:{id}"))?;
    }
    Ok(())
}

fn editable(db: &Connection, args: &Value) -> Result<(Run, Value)> {
    let r = owner(db, args, false)?;
    let id = required(args, "id")?;
    let message = one(
        db,
        "SELECT payload FROM inbox WHERE run=? AND source=? AND kind='followup' AND consumed=0",
        params![r.id, format!("followup:{id}")],
    )
    .context("This follow-up is no longer queued.")?;
    ensure!(
        message["revision"] == r.revision && message["account"] == r.account,
        "This follow-up belongs to an earlier task."
    );
    ensure!(
        matches!(s(&message["status"]), "queued" | "steering"),
        "Astra already accepted this message."
    );
    Ok((r, message))
}

pub fn edit(db: &Connection, args: &Value) -> Result<Value> {
    let (r, mut message) = editable(db, args)?;
    let id = required(args, "id")?;
    ensure!(
        args.get("text").is_some() || args.get("delivery").is_some(),
        "Supply text or a delivery mode."
    );
    if let Some(text) = args.get("text") {
        ensure!(text.is_string(), "Supply the new text.");
        message["text"] = text.clone();
        uploads::text(&message)?;
    }
    let woke = message["woke"] == true;
    if args.get("delivery").is_some() {
        let mode = delivery(args)?;
        message["delivery"] = json!(mode);
        message["woke"] = json!(mode == "next_safe" && wakes(db, &r)?);
    }
    // An acknowledgement for an earlier version must lose this race.
    message["status"] = json!("queued");
    db.execute(
        "UPDATE inbox SET payload=? WHERE run=? AND source=?",
        params![message.to_string(), r.id, format!("followup:{id}")],
    )?;
    if message["woke"] == true {
        db.execute(
            "UPDATE runs SET status='ready' WHERE id=? AND status='waiting'",
            [&r.id],
        )?;
    } else if woke {
        restore_wait(db, &r)?;
    }
    Ok(json!({"id":id}))
}

pub fn retract(db: &Connection, args: &Value) -> Result<Value> {
    let (r, message) = editable(db, args)?;
    let id = required(args, "id")?;
    settle(db, &r.id, id, "retracted")?;
    if message["woke"] == true {
        restore_wait(db, &r)?;
    }
    let mut reply = json!({"id":id,"text":message["text"],"files":message["files"]});
    with_context(&mut reply, selected(&message));
    Ok(reply)
}

fn restore_wait(db: &Connection, r: &Run) -> Result<()> {
    if !pending(db, &r.id)? {
        // A timer with a specific wait condition may also have expired.
        let timer: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox WHERE run=? AND kind='timer' AND consumed=0)",
            [&r.id],
            |row| row.get(0),
        )?;
        if !timer {
            db.execute(
                "UPDATE runs SET status='waiting' WHERE id=? AND status IN ('ready','running')",
                [&r.id],
            )?;
            db.execute("UPDATE suspended SET prior='waiting' WHERE run=?", [&r.id])?;
        }
    }
    Ok(())
}

fn filenames(message: &Value) -> Vec<&str> {
    message["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| Path::new(s(v)).file_name().and_then(|name| name.to_str()))
        .collect()
}

fn undelivered(db: &Connection, run: &str, message: &Value, status: &str) -> Result<()> {
    let id = required(message, "id")?;
    let text = s(&message["text"]);
    let files = filenames(message);
    let mut description = text.to_owned();
    if !files.is_empty() {
        if !description.is_empty() {
            description.push('\n');
        }
        description.push_str(&files.join(", "));
    }
    settle(db, run, id, status)?;
    let reason = if status == "superseded" {
        "Follow-up not included. The task changed."
    } else {
        "Follow-up not included. The task ended."
    };
    let mut data = json!({"followup_id":id,"status":status,"text":text,"files":files,"paths":message["files"]});
    with_context(&mut data, selected(message));
    event_once(
        db,
        run,
        "error",
        &format!("{reason}\n\n{description}"),
        data,
        Some(&format!("followup:{id}")),
    )
}

pub fn close(db: &Connection, run: &str, status: &str) -> Result<()> {
    for message in rows(
        db,
        "SELECT payload FROM inbox WHERE run=? AND kind='followup' AND consumed=0 ORDER BY seq",
        [run],
    )? {
        undelivered(db, run, &message, status)?;
    }
    Ok(())
}

/// Called inside the transaction building the next private model request.
/// A request assembly failure rolls back both intake and the timeline event.
pub fn include(
    app: &Service,
    db: &Connection,
    r: &Run,
    row: &Value,
    intake: &mut uploads::Intake,
) -> Result<()> {
    let message = &row["data"];
    let id = required(message, "id")?;
    let source = format!("followup:{id}");
    ensure!(
        row["source"] == source && message["run"] == r.id,
        "Invalid follow-up owner."
    );
    if message["parent"].as_str() != r.parent.as_deref()
        || r.parent.as_deref().unwrap_or(&r.id) != r.root_run
        || message["revision"] != r.revision
        || message["account"] != r.account
        || (r.scheduled && !helix_calendar::current(db, &r.root_run, now())?)
    {
        return undelivered(db, &r.id, message, "superseded");
    }
    let text = s(&message["text"]);
    let (source_id, screens) =
        uploads::include(intake, app, db, r, &source, text, selected(message))?;
    settle(db, &r.id, id, "included")?;
    let files = filenames(message);
    // The event is stamped on delivery. The chat shows when the message was sent.
    let mut data = json!({"followup_id":id,"status":"included","source_id":source_id,"screens":screens,"files":files,"paths":message["files"],"sent_at":message["at"]});
    with_context(&mut data, selected(message));
    if let Some(parent) = &r.parent {
        data["parent"] = json!(parent);
        data["tool"] = json!("agent_message");
        data["continued"] = message["continued"].clone();
        return event_once(db, &r.id, "activity", text, data, Some(&source));
    }
    event_once(db, &r.id, "user", text, data, Some(&source))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn start() -> Result<(tempfile::TempDir, App, Run)> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let thread = commands::handle(&app, "thread.create", &json!({}), &uuid()).await?;
        let run = commands::handle(
            &app,
            "send",
            &json!({"thread":thread["id"],"text":"Review my report."}),
            &uuid(),
        )
        .await?;
        let r = app.transaction(|db| {
            let id = required(&run, "run")?;
            db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
            Run::get(db, id)
        })?;
        Ok((tmp, app, r))
    }

    fn args(r: &Run, text: &str) -> Value {
        json!({"run":r.id,"revision":r.revision,"account":r.account,"text":text})
    }

    fn request(app: &App, db: &Connection, r: &Run) -> Result<Value> {
        r.check(db)?;
        runtime::receive(app, db, r)?;
        inference::request(r, db, app)
    }

    #[tokio::test]
    async fn screenshot_and_later_text_wait_in_order_for_the_next_request() -> Result<()> {
        let (_tmp, app, r) = start().await?;
        let file = r.cwd.join("capture.dat");
        let png = b"\x89PNG\r\n\x1a\n";
        std::fs::write(&file, png)?;
        let mut message = args(&r, "Old caption");
        message["files"] = json!([file]);
        let id = uuid();
        commands::handle(&app, "followup.queue", &message, &id).await?;
        std::fs::remove_file(file)?;
        commands::handle(&app, "followup.queue", &args(&r, "Then compare."), &uuid()).await?;
        let mut edit = args(&r, "New caption");
        edit["id"] = json!(id);
        commands::handle(&app, "followup.edit", &edit, &uuid()).await?;
        app.transaction(|db| {
            assert!(next_steer(db, &r.id)?.is_none());
            assert!(pending_safe(db, &r.id)?);
            runtime::receive(&app, db, &r)?;
            runtime::receive(&app, db, &r)?;
            let replay = r.history(db, &app.root).replay_items()?;
            let [.., image, text] = &replay[..] else {
                bail!("Missing messages")
            };
            assert_eq!(image["content"][0]["text"], "New caption");
            assert_eq!(
                image["content"][2],
                helix_memory::media::part("image/png", png, "")?
            );
            assert_eq!(text["content"], "Then compare.");
            assert_eq!(replay.iter().filter(|item| *item == image).count(), 1);
            assert!(list(db, Some(&r.thread))?.is_empty());
            Ok(())
        })
    }

    #[tokio::test]
    async fn recordings_wait_for_a_request_with_the_right_tools() -> Result<()> {
        for (bytes, kind) in [
            (b"    ftypisom", "input_video_reference"),
            (b"RIFF    WAVE", "input_audio"),
        ] {
            let (_tmp, app, r) = start().await?;
            let file = r.cwd.join("clip.dat");
            std::fs::write(&file, bytes)?;
            let mut message = args(&r, "Inspect this.");
            message["files"] = json!([file]);
            commands::handle(&app, "followup.queue", &message, &uuid()).await?;
            std::fs::remove_file(file)?;
            commands::handle(&app, "followup.queue", &args(&r, "Then compare."), &uuid()).await?;
            app.transaction(|db| {
                assert!(next_steer(db, &r.id)?.is_none(), "{kind}");
                let body = request(&app, db, &r)?;
                let [.., recording, text] = body["input"].as_array().unwrap().as_slice() else {
                    bail!("Missing messages")
                };
                assert_eq!(recording["content"][2]["type"], kind);
                assert_eq!(text["content"], "Then compare.");
                if kind == "input_video_reference" {
                    assert!(
                        body["tools"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|t| t["type"] == "video_read")
                    );
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn completion_race_starts_one_turn_only_for_the_latest_root() -> Result<()> {
        let (_tmp, app, r) = start().await?;
        app.transaction(|db| {
            db.execute("UPDATE runs SET effort='high' WHERE id=?", [&r.id])?;
            finish(db, &r.id, "completed", None)
        })?;
        let mut message = args(&r, "Check the dates.");
        message["delivery"] = json!("after_turn");
        let mut stale = message.clone();
        stale["revision"] = json!(r.revision + 1);
        assert!(
            commands::handle(&app, "followup.queue", &stale, &uuid())
                .await
                .is_err()
        );
        let id = uuid();
        let sent = commands::handle(&app, "followup.queue", &message, &id).await?;
        assert_eq!(
            commands::handle(&app, "followup.queue", &message, &id).await?,
            sent
        );
        let next = Run::get(&app.db.lock(), required(&sent, "run")?)?;
        assert_eq!(next.thread, r.thread);
        assert_eq!(next.account, r.account);
        assert_eq!(next.model, r.model);
        assert_eq!(next.effort.as_deref(), Some("high"));
        assert_eq!(next.cwd, r.cwd);
        assert_eq!(next.status, "ready");
        for _ in 0..2 {
            assert!(
                commands::handle(&app, "followup.queue", &message, &uuid())
                    .await
                    .is_err()
            );
            app.transaction(|db| finish(db, &next.id, "completed", None))?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn acceptance_locks_edits_until_a_lost_stream_is_recovered() -> Result<()> {
        let (tmp, app, r) = start().await?;
        let file = r.cwd.join("report.txt");
        std::fs::write(&file, "Archived report")?;
        let mut message = args(&r, "Original draft");
        message["files"] = json!([file]);
        message["context"] = json!([{"path":file,"quote":"Keep the selection"}]);
        let reply = commands::handle(&app, "followup.queue", &message, &uuid()).await?;
        std::fs::remove_file(&file)?;
        let mut edit = args(&r, "Edited message");
        edit["id"] = reply["id"].clone();
        let transition = |state: &str| {
            app.transaction(|db| {
                db.execute(
                    "UPDATE inbox SET payload=json_set(payload,'$.status',?)
                     WHERE run=? AND kind='followup'",
                    params![state, r.id],
                )?;
                Ok(())
            })
        };
        transition("steering")?;
        commands::handle(&app, "followup.edit", &edit, &uuid()).await?;
        assert!(pending_safe(&app.db.lock(), &r.id)?);
        transition("accepted")?;
        assert!(!pending_safe(&app.db.lock(), &r.id)?);
        for cmd in ["followup.edit", "followup.retract"] {
            assert!(commands::handle(&app, cmd, &edit, &uuid()).await.is_err());
        }
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        app.transaction(|db| {
            assert!(pending_safe(db, &r.id)?);
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
            let input = request(&app, db, &r)?["input"].to_string();
            assert!(!input.contains("Original draft"));
            for item in ["Edited message", "Archived report", "Keep the selection"] {
                assert_eq!(input.matches(item).count(), 1, "{item}");
            }
            Ok(())
        })
    }
}
