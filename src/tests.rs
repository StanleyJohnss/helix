//! Service-level invariants across the SQLite, actor, and account boundaries.
use super::*;

pub(super) async fn setup() -> Result<(tempfile::TempDir, App, Run)> {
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
        &json!({"thread":thread["id"],"text":"Prepare a report for the team."}),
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
async fn cancelling_queued_code_never_ties_up_a_command_slot() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let _busy = app.cpu.acquire_many(3).await?;
    let cancel = CancellationToken::new();
    let id = uuid();
    let work = tools::execute(
        &app,
        &r,
        &id,
        "workspace",
        json!({"op":"code","script":"return 1"}),
        &cancel,
    );
    tokio::pin!(work);
    tokio::select! {
        biased;
        _ = &mut work => bail!("Code started with all CPU slots in use"),
        _ = tokio::task::yield_now() => {}
    }
    let free = app.processes.available_permits();
    cancel.cancel();
    let error = tokio::time::timeout(Duration::from_secs(1), work)
        .await?
        .unwrap_err();
    assert_eq!(free, 8);
    assert!(error.to_string().contains("Cancelled"));
    Ok(())
}

#[tokio::test]
async fn wait_registration_cannot_lose_an_early_signal_or_accept_it_twice() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let signal = json!({"ok":true,"job":"one"});
    app.transaction(|db| {
        notify(db, &r.id, "job:one", "job", &signal)?;
        waits::register(db, &r, &json!({"for":"job:one"}))?;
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
            &json!([
                {"id":"range","title":"Period?","options":["Last week","Last month"]},
                {"id":"delivery","title":"Send by email?","options":["Yes","No"]}
            ]),
        )
    })?;
    commands::handle(&app, "pause", &json!({"run":r.id}), &uuid()).await?;
    let receipt = uuid();
    let mut a = json!({"question":q,"answers":{"range":"Three weeks"}});
    assert!(commands::handle(&app, "answer", &a, &uuid()).await.is_err());
    a["answers"]["delivery"] = Value::Null;
    commands::handle(&app, "answer", &a, &receipt).await?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    commands::handle(&app, "answer", &a, &receipt).await?;
    assert!(commands::handle(&app, "answer", &a, &uuid()).await.is_err());
    assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "paused");
    commands::handle(&app, "resume", &json!({"run":r.id}), &uuid()).await?;
    let db = app.db.lock();
    assert_eq!(Run::get(&db, &r.id)?.status, "ready");
    let replies = rows(&db, "SELECT payload FROM inbox WHERE run=?", [&r.id])?;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["answers"], a["answers"]);
    assert_eq!(replies[0]["skipped"], json!(["delivery"]));
    Ok(())
}

