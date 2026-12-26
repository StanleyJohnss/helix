//! Deferred user messages live in the owning run's inbox until the next model
//! request is assembled. Receipt, withdrawal and intake use the service writer.
use crate::*;

fn owner(db: &Connection, args: &Value) -> Result<Run> {
    let run = Run::get(db, required(args, "run")?)?;
    ensure!(
        run.parent.is_none()
            && run.root_run == run.id
            && args["revision"].as_i64() == Some(run.revision)
            && args["account"] == run.account
            && matches!(
                run.status.as_str(),
                "running" | "ready" | "waiting" | "paused"
            )
            && (!run.scheduled || helix_calendar::current(db, &run.id, now())?),
        "This task has changed or ended. Check the conversation."
    );
    Ok(run)
}

pub fn queue(
    app: &Service,
    db: &Connection,
    args: &Value,
    files: Result<Vec<uploads::Loaded>>,
    id: &str,
) -> Result<Value> {
    let r = owner(db, args)?;
    let text = uploads::text(args)?;
    let selected = documents::context::parse(args)?;
    let mut files = uploads::capture(&app.root, &r.cwd, files)?;
    // Carry this marker across several queued messages, so withdrawing the
    // last one can restore a wait even if the first was already withdrawn.
    let woke = r.status == "waiting"
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM suspended WHERE run=?1 AND prior='waiting')
             OR EXISTS(SELECT 1 FROM inbox WHERE run=?1 AND kind='followup'
                AND consumed=0 AND json_extract(payload,'$.woke'))",
            [&r.id],
            |row| row.get::<_, bool>(0),
        )?;
    let source = format!("followup:{id}");
    let mut message = json!({"id":id,"run":r.id,"revision":r.revision,"account":r.account,
        "text":text,"at":now(),"status":"queued","woke":woke,
        "files":args["files"].as_array().map(Vec::as_slice).unwrap_or_default()});
    with_context(&mut message, &selected);
    notify(db, &r.id, &source, "followup", &message)?;
    uploads::stage(db, &r.id, &source, &mut files)?;
    Ok(json!({"id": id}))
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
        "SELECT json_remove(i.payload,'$.woke') FROM inbox i JOIN runs r ON r.id=i.run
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

