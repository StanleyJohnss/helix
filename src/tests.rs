//! Service-level invariants across the SQLite, actor, and account boundaries.
use super::*;

async fn setup() -> Result<(tempfile::TempDir, App, Run)> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let project =
        commands::handle(&app, "project.create", &json!({"name":"Tests"}), &uuid()).await?;
    let thread = commands::handle(
        &app,
        "thread.create",
        &json!({"project":project["id"]}),
        &uuid(),
    )
    .await?;
    let run = commands::handle(
        &app,
        "send",
        &json!({"thread":thread["id"],"text":"Prepare an analysis. Do not send anything.",
        "grants":["workspace","gmail"],"gmail":"test@example.invalid"}),
        &uuid(),
    )
    .await?;
    let r = app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&run["run"])],
        )?;
        Run::get(db, s(&run["run"]))
    })?;
    Ok((tmp, app, r))
}

#[tokio::test]
async fn wait_registration_cannot_lose_an_early_signal_or_accept_it_twice() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let signal = json!({"ok":true,"job":"one"});
    app.transaction(|db| {
        notify(db, &r.id, "job:one", "job", &signal)?;
        db.execute("UPDATE runs SET wait_for='job:one' WHERE id=?", [&r.id])?;
        assert!(pending(db, &r.id)?);
        db.execute("UPDATE inbox SET consumed=1 WHERE run=?", [&r.id])?;
        db.execute("UPDATE runs SET status='waiting' WHERE id=?", [&r.id])?;
        notify(db, &r.id, "job:one", "job", &signal)?;
        assert_eq!(Run::get(db, &r.id)?.status, "waiting");
        assert!(!pending(db, &r.id)?);
        finish(db, &r.id, "cancelled", None)?;
        notify(db, &r.id, "job:two", "job", &signal)?;
        assert_eq!(Run::get(db, &r.id)?.status, "cancelled");
        Ok(())
    })
}