#[tokio::test]
async fn steering_rejects_a_stale_send_before_dispatch() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let args = json!({"action":"send","to":["reader@example.invalid"],"subject":"Test","body":"Synthetic"});
    commands::handle(
        &app,
        "steer",
        &json!({"run":r.id,"text":"Draft only."}),
        &uuid(),
    )
    .await?;
    assert!(
        tools::execute(&app, &r, &uuid(), "gmail", args, &token)
            .await
            .is_err()
    );
    assert!(rows(&app.db.lock(), "SELECT json_quote(id) FROM effects", [])?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_lost_send_response_keeps_the_requested_scope_and_blocks_redelivery() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let args = json!({"action":"send","to":["reader@example.invalid"],"subject":"Test","body":"Synthetic"});
    let id = uuid();
    let lost = tools::execute(&app, &r, &id, "gmail", args.clone(), &token).await;
    assert!(rows(&app.db.lock(), "SELECT json_quote(id) FROM questions", [])?.is_empty());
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
    let repeat = tools::execute(&app, &r, &uuid(), "gmail", args.clone(), &token).await?;
    assert_eq!(repeat["retry_allowed"], false);
    // A later task on the same mailbox cannot bypass an unresolved delivery.
    let other = app.transaction(|db| {
        let thread = commands::new_thread(db, &r.project, "Follow-up")?;
        let task = commands::new_run(
            &app,
            db,
            &json!({"thread":thread["id"],"text":"Continue"}),
            false,
        )?;
        let id = required(&task, "run")?;
        db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
        Run::get(db, id)
    })?;
    let mut equivalent = args;
    equivalent["to"] = json!(["Reader <Reader@example.invalid>"]);
    equivalent["cc"] = Value::Null;
    let unresolved = tools::execute(&app, &other, &uuid(), "gmail", equivalent, &token).await?;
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
        db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES('callback',?,'code:job','code:callback','research','{}',1,'executing')", [&r.id])?;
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
        find(&db, "SELECT status FROM calls WHERE id='operation'", [])?.as_deref(),
        Some("unknown")
    );
    for (id, name) in [("callback", "research"), ("operation", "gmail")] {
        let interrupted = one(
            &db,
            "SELECT data FROM events WHERE source='partial:'||? AND kind='result'",
            [id],
        )?;
        assert_eq!(interrupted["operation_id"], id);
        assert_eq!(interrupted["tool"], name);
        assert_eq!(interrupted["status"], "failed");
    }
    assert_eq!(
        rows(&db, "SELECT data FROM events WHERE kind='error'", [])?.len(),
        1
    );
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
    // Version 1 through 5 only allowed files to be shared. Keep both kinds
    // of record and the original message's replay metadata through upgrade.
    tx.execute_batch(
        "DROP INDEX memory_public;
         ALTER TABLE memory_blocks DROP COLUMN shared;
         ALTER TABLE memory_blocks ADD COLUMN shared INTEGER NOT NULL DEFAULT 0
            CHECK(shared=0 OR (shared=1 AND kind='file'));",
    )?;
    let log = root.join("build.log");
    std::fs::write(&log, "Successfully built.")?;
    let prior_file = helix_memory::Memory::new(&tx, &root, &p, &t, &id).archive_file(
        "command",
        &log,
        "build.log",
        true,
    )?;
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
    {
        let db = app.db.lock();
        let peer = helix_memory::Memory::new(&db, &app.root, &p, "other", "reviewer");
        assert_eq!(peer.preview(&source)?, "Keep my API unchanged");
        assert_eq!(peer.preview(&prior_file)?, "Successfully built.");
    }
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
        11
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
async fn first_send_is_atomic_idempotent_and_pins_the_requested_model_and_effort() -> Result<()> {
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
    args["model"] = json!("removed-model");
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    args["model"] = json!("fixture-mini");
    // A restored draft can name a level which disappeared from the catalog.
    app.profiles.lock()["provider"]["models"][1]["effort_levels"] = json!(["low"]);
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    assert!(chats::list(&app.db.lock(), None)?.is_empty());
    app.profiles.lock()["provider"]["models"][1]["effort_levels"] = json!(["low", "high"]);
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
    let run = required(&first, "run")?;
    let owner = app.transaction(|db| {
        db.execute("UPDATE runs SET status='running' WHERE id=?", [run])?;
        Run::get(db, run)
    })?;
    let child = uuid();
    tools::execute(
        &app,
        &owner,
        &child,
        "agent",
        json!({"task":"Check one note."}),
        &CancellationToken::new(),
    )
    .await?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let db = app.db.lock();
    for id in [run, &child] {
        let r = Run::get(&db, id)?;
        assert_eq!(r.thread, thread);
        assert_eq!(r.context_window, Some(128000));
        let request = inference::request(&r, &db, &app)?;
        assert_eq!(request["model"], "fixture-mini");
        assert_eq!(request["reasoning"]["effort"], "high");
    }
    assert_eq!(chats::list(&db, None)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn gmail_preflight_refusal_and_reversible_changes_do_not_poison_delivery() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let bad = tools::execute(&app, &r, &uuid(), "gmail", json!({"action":"send"}), &token).await;
    assert!(bad.is_err());
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    let draft = json!({"action":"draft_create","subject":"Report","body":"Synthetic"});
    let send = json!({"action":"send","to":["test@example.invalid"],"subject":"Report","body":"Synthetic"});
    for (request, state) in [(&draft, "unknown"), (&send, "rejected")] {
        app.db.lock().execute(
            "INSERT INTO effects VALUES(?,?,1,'test@example.invalid',?,?,NULL)",
            params![uuid(), r.id, request.to_string(), state],
        )?;
    }
    let retry = tools::execute(&app, &r, &uuid(), "gmail", draft, &token).await?;
    assert_eq!(retry["ok"], true);
    // An agent of this task already sent the same message.
    let agent = uuid();
    app.db.lock().execute_batch(&format!(
        "CREATE TEMP TABLE copy AS SELECT * FROM runs WHERE id='{0}';
         UPDATE copy SET id='{agent}',parent='{0}';
         INSERT INTO runs SELECT * FROM copy;
         DROP TABLE copy;",
        r.id
    ))?;
    let sent = uuid();
    app.db.lock().execute(
        "INSERT INTO effects VALUES(?,?,1,'test@example.invalid',?,'confirmed',NULL)",
        params![sent, agent, send.to_string()],
    )?;
    let repeated = tools::execute(&app, &r, &uuid(), "gmail", send.clone(), &token).await?;
    assert_eq!(repeated["state"], "confirmed", "{repeated}");
    app.db
        .lock()
        .execute("DELETE FROM effects WHERE id=?", [&sent])?;
    // A rejected request is safe to try. This fixture loses that new response.
    let lost = tools::execute(&app, &r, &uuid(), "gmail", send, &token).await;
    assert!(lost.unwrap_err().to_string().contains("Outcome unknown"));
    Ok(())
}

#[tokio::test]
async fn instruction_migration_does_not_overwrite_or_resurrect_owner_files() -> Result<()> {
    let (tmp, app, _) = setup().await?;
    let root = tmp.path().canonicalize()?;
    let path = app.home.join("agents.md");
    let db = app.db.lock();
    for existing in [None, Some("Existing file")] {
        db.execute("DELETE FROM instruction_settings", [])?;
        db.execute(
            "INSERT OR REPLACE INTO owner_instructions VALUES(1,'Earlier settings')",
            [],
        )?;
        if let Some(text) = existing {
            std::fs::write(&path, text)?;
        } else {
            std::fs::remove_file(&path)?;
        }
        guidance::init(&db, &root, true)?;
        assert_eq!(
            std::fs::read_to_string(&path)?,
            existing.unwrap_or("Earlier settings")
        );
        std::fs::remove_file(&path)?;
        guidance::init(&db, &root, true)?;
        assert!(!path.exists());
    }
    Ok(())
}

/// Subscribe before reading so a commit between the read and await wakes us.
async fn wait_for_run(app: &App, id: &str, done: impl Fn(&str) -> bool) -> Result<Run> {
    loop {
        let moved = app.moved.notified();
        let run = Run::get(&app.db.lock(), id)?;
        if done(&run.status) {
            return Ok(run);
        }
        moved.await;
    }
}

/// The shell connects after it starts and waits until the test drops its end.
fn held_command(tmp: &Path) -> Result<(tokio::net::UnixListener, String)> {
    let socket = tmp.join("job.sock");
    let gate = tokio::net::UnixListener::bind(&socket)?;
    let path = socket.to_string_lossy().replace('\'', "'\\''");
    Ok((gate, format!("/usr/bin/nc -dU '{path}'")))
}

/// Release the command while the database refuses writes, as on a full disk.
async fn finish_without_writes(
    app: &App,
    gate: tokio::net::UnixListener,
    blocked: impl FnOnce(),
) -> Result<()> {
    let (command, _) = tokio::time::timeout(Duration::from_secs(20), gate.accept()).await??;
    app.db.lock().pragma_update(None, "query_only", true)?;
    drop(command);
    tokio::time::timeout(Duration::from_secs(10), app.retrying_storage.notified())
        .await
        .context("No failed write to retry")?;
    blocked();
    app.db.lock().pragma_update(None, "query_only", false)?;
    Ok(())
}

#[tokio::test]
async fn a_run_settles_once_the_database_accepts_writes_again() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let (gate, command) = held_command(tmp.path())?;
    let script = json!([[{"name":"workspace","args":{"op":"bash","command":format!("{command}; echo done")}}]]);
    let args = json!({"thread":uuid(),"text":format!("fixture:{script}")});
    let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
    let run = Run::get(&app.db.lock(), required(&started, "run")?)?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    finish_without_writes(&app, gate, || {
        assert!(app.active.lock().contains_key(&run.id));
    })
    .await?;
    let stopped = wait_for_run(&app, &run.id, |status| status != "running");
    let run = tokio::time::timeout(Duration::from_secs(10), stopped)
        .await
        .context("The run kept its slot without a driver")??;
    assert_eq!(run.status, "failed");
    dispatch.abort();
    Ok(())
}