pub fn retract(db: &Connection, args: &Value) -> Result<Value> {
    let r = owner(db, args)?;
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
    settle(db, &r.id, id, "retracted")?;
    if message["woke"] == true && !pending(db, &r.id)? {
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
    let mut reply = json!({"id":id});
    with_context(&mut reply, selected(&message));
    Ok(reply)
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
    if r.parent.is_some()
        || r.id != r.root_run
        || message["revision"] != r.revision
        || message["account"] != r.account
        || (r.scheduled && !helix_calendar::current(db, &r.id, now())?)
    {
        return undelivered(db, &r.id, message, "superseded");
    }
    let text = s(&message["text"]);
    let source_id = uploads::include(intake, app, db, r, &source, text, selected(message))?;
    settle(db, &r.id, id, "included")?;
    let files = filenames(message);
    // The event is stamped on delivery. The chat shows when the message was sent.
    let mut data = json!({"followup_id":id,"status":"included","source_id":source_id,"files":files,"paths":message["files"],"sent_at":message["at"]});
    with_context(&mut data, selected(message));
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
    async fn next_request_takes_a_followup_once_without_interrupting_the_current_work() -> Result<()>
    {
        let (tmp, app, r) = start().await?;
        let child = uuid();
        let token = CancellationToken::new();
        tools::execute(
            &app,
            &r,
            &child,
            "agent",
            json!({"task":"Check a source"}),
            &token,
        )
        .await?;
        app.active.lock().insert(r.id.clone(), token.clone());
        let mut message = args(&r, "  Сверь даты.\n\tNo mail, please.  ");
        let id = uuid();
        commands::handle(&app, "followup.queue", &message, &id).await?;
        commands::handle(&app, "followup.queue", &message, &id).await?;
        assert!(!token.is_cancelled());
        let mut wrong = message.clone();
        wrong["run"] = json!(child);
        assert!(
            commands::handle(&app, "followup.queue", &wrong, &uuid())
                .await
                .is_err()
        );
        app.transaction(|db| {
            assert_eq!(Run::get(db, &r.id)?.revision, r.revision);
            assert_eq!(Run::get(db, &child)?.status, "ready");
            let delegated = Run::get(db, &child)?;
            assert_eq!(delegated.cwd, r.cwd);
            assert_eq!(delegated.gmail, r.gmail);
            assert_eq!(
                tools::definitions(&delegated),
                crate::tests::agent_tools(&r)
            );
            assert_eq!(list(db, Some(&r.thread))?.len(), 1);
            assert!(list(db, Some("elsewhere"))?.is_empty());
            Ok(())
        })?;
        // Simulate a rolled-back request and a service restart at the intake boundary.
        let interruption = app.transaction(|db| -> Result<()> {
            request(&app, db, &r)?;
            bail!("Simulated interruption")
        });
        assert_eq!(
            interruption.unwrap_err().to_string(),
            "Simulated interruption"
        );
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        app.transaction(|db| {
            assert_eq!(list(db, Some(&r.thread))?[0]["text"], message["text"]);
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
            for _ in 0..2 {
                let body = request(&app, db, &r)?;
                let matches = body["input"].as_array().unwrap().iter()
                    .filter(|item| item["role"] == "user" && item["content"] == message["text"])
                    .count();
                assert_eq!(matches, 1);
            }
            assert_eq!(tools::definitions(&Run::get(db,&r.id)?), tools::definitions(&r));
            let events = rows(
                db, "SELECT json_quote(text) FROM events WHERE kind='user' AND json_extract(data,'$.followup_id')=?", [&id],
            )?;
            assert_eq!(events, [message["text"].clone()]);
            let sent: (i64, i64) = db.query_row(
                "SELECT json_extract(data,'$.sent_at'),json_extract(i.payload,'$.at') FROM events e
                 JOIN inbox i ON i.run=e.run AND i.source=e.source
                 WHERE json_extract(data,'$.followup_id')=?",
                [&id], |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            assert_eq!(sent.0, sent.1);
            assert!(list(db, Some(&r.thread))?.is_empty());
            Ok(())
        })?;
        message["id"] = json!(id);
        assert!(
            commands::handle(&app, "followup.retract", &message, &uuid())
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn queued_attachments_survive_restart_and_retraction_never_enters_memory() -> Result<()> {
        let (tmp, app, r) = start().await?;
        let file = r.cwd.join("upload.txt");
        std::fs::write(&file, "Withdrawn text")?;
        let mut a = args(&r, "");
        a["files"] = json!([file, r.cwd]);
        let queued = commands::handle(&app, "followup.queue", &a, &uuid()).await?;
        let mut retract = a.clone();
        retract["id"] = queued["id"].clone();
        commands::handle(&app, "followup.retract", &retract, &uuid()).await?;
        for text in ["Before edits", "Other version"] {
            std::fs::write(&file, text)?;
            commands::handle(&app, "followup.queue", &a, &uuid()).await?;
        }
        std::fs::remove_file(file)?;
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        app.transaction(|db| {
            assert_eq!(list(db, Some(&r.thread))?.len(), 2);
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
            let request = request(&app, db, &r)?;
            let sent = request["input"].to_string();
            assert_eq!(sent.matches("Selected folder on this Mac").count(), 2);
            assert!(!sent.contains("Withdrawn text"));
            assert!(sent.contains("Before edits") && sent.contains("Other version"));
            assert!(find(db, "SELECT path FROM pending_uploads", [])?.is_none());
            let uploads = rows(
                db,
                "SELECT json_quote(id) FROM memory_blocks WHERE kind='file'",
                [],
            )?;
            assert_eq!(uploads.len(), 2);
            assert!(uploads.iter().all(|id| sent.contains(s(id))));
            let history = r.context(db, &app.root)?;
            history.command(json!({"op":"compact"}))?;
            let rebuilt = json!(history.input()?).to_string();
            assert!(!rebuilt.contains("Before edits") && !rebuilt.contains("Other version"));
            assert!(uploads.iter().all(|id| rebuilt.contains(s(id))));
            Ok(())
        })
    }

    #[tokio::test]
    async fn sent_images_keep_their_order_and_bytes_after_the_originals_are_removed() -> Result<()>
    {
        let (_tmp, app, r) = start().await?;
        let first = r.cwd.join("first.png");
        let note = r.cwd.join("note.txt");
        let second = r.cwd.join("second.gif");
        let png = b"\x89PNG\r\n\x1a\nfirst";
        let gif = b"GIF89asecond";
        std::fs::write(&first, png)?;
        std::fs::write(&note, "Compare these")?;
        std::fs::write(&second, gif)?;
        let mut message = args(&r, "Check [Screen 2]");
        message["files"] = json!([first, note, second]);
        commands::handle(&app, "followup.queue", &message, &uuid()).await?;
        std::fs::remove_file(first)?;
        std::fs::remove_file(second)?;
        let (event, sent, compact) = app.transaction(|db| {
            let sent = request(&app, db, &r)?["input"].to_string();
            let event: i64 = db.query_row(
                "SELECT max(id) FROM events WHERE run=? AND kind='user'",
                [&r.id],
                |row| row.get(0),
            )?;
            let history = r.history(db, &app.root);
            history.command(json!({"op":"compact"}))?;
            Ok((event, sent, json!(history.input()?).to_string()))
        })?;
        for (index, bytes) in [(0, png.as_slice()), (2, gif.as_slice())] {
            let args = json!({"run":r.id,"event":event,"index":index});
            let response = commands::handle(&app, "attachment.image", &args, &uuid()).await?;
            assert_eq!(response["data"], STANDARD.encode(bytes));
        }
        assert!(sent.contains("[Screen 1] Image first.png, source "));
        assert!(sent.contains("[Screen 2] Image second.gif, source "));
        assert_eq!(
            compact
                .matches("[Image omitted from working context.]")
                .count(),
            2
        );
        Ok(())
    }

    #[tokio::test]
    async fn intake_rechecks_withdrawn_and_new_attachments_after_preparation() -> Result<()> {
        let (_tmp, app, r) = start().await?;
        let path = r.cwd.join("same.txt");
        let mut a = args(&r, "Check this");
        a["files"] = json!([path]);
        std::fs::write(&path, "withdrawn contents")?;
        let queued = commands::handle(&app, "followup.queue", &a, &uuid()).await?;
        let receive = |files: &mut uploads::Intake| {
            app.transaction(|db| runtime::receive_ready(&app, db, &r, files))
        };
        let mut files = uploads::Intake::default();
        assert!(!receive(&mut files)?);

        // Withdrawal can delete the first file before the read runs. Only
        // the replacement, with a new archive ID, may reach the next request.
        let mut retract = a.clone();
        retract["id"] = queued["id"].clone();
        commands::handle(&app, "followup.retract", &retract, &uuid()).await?;
        std::fs::write(&path, "replacement contents")?;
        commands::handle(&app, "followup.queue", &a, &uuid()).await?;
        let mut files = files.read(&app.root, &CancellationToken::new())?;
        assert!(!receive(&mut files)?);
        let mut files = files.read(&app.root, &CancellationToken::new())?;
        assert!(receive(&mut files)?);
        let input = inference::request(&r, &app.db.lock(), &app)?["input"].to_string();
        assert!(!input.contains("withdrawn contents"));
        assert_eq!(input.matches("replacement contents").count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn queued_attachments_wait_on_disk_and_are_taken_without_another_copy() -> Result<()> {
        let (tmp, app, r) = start().await?;
        let file = r.cwd.join("clip.mp4");
        let mut body = b"....ftypisom".to_vec();
        body.resize(3 * 1024 * 1024, 7);
        std::fs::write(&file, &body)?;
        let count = |app: &App, dir: &str| -> Result<usize> {
            Ok(std::fs::read_dir(app.root.join(dir))?.count())
        };
        let stored = |db: &Connection| {
            db.query_row(
                "SELECT coalesce(sum(length(body)),0) FROM pending_uploads",
                [],
                |row| row.get::<_, i64>(0),
            )
        };
        // Service::open alone does not run the post-commit archive worker.
        // Materialize the first message before measuring the queued copy.
        helix_memory::RecordSync::recover(&app.db.lock(), &app.root)?;
        let before = count(&app, "evidence")?;
        let mut a = args(&r, "Watch this");
        a["files"] = json!([file]);
        let queued = commands::handle(&app, "followup.queue", &a, &uuid()).await?;
        assert_eq!(stored(&app.db.lock())?, 0, "the database holds the file");
        assert_eq!(count(&app, "evidence")?, before + 1);
        // Nothing reads a waiting file, and withdrawing it removes it.
        let search =
            app.transaction(|db| r.context(db, &app.root)?.command(json!({"op":"index"})))?;
        assert!(!search.to_string().contains("clip.mp4"));
        let mut retract = a.clone();
        retract["id"] = queued["id"].clone();
        commands::handle(&app, "followup.retract", &retract, &uuid()).await?;
        assert_eq!(count(&app, "evidence")?, before);

        // A command whose transaction fails removes its copy at once, whether
        // the message was to wait or to start a run.
        let refuse = "CREATE TEMP TRIGGER refuse BEFORE INSERT ON receipts
                      BEGIN SELECT RAISE(ABORT,'No room'); END";
        app.db.lock().execute(refuse, [])?;
        // A new chat cannot read the first one's folder.
        let outside = tempfile::tempdir()?;
        let own = outside.path().canonicalize()?.join("clip.mp4");
        std::fs::write(&own, &body)?;
        let new = json!({"thread":uuid(),"account":r.account,"text":"","files":[own]});
        for (cmd, sent) in [("followup.queue", &a), ("chat.start", &new)] {
            let error = commands::handle(&app, cmd, sent, &uuid())
                .await
                .unwrap_err();
            assert!(error.to_string().contains("No room"), "{error:#}");
            assert_eq!(count(&app, "evidence")?, before, "{cmd}");
        }
        app.db.lock().execute("DROP TRIGGER refuse", [])?;

        // A command that does not commit leaves nothing after recovery.
        let loaded = uploads::prepare(&app, &a).await;
        let rolled_back = app.transaction(|db| -> Result<()> {
            queue(&app, db, &a, loaded, "lost")?;
            bail!("Simulated crash")
        });
        assert!(rolled_back.is_err());
        commands::handle(&app, "steer", &a, &uuid()).await?;
        std::fs::remove_file(&file)?;
        // Steering records its own text and keeps the attachment waiting.
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        assert_eq!(count(&app, "evidence")?, before + 1);
        app.transaction(|db| {
            assert_eq!(stored(db)?, 0);
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
            let r = Run::get(db, &r.id)?;
            let sent = request(&app, db, &r)?["input"].to_string();
            assert!(sent.contains("input_video_reference"));
            let digest = one(
                db,
                "SELECT json_quote(digest) FROM memory_blocks WHERE kind='file'",
                [],
            )?;
            assert_eq!(digest, crate::digest(&body));
            assert!(find(db, "SELECT path FROM pending_uploads", [])?.is_none());
            Ok(())
        })?;
        // Intake adopts the same file. Only materializing the message adds a copy.
        assert_eq!(count(&app, "evidence")?, before + 1);
        helix_memory::RecordSync::recover(&app.db.lock(), &app.root)?;
        assert_eq!(count(&app, "evidence")?, before + 2);
        // Cancelling a task frees what was still waiting for it.
        std::fs::write(&file, &body)?;
        let current = Run::get(&app.db.lock(), &r.id)?;
        let waiting = count(&app, "evidence")?;
        let mut b = args(&current, "");
        b["files"] = json!([file]);
        commands::handle(&app, "followup.queue", &b, &uuid()).await?;
        assert_eq!(count(&app, "evidence")?, waiting + 1);
        commands::handle(&app, "cancel", &json!({"run":r.id}), &uuid()).await?;
        assert_eq!(count(&app, "evidence")?, waiting);
        Ok(())
    }

    #[tokio::test]
    async fn withdrawing_the_only_wake_restores_the_wait_without_losing_another_signal()
    -> Result<()> {
        let (_tmp, app, r) = start().await?;
        app.db.lock().execute(
            "UPDATE runs SET status='waiting',wait_for='job:one' WHERE id=?",
            [&r.id],
        )?;
        commands::handle(&app, "pause", &json!({"run":r.id}), &uuid()).await?;
        let mut a = args(&r, "First");
        a["id"] = commands::handle(&app, "followup.queue", &a, &uuid()).await?["id"].clone();
        assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "paused");
        commands::handle(&app, "resume", &json!({"run":r.id}), &uuid()).await?;
        let mut b = args(&r, "Second");
        b["id"] = commands::handle(&app, "followup.queue", &b, &uuid()).await?["id"].clone();
        commands::handle(&app, "followup.retract", &a, &uuid()).await?;
        assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "ready");
        commands::handle(&app, "followup.retract", &b, &uuid()).await?;
        assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "waiting");

        let mut c = args(&r, "Third");
        c["id"] = commands::handle(&app, "followup.queue", &c, &uuid()).await?["id"].clone();
        notify(&app.db.lock(), &r.id, "job:one", "job", &json!({"ok":true}))?;
        commands::handle(&app, "followup.retract", &c, &uuid()).await?;
        assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "ready");
        assert!(pending(&app.db.lock(), &r.id)?);
        Ok(())
    }

    #[tokio::test]
    async fn replaced_and_cancelled_messages_stay_visible_without_reaching_another_task()
    -> Result<()> {
        let (_tmp, app, r) = start().await?;
        let mut old = args(&r, "  Old follow-up\n");
        old["account"] = json!("different");
        assert!(
            commands::handle(&app, "followup.queue", &old, &uuid())
                .await
                .is_err()
        );
        old["account"] = json!(r.account);
        let queued = commands::handle(&app, "followup.queue", &old, &uuid()).await?;
        commands::handle(&app, "steer", &args(&r, "Switch topics"), &uuid()).await?;
        old["id"] = queued["id"].clone();
        assert!(
            commands::handle(&app, "followup.retract", &old, &uuid())
                .await
                .is_err()
        );
        assert!(
            commands::handle(&app, "followup.queue", &old, &uuid())
                .await
                .is_err()
        );
        let current = Run::get(&app.db.lock(), &r.id)?;
        let new = args(&current, "  Pending at cancellation\n");
        commands::handle(&app, "followup.queue", &new, &uuid()).await?;
        commands::handle(&app, "cancel", &json!({"run":r.id}), &uuid()).await?;
        assert!(
            commands::handle(&app, "followup.queue", &new, &uuid())
                .await
                .is_err()
        );
        let view = commands::handle(&app, "snapshot", &json!({"thread":r.thread}), &uuid()).await?;
        assert_eq!(view["followups"], json!([]));
        for (status, text) in [("superseded", &old["text"]), ("undelivered", &new["text"])] {
            assert!(
                view["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "error"
                        && e["data"]["status"] == status
                        && &e["data"]["text"] == text)
            );
        }
        let next = commands::handle(
            &app,
            "send",
            &json!({"thread":r.thread,"text":"New task."}),
            &uuid(),
        )
        .await?;
        let db = app.db.lock();
        let next = Run::get(&db, required(&next, "run")?)?;
        let body = inference::request(&next, &db, &app)?;
        assert!(
            !body["input"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["content"] == old["text"] || item["content"] == new["text"])
        );
        Ok(())
    }
}