#[tokio::test]
async fn a_paused_answer_survives_restart_exactly_once() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let q = app.transaction(|db| {
        ask(
            db,
            &r,
            &json!([{"id":"range","title":"Period?","options":["Last week","Last month"]}]),
            None,
        )
    })?;
    commands::handle(&app, "pause", &json!({"run":r.id}), &uuid()).await?;
    let receipt = uuid();
    let a = json!({"question":q,"answers":{"range":"Three weeks"}});
    commands::handle(&app, "answer", &a, &receipt).await?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    commands::handle(&app, "answer", &a, &receipt).await?;
    assert!(commands::handle(&app, "answer", &a, &uuid()).await.is_err());
    assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "paused");
    commands::handle(&app, "resume", &json!({"run":r.id}), &uuid()).await?;
    let db = app.db.lock();
    assert_eq!(Run::get(&db, &r.id)?.status, "ready");
    assert_eq!(
        rows(&db, "SELECT payload FROM inbox WHERE run=?", [&r.id])?.len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn corrected_assignment_invalidates_a_pending_send_even_if_a_late_answer_arrives()
-> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let args = json!({"action":"send","to":["reader@example.invalid"],"subject":"Test","text":"Synthetic"});
    let review = tools::execute(&app, &r, &uuid(), "gmail", args, &token).await?;
    let q = required(&review, "question")?;
    let permit = json!({"approval":q});
    assert!(
        tools::execute(&app, &r, &uuid(), "gmail", permit.clone(), &token)
            .await
            .is_err()
    );
    commands::handle(
        &app,
        "steer",
        &json!({"run":r.id,"text":"Draft only."}),
        &uuid(),
    )
    .await?;
    let late = json!({"question":q,"answers":{"decision":"Approve"}});
    assert!(
        commands::handle(&app, "answer", &late, &uuid())
            .await
            .is_err()
    );
    assert!(
        tools::execute(&app, &r, &uuid(), "gmail", permit, &token)
            .await
            .is_err()
    );
    assert!(rows(&app.db.lock(), "SELECT json_quote(id) FROM effects", [])?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_lost_send_response_keeps_the_approved_scope_and_blocks_redelivery() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let args = json!({"action":"send","to":["reader@example.invalid"],"subject":"Test","text":"Synthetic"});
    let review = tools::execute(&app, &r, &uuid(), "gmail", args.clone(), &token).await?;
    let q = required(&review, "question")?;
    let answer = json!({"question":q,"answers":{"decision":"Approve"}});
    commands::handle(&app, "answer", &answer, &uuid()).await?;
    let id = uuid();
    let permit = json!({"approval":q,"action":"search","to":["changed@example.invalid"]});
    let lost = tools::execute(&app, &r, &id, "gmail", permit.clone(), &token).await;
    assert!(lost.unwrap_err().to_string().contains("Outcome unknown"));
    assert_eq!(
        one(
            &app.db.lock(),
            "SELECT request FROM effects WHERE status='unknown'",
            []
        )?,
        args
    );
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    app.db
        .lock()
        .execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
    assert!(
        tools::execute(&app, &r, &uuid(), "gmail", permit, &token)
            .await
            .is_err()
    );
    let repeat = tools::execute(&app, &r, &uuid(), "gmail", args.clone(), &token).await?;
    assert_eq!(repeat["retry_allowed"], false);
    // A later task on the same mailbox cannot bypass an unresolved delivery.
    let other = app.transaction(|db| {
        let thread = commands::new_thread(db, &r.project, "Follow-up")?;
        let task = commands::new_run(
            &app,
            db,
            &json!({"thread":thread["id"],"gmail":r.gmail,"text":"Continue","grants":["gmail"]}),
            false,
        )?;
        let id = required(&task, "run")?;
        db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
        Run::get(db, id)
    })?;
    let unresolved = tools::execute(&app, &other, &uuid(), "gmail", args, &token).await?;
    assert_eq!(unresolved["retry_allowed"], false);
    assert!(unresolved["operation_id"].is_null());
    let result = tools::execute(
        &app,
        &r,
        &uuid(),
        "gmail",
        json!({"action":"reconcile","operation_id":id}),
        &token,
    )
    .await?;
    assert_eq!(result["state"], "sent");
    assert_eq!(
        rows(&app.db.lock(), "SELECT json_quote(status) FROM effects", [])?,
        vec![json!("confirmed")]
    );
    Ok(())
}

#[tokio::test]
async fn crash_at_dispatch_preserves_the_intent_and_does_not_replay_the_call() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let turn = uuid();
    app.transaction(|db| {
        db.execute("INSERT INTO effects VALUES('operation',?,1,'test@example.invalid','{}','executing',NULL)", [&r.id])?;
        db.execute("INSERT INTO turns VALUES(?,?,1,?)", params![turn, r.id, json!([{"type":"function_call","name":"gmail","arguments":"{}","call_id":"c"}]).to_string()])?;
        db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES('operation',?,?,'c','gmail','{}',1,'executing')", params![r.id, turn])?;
        Ok(())
    })?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let db = app.db.lock();
    assert_eq!(Run::get(&db, &r.id)?.status, "ready");
    assert_eq!(
        find(&db, "SELECT status FROM effects", [])?.as_deref(),
        Some("unknown")
    );
    assert_eq!(
        find(&db, "SELECT status FROM calls", [])?.as_deref(),
        Some("unknown")
    );
    assert_eq!(
        rows(&db, "SELECT data FROM events WHERE kind='error'", [])?.len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn revoked_project_sources_are_not_reused_by_a_new_project() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let source = app.transaction(|db| {
        let file = app.root.join("sample.log");
        std::fs::write(&file, "old value\n")?;
        let source = r
            .history(db, &app.root)
            .archive_file("sample", &file, "sample", true)?;
        finish(db, &r.id, "completed", None)?;
        Ok(source)
    })?;
    commands::handle(
        &app,
        "project.delete",
        &json!({"project":r.project}),
        &uuid(),
    )
    .await?;
    let project =
        commands::handle(&app, "project.create", &json!({"name":"Tests"}), &uuid()).await?;
    let db = app.db.lock();
    assert!(
        helix_memory::Memory::new(&db, &app.root, s(&project["id"]), "other", "other")
            .command(json!({"op":"read","id":source}))
            .is_err()
    );
    assert!(find(&db, "SELECT id FROM memory_blocks WHERE id=?", [source])?.is_none());
    Ok(())
}

#[tokio::test]
async fn chat_schedule_takes_effect_only_once_after_explicit_bound_approval() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let create = json!({"title":"Morning note","prompt":"Summarize the notes","date":chrono::Utc::now().date_naive().to_string(),
        "time":"09:00","zone":"Europe/Berlin","repeat":"daily","grants":["workspace"],"wake":false});
    let result = tools::execute(&app, &r, &uuid(), "schedule", create, &token).await?;
    let q = required(&result, "question")?;
    assert!(rows(&app.db.lock(), "SELECT task FROM calendar_tasks", [])?.is_empty());
    commands::handle(
        &app,
        "answer",
        &json!({"question":q,"answers":{"decision":"Approve"}}),
        &uuid(),
    )
    .await?;
    let args = json!({"approval":q});
    tools::execute(&app, &r, &uuid(), "schedule", args.clone(), &token).await?;
    assert!(
        tools::execute(&app, &r, &uuid(), "schedule", args, &token)
            .await
            .is_err()
    );
    let tasks = rows(&app.db.lock(), "SELECT task FROM calendar_tasks", [])?;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["project"], r.project);
    assert_eq!(tasks[0]["account"], r.account);
    Ok(())
}