#[tokio::test]
async fn pausing_and_resuming_during_a_response_keeps_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let script = json!([["word ".repeat(60)]]);
    let args = json!({"thread":uuid(),"text":format!("fixture:{script}")});
    let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
    let run = json!({"run":required(&started, "run")?});
    let id = s(&run["run"]);
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    let answers = || {
        rows(
            &app.db.lock(),
            "SELECT json_quote(id) FROM events WHERE run=? AND kind='assistant'",
            [id],
        )
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let moved = app.moved.notified();
            if !answers()?.is_empty() {
                break;
            }
            moved.await;
        }
        for command in ["pause", "resume"] {
            commands::handle(&app, command, &run, &uuid()).await?;
        }
        wait_for_run(&app, id, |status| status == "completed").await?;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    dispatch.abort();
    assert_eq!(Run::get(&app.db.lock(), id)?.turns, 1);
    assert_eq!(answers()?.len(), 1);
    Ok(())
}

fn history(app: &App, r: &Run) -> Result<String> {
    let db = app.db.lock();
    Ok(json!(r.context(&db, &app.root)?.input()?).to_string())
}

#[tokio::test]
async fn calls_after_an_interrupted_one_return_to_the_model_after_a_restart() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let (turn, first) = (uuid(), uuid());
    let marker = r.cwd.join("second");
    let command =
        json!({"op":"bash","command":format!("touch '{}'", marker.display())}).to_string();
    let output = json!([
        {"type":"function_call","namespace":"helix","name":"workspace","arguments":command,"call_id":"one"},
        {"type":"function_call","namespace":"helix","name":"workspace","arguments":command,"call_id":"two"}
    ]);
    app.transaction(|db| {
        db.execute("INSERT INTO turns VALUES(?,?,1,?)", params![turn, r.id, output.to_string()])?;
        for (id, call, status) in [(first.clone(), "one", "executing"), (uuid(), "two", "pending")] {
            db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES(?,?,?,?,'workspace',?,1,?)",
                params![id, r.id, turn, call, command, status])?;
        }
        Ok(())
    })?;
    std::fs::create_dir_all(app.root.join("spool"))?;
    std::fs::write(app.root.join("spool").join(&first), "partial output")?;
    drop(app);

    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    let complete = wait_for_run(&app, &r.id, |status| status == "completed");
    tokio::time::timeout(Duration::from_secs(20), complete).await??;
    dispatch.abort();
    assert!(!marker.exists());
    let source = find(
        &app.db.lock(),
        "SELECT id FROM memory_blocks WHERE event_key=?",
        [&first],
    )?
    .context("Partial output was not saved")?;
    let seen = history(&app, &r)?;
    assert!(seen.contains("Interrupted by service restart") && seen.contains(&source));
    assert!(seen.contains("Not run. A service restart"));
    Ok(())
}