#[tokio::test]
async fn migration_preserves_saved_sources_and_reconnects_after_stream_edits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let mut db = Connection::open(root.join("history.sqlite3"))?;
    let tx = db.transaction()?;
    tx.execute_batch(include_str!("schema.sql"))?;
    helix_calendar::init(&tx)?;
    helix_memory::init(&tx)?;
    let (p, t, id) = (uuid(), uuid(), uuid());
    tx.execute(
        "INSERT INTO projects VALUES(?,?,?,?)",
        params![p, "Project", root.to_str(), now()],
    )?;
    tx.execute(
        "INSERT INTO threads VALUES(?,?,?,?)",
        params![t, p, "Saved thread", now()],
    )?;
    tx.execute(
        "INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,budget,instructions)
                VALUES(?1,?2,?1,?3,'fixture','local','[]','completed',?4,1,'')",
        params![id, t, root.to_str(), now()],
    )?;
    let source = helix_memory::Memory::new(&tx, &root, &p, &t, &id)
        .user("initial", "Keep my API unchanged")?;
    event(
        &tx,
        &id,
        "user",
        "Keep my API unchanged",
        json!({"source_id":source}),
    )?;
    tx.commit()?;
    drop(db);
    let app = Service::open(root, true).await?;
    let view = commands::handle(&app, "snapshot", &json!({"thread":t}), &uuid()).await?;
    assert_eq!(view["events"][0]["data"]["source_id"], source);
    assert_eq!(view["runs"][0]["usage"]["requests"], 0);
    // One logical turn can include two temporary refusals and a final attempt.
    app.transaction(|db| {
        db.execute("INSERT INTO requests(id,run,revision,kind,started_ms,status,attempts) VALUES(?,?,1,'model',?,'failed',3)", params![uuid(), id, now() * 1000])?;
        Ok(())
    })?;
    let next = commands::handle(&app, "snapshot", &json!({"thread":t}), &uuid()).await?;
    assert_eq!(next["runs"][0]["usage"]["requests"], 3);
    let old = commands::handle(
        &app,
        "source",
        &json!({"run":id,"source_id":source}),
        &uuid(),
    )
    .await?;
    assert!(s(&old["text"]).contains("Keep my API unchanged"));
    app.transaction(|db| event(db, &id, "assistant", "Hello", json!({"streaming":true})))?;
    let next = commands::handle(
        &app,
        "snapshot",
        &json!({"thread":t,"cursor":view["cursor"],"after_event":view["events"][0]["id"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(next["events"].as_array().unwrap().len(), 1);
    app.transaction(|db| {
        db.execute(
            "UPDATE events SET text='Hello again' WHERE kind='assistant'",
            [],
        )?;
        Ok(())
    })?;
    let edit = commands::handle(
        &app,
        "snapshot",
        &json!({"thread":t,"cursor":next["cursor"],"after_event":next["events"][0]["id"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(edit["events"][0]["text"], "Hello again");
    assert_eq!(edit["events"][0]["id"], next["events"][0]["id"]);
    Ok(())
}

#[tokio::test]
async fn partial_transcript_recovered_after_service_loss_is_never_marked_successful() -> Result<()>
{
    let (tmp, app, r) = setup().await?;
    let job = uuid();
    let spool = app.root.join("spool");
    std::fs::create_dir_all(&spool)?;
    let raw = spool.join(&job);
    std::fs::write(&raw, "First observation\npartial")?;
    app.db.lock().execute(
        "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,?,'running',?)",
        params![job, r.id, json!({"op":"bash"}).to_string(), now()],
    )?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let db = app.db.lock();
    let result = one(
        &db,
        "SELECT result FROM jobs WHERE id=? AND status='interrupted'",
        [job],
    )?;
    let source = required(&result, "source_id")?;
    assert_eq!(result["incomplete"], true);
    let excerpt = r
        .history(&db, &app.root)
        .command(json!({"op":"read","id":source}))?;
    assert_eq!(excerpt["text"], "First observation\npartial");
    assert!(!raw.exists());
    Ok(())
}

#[test]
fn failed_update_before_window_health_does_not_commit_a_new_schema() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("history.sqlite3");
    let mut db = Connection::open(&file)?;
    db.execute_batch(include_str!("schema.sql"))?;
    db.execute_batch(include_str!("migration_002.sql"))?;
    db.execute("INSERT INTO projects VALUES('p','Saved','/example',0)", [])?;
    // The replacement service opens the history. Its UI exits before connecting.
    let _startup = store::init(&mut db, tmp.path())?;
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        5
    );
    drop(db);
    let restored = Connection::open(file)?;
    assert_eq!(
        restored.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        2
    );
    assert_eq!(
        find(&restored, "SELECT name FROM projects WHERE id='p'", [])?.as_deref(),
        Some("Saved")
    );
    Ok(())
}

#[tokio::test]
async fn long_histories_reopen_without_skipping_or_repeating_large_events() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let block = "x".repeat(110_000);
    app.transaction(|db| {
        for i in 1..=45 {
            event(db, &r.id, "commentary", &format!("{i} {block}"), json!({}))?;
        }
        Ok(())
    })?;
    let current = commands::handle(
        &app,
        "snapshot",
        &json!({"thread":r.thread,"windowed":true}),
        &uuid(),
    )
    .await?;
    let newest = current["events"].as_array().unwrap();
    assert_eq!(current["has_earlier"], true);
    assert!(serde_json::to_vec(newest)?.len() < 4 * 1024 * 1024);
    let old = commands::handle(
        &app,
        "history.before",
        &json!({"thread":r.thread,"before":newest[0]["id"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(old["has_earlier"], false);
    assert_eq!(old["thread"], r.thread);
    let ids: Vec<_> = old["events"]
        .as_array()
        .unwrap()
        .iter()
        .chain(newest)
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 46);
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    Ok(())
}

#[tokio::test]
async fn revised_web_task_can_request_a_new_public_topic_without_disclosing_old_context()
-> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET grants='[\"search\",\"gmail\"]' WHERE id=?",
            [&r.id],
        )?;
        db.execute(
            "INSERT INTO research(run,topic,status) VALUES(?,'Old public topic','ready')",
            [&r.id],
        )?;
        Ok(())
    })?;
    commands::handle(
        &app,
        "steer",
        &json!({"run":r.id,"text":"Check a different report from my email."}),
        &uuid(),
    )
    .await?;
    let revised = app.transaction(|db| {
        db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
        Run::get(db, &r.id)
    })?;
    let token = CancellationToken::new();
    let blocked = research::search(&app, &revised, &token, "overview").await?;
    assert_eq!(blocked["executed"], false);
    let q = find(
        &app.db.lock(),
        "SELECT id FROM questions WHERE run=? AND status='open'",
        [&r.id],
    )?
    .context("A fresh public topic must be requested")?;
    assert!(
        find(
            &app.db.lock(),
            "SELECT id FROM requests WHERE run=?",
            [&r.id]
        )?
        .is_none()
    );
    commands::handle(
        &app,
        "answer",
        &json!({"question":q,"answers":{"topic":"New public topic"}}),
        &uuid(),
    )
    .await?;
    let result = research::search(&app, &revised, &token, "overview").await?;
    assert_eq!(result["topic"], "New public topic");
    assert_eq!(result["cited_search"], true);
    Ok(())
}

#[tokio::test]
async fn standalone_chat_survives_detach_and_project_deletion_without_folder_access() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = Service::open(root.clone(), true).await?;
    let t = commands::handle(&app, "thread.create", &json!({}), &uuid()).await?;
    let id = required(&t, "id")?;
    assert!(t["project"].is_null() && t["standalone"] == true && t["can_assign"] == true);
    assert_eq!(t["pinned"], false);
    let pin = json!({"thread":id, "pinned":true});
    let saved = commands::handle(&app, "thread.pin", &pin, &uuid()).await?;
    assert!(saved["pinned_at"].as_i64().is_some_and(|stamp| stamp > 0));
    let workspace = root.join("chats").join(id).join("workspace");
    let view = commands::handle(&app, "snapshot", &json!({"thread":id}), &uuid()).await?;
    assert_eq!(view["projects"], json!([]));
    let prompt = json!({"thread":id,"text":"Private notes","project":null});
    let run = commands::handle(&app, "send", &prompt, &uuid()).await?;
    assert!(!workspace.exists());
    let p = commands::handle(&app, "project.create", &json!({"name":"Work"}), &uuid()).await?;
    let set = json!({"thread":id,"project":p["id"],"from_project":null});
    assert!(
        commands::handle(&app, "thread.assign", &set, &uuid())
            .await
            .is_err()
    );
    app.transaction(|db| finish(db, s(&run["run"]), "completed", None))?;
    let linked = commands::handle(&app, "thread.assign", &set, &uuid()).await?;
    assert_eq!(linked["project"], p["id"]);
    // A send prepared for the standalone workspace must not race reassignment.
    assert!(
        commands::handle(&app, "send", &prompt, &uuid())
            .await
            .is_err()
    );
    let detach = json!({"thread":id,"project":null,"from_project":p["id"]});
    commands::handle(&app, "thread.assign", &detach, &uuid()).await?;
    commands::handle(&app, "project.delete", &json!({"project":p["id"]}), &uuid()).await?;
    drop(app);
    let app = Service::open(root.clone(), true).await?;
    let prior = commands::handle(&app, "snapshot", &json!({"thread":id}), &uuid()).await?;
    assert_eq!(prior["threads"][0]["id"], id);
    assert_eq!(prior["events"][0]["text"], "Private notes");
    assert_eq!(prior["threads"][0]["standalone"], true);
    assert_eq!(prior["threads"][0]["pinned_at"], saved["pinned_at"]);
    let unpin = json!({"thread":id,"pinned":false});
    let unpinned = commands::handle(&app, "thread.pin", &unpin, &uuid()).await?;
    assert_eq!(unpinned["pinned"], false);
    assert!(unpinned["pinned_at"].is_null());
    let follow = commands::handle(
        &app,
        "send",
        &json!({"thread":id,"text":"Save it","grants":["workspace"]}),
        &uuid(),
    )
    .await?;
    app.transaction(|db| {
        let r = Run::get(db, required(&follow, "run")?)?;
        assert_eq!(r.cwd, workspace);
        assert!(workspace.is_dir());
        assert_eq!(r.history(db, &root).input()?[0]["content"], "Private notes");
        assert!(
            !tools::definitions(&r)
                .iter()
                .any(|t| t["name"] == "schedule")
        );
        finish(db, &r.id, "completed", None)
    })?;
    commands::handle(&app, "thread.delete", &json!({"thread":id}), &uuid()).await?;
    assert!(
        find(
            &app.db.lock(),
            "SELECT id FROM memory_blocks WHERE thread=?",
            [id]
        )?
        .is_none()
    );
    assert!(workspace.is_dir());
    Ok(())
}

#[tokio::test]
async fn first_send_is_atomic_idempotent_and_pins_the_requested_effort() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let thread = uuid();
    let mut args = json!({"thread":thread,"project":null,"text":"Read these notes","mode":"local",
        "effort":"high","files":["/missing/helix-test-attachment"]});
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    assert!(chats::list(&app.db.lock(), None)?.is_empty());
    args["files"] = json!([]);
    args["mode"] = json!("persistent");
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    assert!(chats::list(&app.db.lock(), None)?.is_empty());
    args["mode"] = json!("local");
    // A restored draft can name a level which disappeared from the catalog.
    app.profiles.lock()["provider"]["effort_levels"] = json!(["low"]);
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    assert!(chats::list(&app.db.lock(), None)?.is_empty());
    app.profiles.lock()["provider"]["effort_levels"] = json!(["low", "high"]);
    let key = uuid();
    let first = commands::handle(&app, "chat.start", &args, &key).await?;
    assert_eq!(
        commands::handle(&app, "chat.start", &args, &key).await?,
        first
    );
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    let db = app.db.lock();
    let r = Run::get(&db, required(&first, "run")?)?;
    assert_eq!(r.thread, thread);
    assert_eq!(
        inference::request(&r, &db, &app)?["reasoning"],
        json!({"effort":"high"})
    );
    assert_eq!(chats::list(&db, None)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn the_current_phase_does_not_describe_a_previous_request_as_thinking() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let thread = json!({"thread":r.thread});
    let turn = uuid();
    app.transaction(|db| {
        db.execute("INSERT INTO requests(id,run,revision,kind,started_ms,status) VALUES(?,?,1,'model',0,'pending')", params![turn, r.id])?;
        Ok(())
    })?;
    let state = commands::handle(&app, "snapshot", &thread, &uuid()).await?;
    assert_eq!(state["runs"][0]["stage"], "model");
    app.transaction(|db| {
        db.execute("UPDATE requests SET stage='thinking' WHERE id=?", [&turn])?;
        Ok(())
    })?;
    let state = commands::handle(&app, "snapshot", &thread, &uuid()).await?;
    assert_eq!(state["runs"][0]["stage"], "thinking");
    app.transaction(|db| {
        db.execute("UPDATE requests SET status='completed' WHERE id=?", [&turn])?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='child:example' WHERE id=?",
            [&r.id],
        )?;
        Ok(())
    })?;
    let state = commands::handle(&app, "snapshot", &thread, &uuid()).await?;
    assert_eq!(state["runs"][0]["stage"], "wait_agent");
    Ok(())
}
