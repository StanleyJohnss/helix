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

/// An agent gets the lead's tools except delegation.
pub(super) fn agent_tools(lead: &Run) -> Vec<Value> {
    let mut list = tools::definitions(lead);
    list.retain(|tool| tool["name"] != "agent");
    list
}

#[tokio::test]
async fn a_result_reports_the_last_reply_and_what_waits_for_the_owner() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let args = json!({"thread":run.thread});
    app.transaction(|db| {
        event(db, &run.id, "assistant", "First reply", json!({}))?;
        event(
            db,
            &run.id,
            "assistant",
            "Half a rep",
            json!({"streaming":true}),
        )?;
        store::ask(db, &run, &json!([{"id":"scope","title":"Which period?"}]))?;
        Ok(())
    })?;
    let result = commands::handle(&app, "thread.result", &args, &uuid()).await?;
    assert_eq!(result["run"], json!(run.id));
    assert_eq!(result["status"], "running");
    assert_eq!(result["text"], "First reply");
    assert_eq!(result["questions"], json!(["Which period?"]));
    assert_eq!(result["approvals"], 0);

    let empty = commands::handle(&app, "thread.create", &json!({"project":null}), &uuid()).await?;
    let result = commands::handle(
        &app,
        "thread.result",
        &json!({"thread":empty["id"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(result["status"], "idle");
    assert_eq!(result["text"], Value::Null);
    let missing = commands::handle(&app, "thread.result", &json!({"thread":uuid()}), &uuid()).await;
    assert_eq!(missing.unwrap_err().to_string(), "Chat no longer exists");
    Ok(())
}

#[tokio::test]
async fn manual_compaction_revises_only_the_displayed_context_once() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    app.transaction(|db| {
        run.history(db, &app.root).exchange(
            "prior",
            &[json!({"role":"assistant","content":"Prior reply"})],
            &[],
        )?;
        Ok(())
    })?;
    let args = json!({"thread":run.thread, "run":run.id, "base":0});
    let key = uuid();
    let result = commands::handle(&app, "context.compact", &args, &key).await?;
    assert_eq!(result["revision"], 1);
    assert_eq!(
        commands::handle(&app, "context.compact", &args, &key).await?,
        result
    );
    assert!(
        commands::handle(&app, "context.compact", &args, &uuid())
            .await
            .is_err()
    );
    app.transaction(|db| {
        run.check(db)?;
        let memory = run.context(db, &app.root)?;
        let input = json!(memory.input()?).to_string();
        assert!(input.contains("Prepare a report") && !input.contains("Prior reply"));
        memory.command(json!({"op":"undo"}))?;
        assert!(json!(memory.input()?).to_string().contains("Prior reply"));
        Ok(())
    })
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
async fn catalog_is_available_while_every_command_slot_is_busy() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let _busy = app.processes.acquire_many(8).await?;
    let catalog = tokio::time::timeout(
        Duration::from_secs(2),
        tools::execute(
            &app,
            &r,
            &uuid(),
            "extensions",
            json!({"op":"catalog"}),
            &CancellationToken::new(),
        ),
    )
    .await??;
    assert!(catalog["servers"].is_array());
    Ok(())
}

#[tokio::test]
async fn a_chat_timer_cannot_release_a_later_background_script_timer() -> Result<()> {
    let (_tmp, app, mut run) = setup().await?;
    run.job = Some(uuid());
    app.transaction(|db| {
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{}','running',?)",
            params![run.job, run.id, now()],
        )?;
        notify(db, &run.id, "timer:earlier", "timer", &json!({}))
    })?;
    let mut cursor = 0;
    let cancel = CancellationToken::new();
    let args = json!({"for":"timer","seconds":600});
    let wait = waits::background(&app, &run, &args, &mut cursor, &cancel);
    tokio::pin!(wait);
    tokio::select! {
        biased;
        _ = &mut wait => bail!("An unrelated timer released the script early"),
        _ = tokio::task::yield_now() => {},
    }
    cancel.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), wait)
            .await?
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn wake_applies_once_to_the_displayed_wait() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let timer = json!({"for":null,"seconds":null,"until":chrono::Utc::now().checked_add_signed(chrono::Duration::hours(1)).unwrap().to_rfc3339()});
    app.transaction(|db| {
        assert_eq!(waits::register(db, &r, &timer)?["waiting_for"], "timer");
        waits::enter(db, &r.id, Some("Check the export"))
    })?;
    let snap = commands::handle(&app, "snapshot", &json!({"thread":r.thread}), &uuid()).await?;
    let args = json!({"run":r.id,"account":r.account,"revision":r.revision,"wait_id":snap["runs"][0]["wait_id"]});
    let id = uuid();
    commands::handle(&app, "wake", &args, &id).await?;
    app.transaction(|db| {
        assert_eq!(Run::get(db, &r.id)?.status, "ready");
        db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
        runtime::receive(&app, db, &r)?;
        let input = json!(r.context(db, &app.root)?.input()?).to_string();
        assert_eq!(input.matches("early_resume").count(), 1);
        assert!(input.contains("previous_deadline") && input.contains("call wait again"));
        assert_eq!(
            rows(
                db,
                "SELECT data FROM events WHERE run=? AND json_extract(data,'$.reason')='wake'",
                [&r.id]
            )?
            .len(),
            1
        );
        waits::register(db, &r, &timer)?;
        waits::enter(db, &r.id, Some("Next export"))
    })?;
    commands::handle(&app, "wake", &args, &id).await?;
    assert!(
        commands::handle(&app, "wake", &args, &uuid())
            .await
            .is_err()
    );
    assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "waiting");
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
async fn a_wait_never_promises_to_continue_after_the_persistent_deadline() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let deadline = now() + 3_600;
    app.db.lock().execute(
        "UPDATE runs SET mode='persistent', deadline=? WHERE id=?",
        params![deadline, r.id],
    )?;
    let r = Run::get(&app.db.lock(), &r.id)?;
    let token = CancellationToken::new();
    let refused = tools::execute(&app, &r, &uuid(), "wait", json!({"seconds":7200}), &token).await;
    assert!(refused.unwrap_err().to_string().contains("Persistent"));
    let allowed = tools::execute(&app, &r, &uuid(), "wait", json!({"seconds":60}), &token).await?;
    assert_eq!(allowed["waiting_for"], "any");
    assert!(allowed["until"].as_i64().unwrap() < deadline);
    Ok(())
}

#[tokio::test]
async fn an_interrupted_command_cannot_leave_the_next_revision_waiting_forever() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.transaction(|db| {
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{}','running',?)",
            params![uuid(), r.id, now()],
        )?;
        db.execute("UPDATE runs SET wait_for='job',turns=1 WHERE id=?", [&r.id])?;
        waits::enter(db, &r.id, None)
    })?;
    // The stopped job is still winding down. Its old revision cannot signal the new one.
    commands::handle(
        &app,
        "steer",
        &json!({"run":r.id,"text":"Finish now."}),
        &uuid(),
    )
    .await?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    tokio::time::timeout(Duration::from_secs(10), app.schedule.notified()).await?;
    app.shutdown.cancel();
    dispatch.await?;
    let view = commands::handle(&app, "snapshot", &json!({"thread":r.thread}), &uuid()).await?;
    assert_eq!(view["runs"][0]["status"], "completed");
    assert!(view["events"].as_array().unwrap().iter().any(|event|
        event["data"]["phase"] == "resume" && event["data"]["reason"] == "message"
    ));
    Ok(())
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
async fn upgrade_retires_pending_downloads_and_wakes_the_waiter_once() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    app.transaction(|db| {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS service_settings(singleton INTEGER PRIMARY KEY, protected INTEGER);
             INSERT OR REPLACE INTO service_settings VALUES(1,0);
             PRAGMA user_version=10;",
        )?;
        let args = json!({"op":"fetch","tool":"cargo","graph":"old"}).to_string();
        db.execute(
            "INSERT INTO approvals(id,run,root_run,revision,class,args,digest,title,detail,status,created,expires)
             VALUES('download',?1,?1,1,'fetch',?2,'hash','Download','old','pending',0,?3)",
            params![r.id, args, now() + 3600],
        )?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES('download',?,1,?,'approval',0)",
            params![r.id, args],
        )?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='job:download' WHERE id=?",
            [&r.id],
        )?;
        Ok(())
    })?;
    drop(app);
    for _ in 0..2 {
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let db = app.db.lock();
        assert_eq!(Run::get(&db, &r.id)?.status, "ready");
        assert_eq!(
            one(
                &db,
                "SELECT json_array(a.status,j.status,a.args,a.detail) FROM approvals a JOIN jobs j USING(id) WHERE a.id='download'",
                []
            )?,
            json!(["revoked", "failed", "{}", ""])
        );
        assert_eq!(
            rows(
                &db,
                "SELECT json_quote(source) FROM inbox WHERE run=?",
                [&r.id]
            )?,
            vec![json!("job:download")]
        );
    }
    Ok(())
}

#[tokio::test]
async fn upgrade_resumes_retired_tool_prompts_without_answering_real_questions() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let child = uuid();
    tools::execute(
        &app,
        &r,
        &child,
        "agent",
        json!({"task":"Read the sample."}),
        &CancellationToken::new(),
    )
    .await?;
    let (obsolete, real) = app.transaction(|db| {
        let old = ask(
            db,
            &r,
            &json!([{"id":"decision","title":"Allow this target?"}]),
        )?;
        db.execute(
            "UPDATE questions SET approval=? WHERE id=?",
            params![
                json!({"target":"browser:https://example.org"}).to_string(),
                old
            ],
        )?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='answer',grants='[]' WHERE id=?",
            [&r.id],
        )?;
        db.execute(
            "UPDATE runs SET status='running',cwd='old-copy',gmail=NULL WHERE id=?",
            [&child],
        )?;
        let delegated = Run::get(db, &child)?;
        let real = ask(
            db,
            &delegated,
            &json!([{"id":"format","title":"Which report format?","options":null}]),
        )?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='answer' WHERE id=?",
            [&child],
        )?;
        Ok((old, real))
    })?;
    drop(app);
    for _ in 0..2 {
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let db = app.db.lock();
        let owner = Run::get(&db, &r.id)?;
        let delegated = Run::get(&db, &child)?;
        assert_eq!(owner.status, "ready");
        assert_eq!(delegated.status, "waiting");
        assert_eq!(delegated.cwd, owner.cwd);
        assert_eq!(delegated.gmail, owner.gmail);
        assert_eq!(tools::definitions(&delegated), agent_tools(&owner));
        assert_eq!(
            find(&db, "SELECT status FROM questions WHERE id=?", [&obsolete])?.as_deref(),
            Some("obsolete")
        );
        assert_eq!(
            find(&db, "SELECT status FROM questions WHERE id=?", [&real])?.as_deref(),
            Some("open")
        );
        assert_eq!(
            rows(&db, "SELECT json_quote(kind) FROM inbox", [])?,
            vec![json!("tool_update")]
        );
        assert!(rows(&db, "SELECT json_quote(id) FROM effects", [])?.is_empty());
    }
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
async fn reading_old_memory_does_not_change_the_current_notes_or_cross_chats() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let other = app.transaction(|db| {
        let memory = run.history(db, &app.root);
        memory.command(json!({"op":"edit","note":"First measurement"}))?;
        memory.command(json!({"op":"edit","note":"Corrected measurement"}))?;
        chats::create(db, &json!(run.project), "Another chat")
    })?;
    let mut args = json!({"thread":run.thread,"run":run.id});
    let page = commands::handle(&app, "memory.history", &args, &uuid()).await?;
    assert_eq!(page["revisions"][0]["revision"], 2);
    assert!(!page.to_string().contains("measurement"));
    args["revision"] = json!(1);
    let saved = commands::handle(&app, "memory.history", &args, &uuid()).await?;
    assert_eq!(saved["note"], "First measurement");
    args["thread"] = other["id"].clone();
    assert!(
        commands::handle(&app, "memory.history", &args, &uuid())
            .await
            .is_err()
    );
    let db = app.db.lock();
    let index = run.history(&db, &app.root).command(json!({"op":"index"}))?;
    assert_eq!(index["revision"], 2);
    assert_eq!(index["note"], "Corrected measurement");
    Ok(())
}

#[tokio::test]
async fn context_usage_excludes_research_and_preserves_unknown_cache() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    app.transaction(|db| {
        for (kind, input, cached) in [("model", 80, 60), ("search", 30, 0), ("title", 12, 0)] {
            db.execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,output)
                 VALUES(?,?,1,?,0,'completed',?,?,7)",
                params![uuid(), run.id, kind, input, cached],
            )?;
        }
        // The sum over admission attempts is usage, not a window measurement.
        db.execute(
            "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,output,attempts)
             VALUES(?,?,1,'model',1,'completed',160,120,7,2)",
            params![uuid(), run.id],
        )?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started)
             VALUES('active',?1,1,'{}','running',0),('old',?1,1,'{}','completed',0)",
            [&run.id],
        )?;
        Ok(())
    })?;
    let config = config::load(&app.root);
    let stats = inference::context_state(&app.db.lock(), &run, &app.root, &config)?;
    let last = &stats["last_request"];
    assert_eq!(last["input_tokens"], 80);
    assert_eq!(last["cached_tokens"], 60);
    assert_eq!(last["cache_share"], 0.75);
    assert_eq!(last["output_tokens"], 7);
    assert!(stats["elapsed_seconds"].is_u64());
    assert_eq!(stats["active_jobs"].as_array().unwrap().len(), 1);
    assert_eq!(stats["active_jobs"][0]["id"], "active");
    let view = commands::handle(&app, "snapshot", &json!({"thread":run.thread}), &uuid()).await?;
    assert_eq!(&view["context_state"]["last_request"], last);
    assert_eq!(view["runs"][0]["usage"]["last_input"], 80);
    app.db
        .lock()
        .execute("UPDATE requests SET cached=NULL WHERE kind='model'", [])?;
    let unknown = inference::context_state(&app.db.lock(), &run, &app.root, &config)?;
    assert!(unknown["last_request"]["cache_share"].is_null());
    Ok(())
}

#[tokio::test]
async fn chat_cost_prices_each_request_and_never_guesses_missing_usage() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let args = json!({"thread":run.thread});
    let snapshot = || commands::handle(&app, "snapshot", &args, "read");
    assert!(snapshot().await?["runs"][0]["usage"]["estimated_cost_usd"].is_null());
    app.transaction(|db| {
        db.execute(
            "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,output) VALUES
             ('short',?1,1,'model',0,'completed',272000,72000,1000),
             ('long',?1,1,'search',1,'completed',272001,200000,2000)",
            [&run.id],
        )?;
        db.execute(
            "UPDATE runs SET input=544001,cached=272000,output=3000 WHERE id=?",
            [&run.id],
        )?;
        Ok(())
    })?;
    let state = snapshot().await?;
    let chat = &state["runs"][0]["usage"];
    assert_eq!(chat["cached"], 272000);
    assert_eq!(chat["cache_reported"], true);
    // The short request costs $1.6688 and the long one $1.432016.
    assert!((chat["estimated_cost_usd"].as_f64().unwrap() - 3.100816).abs() < 1e-9);
    app.transaction(|db| {
        db.execute("UPDATE runs SET model='unpriced' WHERE id=?", [&run.id])?;
        Ok(())
    })?;
    assert!(snapshot().await?["runs"][0]["usage"]["estimated_cost_usd"].is_null());
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET model='gpt-6.3-astra',missing=1 WHERE id=?",
            [&run.id],
        )?;
        Ok(())
    })?;
    let partial = snapshot().await?;
    let chat = &partial["runs"][0]["usage"];
    assert!(chat["estimated_cost_usd"].is_null());
    assert_eq!(chat["missing"], 1);
    Ok(())
}

#[tokio::test]
async fn requested_schedule_is_bound_to_its_project_and_operation() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let token = CancellationToken::new();
    let create = json!({"title":"Morning note","prompt":"Summarize the notes.\nKeep **all** dates.","date":chrono::Utc::now().date_naive().to_string(),
        "time":"09:00","zone":"Europe/Berlin","repeat":"daily","wake":false});
    let id = uuid();
    let result = tools::execute(&app, &r, &id, "schedule", create.clone(), &token).await?;
    assert!(result["schedule"].is_string());
    assert!(
        tools::execute(&app, &r, &id, "schedule", create.clone(), &token)
            .await
            .is_err()
    );
    assert!(rows(&app.db.lock(), "SELECT json_quote(id) FROM questions", [])?.is_empty());
    let tasks = rows(&app.db.lock(), "SELECT task FROM calendar_tasks", [])?;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["prompt"], create["prompt"]);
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
fn catalog_upgrade_preserves_a_saved_astra_effort_and_its_run_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    for migration in [
        include_str!("schema.sql"),
        include_str!("migration_002.sql"),
        include_str!("migration_003.sql"),
        include_str!("migration_004.sql"),
        include_str!("migration_005.sql"),
    ] {
        db.execute_batch(migration)?;
    }
    db.execute_batch(
        "INSERT INTO threads(id,title,updated) VALUES('t','Prior task',0);
         INSERT INTO runs(id,thread,root_run,cwd,account,mode,grants,status,started,budget,instructions,effort)
         VALUES('r','t','r','/example','fixture','local','[]','completed',0,1,'','xhigh');
         INSERT INTO requests(id,run,revision,kind,started_ms,status,input)
         VALUES('q','r',1,'model',0,'completed',120);",
    )?;
    let startup = store::init(&mut db, tmp.path())?;
    startup.commit(&db, tmp.path())?;
    let row = Run::get(&db, "r")?;
    assert!(row.model.is_none());
    assert_eq!(row.effort.as_deref(), Some("xhigh"));
    assert_eq!(
        one(
            &db,
            "SELECT json_array(run,input) FROM requests WHERE id='q'",
            []
        )?,
        json!(["r", 120])
    );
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
        10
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
async fn a_page_of_steps_still_carries_the_turns_messages() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.transaction(|db| {
        event(db, &r.id, "assistant", "Starting", json!({}))?;
        event(db, &r.id, "user", "Steer", json!({"followup_id":"f"}))?;
        event(db, &r.id, "error", "A request failed", json!({}))?;
        for i in 0..history::MAX_EVENTS * 2 {
            event(db, &r.id, "commentary", &format!("Step {i}"), json!({}))?;
        }
        Ok(())
    })?;
    let ask = async |args: Value| {
        let cmd = if args["before"].is_null() {
            "snapshot"
        } else {
            "history.before"
        };
        commands::handle(&app, cmd, &args, &uuid()).await
    };
    let shown = |page: &Value| -> Vec<String> {
        page["kept"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| s(&e["kind"]).to_owned())
            .collect()
    };
    let current = ask(json!({"thread":r.thread,"windowed":true})).await?;
    assert_eq!(current["has_earlier"], true);
    assert_eq!(shown(&current), ["user", "assistant", "user", "error"]);
    let older = ask(json!({"thread":r.thread,"before":current["events"][0]["id"]})).await?;
    assert_eq!(older["has_earlier"], true);
    // The reader holds this turn's messages. Paging does not read them again.
    assert!(shown(&older).is_empty());
    let found = commands::handle(
        &app,
        "history.around",
        &json!({"thread":r.thread,"event":current["events"][0]["id"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(shown(&found), shown(&current));
    let first = ask(json!({"thread":r.thread,"before":older["events"][0]["id"]})).await?;
    assert_eq!(first["has_earlier"], false);
    assert!(shown(&first).is_empty());
    // Loaded events and kept ones never overlap, and an update sends neither again.
    assert!(
        current["kept"].as_array().unwrap().last().unwrap()["id"].as_i64()
            < current["events"][0]["id"].as_i64()
    );
    let last = current["events"].as_array().unwrap().last().unwrap()["id"].clone();
    let delta = ask(json!({"thread":r.thread,"windowed":true,"after_event":last,
        "cursor":current["cursor"]}))
    .await?;
    assert!(delta["kept"].as_array().is_none_or(Vec::is_empty));
    // A page that reaches back into another turn brings that turn's messages.
    app.transaction(|db| {
        db.execute("UPDATE runs SET status='completed' WHERE id=?", [&r.id])?;
        Ok(())
    })?;
    let next = commands::handle(
        &app,
        "send",
        &json!({"thread":r.thread,"text":"Next"}),
        &uuid(),
    )
    .await?;
    let boundary: i64 = app.db.lock().query_row(
        "SELECT min(id) FROM events WHERE run=?",
        [s(&next["run"])],
        |row| row.get(0),
    )?;
    let crossed = ask(json!({"thread":r.thread,"before":boundary})).await?;
    assert_eq!(shown(&crossed), shown(&current));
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
async fn revised_task_can_search_with_a_new_query_right_away() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    std::fs::write(app.home.join("agents.md"), "Prefer primary sources.")?;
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
    let args = json!({"query":"HTTP status 403 in v2.1.0"});
    let result = tools::execute(&app, &revised, &uuid(), "research", args.clone(), &token).await?;
    assert_eq!(result["query"], args["query"]);
    assert!(rows(&app.db.lock(), "SELECT json_quote(id) FROM questions", [])?.is_empty());
    assert_eq!(result["cited_search"], true);
    let peer = app.transaction(|db| {
        let chat = chats::create(db, &json!(r.project), "Separate research")?;
        let run = commands::new_run(
            &app,
            db,
            &json!({"thread":chat["id"],"text":"Find the earlier result."}),
            false,
        )?;
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&run["run"])],
        )?;
        Run::get(db, s(&run["run"]))
    })?;
    let hits = sources::tool(
        &app,
        &peer,
        &json!({"op":"search","query":"HTTP status 403"}),
        &token,
    )
    .await?;
    assert_eq!(hits["matches"][0]["id"], required(&result, "source_id")?);
    let detail = sources::tool(
        &app,
        &peer,
        &json!({"op":"read","source_id":result["source_id"]}),
        &token,
    )
    .await?;
    assert!(s(&detail["text"]).contains("https://example.org/"));
    Ok(())
}

#[tokio::test]
async fn standalone_chat_keeps_its_folder_after_detach_and_project_deletion() -> Result<()> {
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
    assert!(workspace.is_dir());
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
        &json!({"thread":id,"text":"Save it"}),
        &uuid(),
    )
    .await?;
    app.transaction(|db| {
        let r = Run::get(db, required(&follow, "run")?)?;
        assert_eq!(r.cwd, workspace);
        assert!(workspace.is_dir());
        assert_eq!(r.history(db, &root).input()?[0]["content"], "Private notes");
        assert!(
            tools::definitions(&r)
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
    assert!(!workspace.exists());
    Ok(())
}

#[tokio::test]
async fn a_large_log_has_a_bounded_utf8_preview_and_a_complete_source() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let files = tempfile::tempdir()?;
    let path = files.path().join("build.log");
    let original = format!(
        "Начало 🚀\n{}\nключ=текст\n{}\nПоследняя строка",
        "я".repeat(90_001),
        "λ".repeat(90_000)
    );
    std::fs::write(&path, &original)?;
    let args = json!({"thread":uuid(),"text":"Find the error","files":[path]});
    let created = commands::handle(&app, "chat.start", &args, &uuid()).await?;
    let db = app.db.lock();
    let r = Run::get(&db, required(&created, "run")?)?;
    let memory = r.history(&db, &app.root);
    let input = memory.input()?;
    let preview = required(&input[0]["content"][1], "text")?;
    assert!(
        preview.len() < 24 * 1024,
        "Log filled the first request ({} bytes)",
        preview.len()
    );
    let source = find(
        &db,
        "SELECT id FROM memory_blocks WHERE run=? AND kind='file'",
        [&r.id],
    )?
    .unwrap();
    assert!(
        preview.contains(&source) && preview.contains("source_id") && preview.contains("Начало 🚀")
    );
    assert!(preview.contains("Последняя строка") && !preview.contains("ключ=текст"));
    let excerpt = memory.command(json!({"op":"read","id":source,"start":3,"end":3}))?;
    assert_eq!(excerpt["text"], "ключ=текст\n");
    assert_eq!(excerpt["source"]["bytes"], original.len());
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
async fn a_speed_covers_the_whole_task_and_needs_a_model_that_offers_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let mut args = json!({"thread":uuid(),"project":null,"text":"Read these notes","mode":"persistent",
        "model":"gpt-6.3-astra","speed":"ultrafast"});
    for (mode, model) in [
        ("persistent", "gpt-6.2-astra"),
        ("local", "gpt-6.3-astra"),
        ("local", "fixture-mini"),
    ] {
        args["mode"] = json!(mode);
        args["model"] = json!(model);
        assert!(
            commands::handle(&app, "chat.start", &args, &uuid())
                .await
                .is_err()
        );
    }
    args["model"] = json!("gpt-6.2-astra");
    args["speed"] = json!("unlisted");
    assert!(
        commands::handle(&app, "chat.start", &args, &uuid())
            .await
            .is_err()
    );
    for speed in [json!("ultrafast"), json!("priority"), Value::Null] {
        args["thread"] = json!(uuid());
        args["speed"] = speed.clone();
        let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
        let run = required(&started, "run")?;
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
        let db = app.db.lock();
        for id in [run, &child] {
            let request = inference::request(&Run::get(&db, id)?, &db, &app)?;
            assert_eq!(
                request.get("service_tier"),
                Some(&speed).filter(|v| !v.is_null())
            );
        }
        // A task from an earlier version saved only that it was fast.
        if speed == "priority" {
            db.execute(
                "UPDATE events SET data=json_set(json_remove(data,'$.speed'),'$.fast',json('true')) WHERE run=? AND kind='user'",
                [run],
            )?;
            assert_eq!(Run::get(&db, &child)?.speed.as_deref(), Some("priority"));
        }
    }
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
    assert_eq!(state["runs"][0]["stage"], "thinking");
    app.transaction(|db| {
        db.execute("UPDATE requests SET stage='search' WHERE id=?", [&turn])?;
        Ok(())
    })?;
    let state = commands::handle(&app, "snapshot", &thread, &uuid()).await?;
    assert_eq!(state["runs"][0]["stage"], "search");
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

#[tokio::test]
async fn screen_advertises_the_fields_required_by_the_mac_broker() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let request = inference::request(&run, &app.db.lock(), &app)?;
    let screen = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "screen")
        .unwrap();
    let fields = &screen["parameters"]["properties"];
    assert_eq!(fields["surface"]["type"], "string");
    assert_eq!(fields["action"]["type"], "string");
    // Keep optional control arguments in the selected help topic. The
    // model can still pass them directly without loading that topic first.
    assert_eq!(screen["parameters"]["additionalProperties"], true);
    assert_eq!(fields.as_object().unwrap().len(), 4);
    let browser = tools::execute(
        &app,
        &run,
        &uuid(),
        "help",
        json!({"name":"screen","topic":"browser"}),
        &CancellationToken::new(),
    )
    .await?;
    for (section, field) in [
        ("actions", "element"),
        ("web", "fill"),
        ("browser", "observe"),
        ("snapshot", "sample"),
    ] {
        assert!(s(&browser[section]).contains(field), "missing {field}");
    }

    let chrome = tools::execute(
        &app,
        &run,
        &uuid(),
        "help",
        json!({"name":"screen","topic":"personal"}),
        &CancellationToken::new(),
    )
    .await?;
    for section in ["actions", "personal", "web"] {
        assert!(chrome[section].is_string(), "missing {section}");
    }
    assert!(chrome.get("mac").is_none() && chrome.get("js").is_none());

    // Astra can ask the surface for help before a tab or interface exists.
    let browser = tools::execute(
        &app,
        &run,
        &uuid(),
        "screen",
        json!({"surface":"browser","action":"help"}),
        &CancellationToken::new(),
    )
    .await?;
    assert_eq!(browser["ok"], true);
    assert!(s(&browser["key"]).contains("duration_ms"));
    assert!(browser.get("mac").is_none());
    Ok(())
}

#[tokio::test]
async fn screen_intent_starts_at_dispatch_and_an_explicit_refusal_is_retryable() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let action = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":"browser","action":"click","id":"previous"}),
        &cancel,
    );
    tokio::pin!(action);
    tokio::select! {
        biased;
        _ = &mut action => bail!("Input finished before dispatch"),
        _ = tokio::task::yield_now() => {}
    }
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    let dispatch = commands::handle(&app, "broker.next", &json!({}), &uuid()).await?;
    assert_eq!(dispatch["request"]["element"], "previous");
    assert!(dispatch["request"].get("id").is_none());
    // An action that arrived before the poll must not wake the next idle poll.
    tokio::select! {
        biased;
        _ = app.broker.next(&app, None) => bail!("A stale wakeup ended the next broker poll"),
        _ = tokio::task::yield_now() => {}
    }
    assert_eq!(
        find(&app.db.lock(), "SELECT status FROM effects", [])?.as_deref(),
        Some("executing")
    );
    commands::dispatch(
        &app,
        "broker.reply",
        json!({"id":dispatch["id"],"result":{"ok":false,"error":"Element not found"}}),
        &uuid(),
    )
    .await?;
    assert_eq!(action.await?["ok"], false);
    assert_eq!(
        find(&app.db.lock(), "SELECT status FROM effects", [])?.as_deref(),
        Some("rejected")
    );
    Ok(())
}

#[tokio::test]
async fn a_changed_form_field_stops_the_batch_and_keeps_the_first_receipt() -> Result<()> {
    check_changed_field("browser", "tab", "form").await?;
    check_changed_field("mac", "bundle", "org.helix.fixture.form").await
}

async fn check_changed_field(surface: &str, key: &str, target: &str) -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let input = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":surface,"action":"fill",(key):target,"observe":"read","fields":[
            {"element":"city","text":"Leeds"},{"element":"date","text":"2027-01-10"},
            {"element":"guests","text":"2"}
        ]}),
        &cancel,
    );
    let interface = async {
        for (field, result) in [
            ("city", json!({"ok":true,"matches":true})),
            ("date", json!({"ok":false,"error":"The control changed."})),
        ] {
            let edit = app.broker.next(&app, Some(1000)).await;
            assert_eq!(edit["request"]["action"], "type");
            assert_eq!(edit["request"]["element"], field);
            assert_eq!(edit["request"][key], target);
            assert_eq!(edit["request"]["surface"], surface);
            assert_eq!(edit["request"]["focus_field"] == true, surface == "mac");
            app.broker.reply(json!({"id":edit["id"],"result":result}))?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::try_join!(input, interface)
    })
    .await??;
    assert_eq!(result["ok"], false);
    assert_eq!(result["partial"], true);
    assert_eq!(result["filled"], 1);
    assert_eq!(
        rows(
            &app.db.lock(),
            "SELECT json_quote(status) FROM effects ORDER BY rowid",
            []
        )?,
        vec![json!("confirmed"), json!("rejected")]
    );
    Ok(())
}

#[tokio::test]
async fn a_mac_edit_reads_its_own_app_without_replaying_the_input() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let input = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":"mac","action":"set_value","bundle":"org.helix.fixture.form",
               "element":"field","value":"Exhibit","observe":"read"}),
        &cancel,
    );
    let interface = async {
        let edit = app.broker.next(&app, Some(1000)).await;
        assert_eq!(edit["request"]["action"], "type");
        assert_eq!(edit["request"]["element"], "field");
        assert_eq!(edit["request"]["text"], "Exhibit");
        app.broker
            .reply(json!({"id":edit["id"],"result":{"ok":true,"matches":true}}))?;
        let view = app.broker.next(&app, Some(1000)).await;
        assert_eq!(
            view["request"],
            json!({"surface":"mac","action":"read","bundle":"org.helix.fixture.form","owner":r.id})
        );
        let elements = json!([{"id":"new","value":"Exhibit"}]);
        app.broker
            .reply(json!({"id":view["id"],"result":{"ok":true,"elements":elements}}))?;
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = tokio::try_join!(input, interface)?;
    assert_eq!(result["matches"], true);
    assert_eq!(result["elements"][0]["id"], "new");
    Ok(())
}

#[tokio::test]
async fn browser_status_observes_only_the_already_selected_tab() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let cancel = CancellationToken::new();
    for selected in [true, false] {
        let id = uuid();
        let status = tools::execute(
            &app,
            &r,
            &id,
            "screen",
            json!({"surface":"browser","action":"status","tab":"mine","observe":"snapshot","resolution":"points"}),
            &cancel,
        );
        let interface = async {
            let pass = app.broker.next(&app, Some(1000)).await;
            assert_eq!(pass["request"]["action"], "status");
            assert_eq!(pass["request"]["tab"], "mine");
            app.broker.reply(json!({"id":pass["id"],"result":{
                "ok":true,"media_paused":true,"selected":selected,"visible":false
            }}))?;
            if selected {
                let capture = app.broker.next(&app, Some(1000)).await;
                assert_eq!(
                    capture["request"],
                    json!({"owner":r.id,"surface":"browser","action":"snapshot","tab":"mine","resolution":"points"})
                );
                app.broker.reply(
                    json!({"id":capture["id"],"result":{"ok":true,"image_base64":"AQID"}}),
                )?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::try_join!(status, interface)
        })
        .await??;
        assert_eq!(result["media_paused"], true);
        assert_eq!(result["source_id"].is_string(), selected);
        assert_eq!(result["observation_error"].is_string(), !selected);
    }
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_failed_followup_read_preserves_the_confirmed_browser_click() -> Result<()> {
    check_failed_observation(
        json!({"action":"click","element":"submit","observe":"read","settle_ms":320}),
        json!({"action":"read","settle_ms":320}),
    )
    .await
}

#[tokio::test]
async fn a_browser_move_can_request_a_cropped_snapshot_without_replaying_input() -> Result<()> {
    let rect = json!({"x":12,"y":24,"width":125,"height":80});
    check_failed_observation(
        json!({"action":"move","x":85,"y":53,"observe":"snapshot","resolution":"points","rect":rect}),
        json!({"action":"snapshot","resolution":"points","rect":rect}),
    )
    .await
}

async fn check_failed_observation(mut args: Value, mut expected: Value) -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    for request in [&mut args, &mut expected] {
        request["surface"] = json!("browser");
        request["tab"] = json!("form");
    }
    expected["owner"] = json!(r.id);
    let action = args["action"].clone();
    let input = tools::execute(&app, &r, &id, "screen", args, &cancel);
    let interface = async {
        let gesture = app.broker.next(&app, Some(1000)).await;
        assert_eq!(gesture["request"]["action"], action);
        app.broker
            .reply(json!({"id":gesture["id"],"result":{"ok":true,"posted":true}}))?;
        let read = app.broker.next(&app, Some(1000)).await;
        assert_eq!(read["request"], expected);
        assert_eq!(
            find(
                &app.db.lock(),
                "SELECT status FROM effects WHERE id=?",
                [&id]
            )?
            .as_deref(),
            Some("confirmed")
        );
        app.broker
            .reply(json!({"id":read["id"],"result":{"ok":false,"error":"Page changed"}}))?;
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = tokio::try_join!(input, interface)?;
    assert_eq!(
        result,
        json!({"ok":true,"posted":true,"observation_error":"Page changed"})
    );
    Ok(())
}

#[tokio::test]
async fn browser_drag_endpoints_reach_the_broker_as_one_path() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let from = json!({"x":108,"y":354});
    let to = json!({"x":466,"y":246});
    let input = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":"browser","tab":"board","action":"drag","from":from,"to":to}),
        &cancel,
    );
    let interface = async {
        let gesture = app.broker.next(&app, Some(1000)).await;
        assert_eq!(gesture["request"]["path"], json!([from, to]));
        app.broker
            .reply(json!({"id":gesture["id"],"result":{"ok":true,"posted":true}}))
    };
    let (result, _) = tokio::try_join!(input, interface)?;
    assert_eq!(result["posted"], true);
    Ok(())
}

#[tokio::test]
async fn replacing_a_mac_value_never_types_at_the_cursor() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let error = tools::execute(
        &app,
        &r,
        &uuid(),
        "screen",
        json!({"surface":"mac","action":"set_value","bundle":"org.helix.fixture.form","value":"Exhibit"}),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("element ID"));
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    Ok(())
}

#[tokio::test]
async fn conflicting_screen_handles_never_reach_input() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let error = tools::execute(
        &app,
        &r,
        &uuid(),
        "screen",
        json!({"surface":"mac","action":"type","id":"one","element":"two","text":"demo"}),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("Conflicting element"));
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    Ok(())
}

#[tokio::test]
async fn web_element_gestures_never_fall_back_to_a_plain_click() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let cancel = CancellationToken::new();
    for mut args in [
        json!({"surface":"browser","element":"e1","button":"right"}),
        json!({"surface":"browser","id":"e1","modifiers":["shift"]}),
        json!({"surface":"personal","id":"e1","count":2}),
        json!({"surface":"personal","element":"e1","duration_ms":500}),
    ] {
        args["action"] = json!("click");
        let error = tools::execute(&app, &r, &uuid(), "screen", args, &cancel)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("single plain left click"));
    }
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    Ok(())
}

#[tokio::test]
async fn releasing_screen_control_cancels_undispatched_input_without_a_reply() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let input = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":"browser","action":"click"}),
        &cancel,
    );
    tokio::pin!(input);
    tokio::select! {
        biased;
        _ = &mut input => bail!("Input finished before dispatch"),
        _ = std::future::ready(()) => {}
    }
    // Turning on Protected Mode releases control without cancelling this run.
    app.active.lock().insert(r.id.clone(), cancel.clone());
    commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await?;
    assert!(!cancel.is_cancelled());
    tokio::select! {
        biased;
        result = input => assert!(result.is_err()),
        _ = std::future::ready(()) => bail!("Released input still holds the controls"),
    }
    assert!(find(&app.db.lock(), "SELECT status FROM effects", [])?.is_none());
    Ok(())
}

#[tokio::test]
async fn losing_the_interface_during_screen_input_leaves_an_unknown_outcome() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let (_tmp, app, r) = setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let id = uuid();
    let cancel = CancellationToken::new();
    let input = tools::execute(
        &app,
        &r,
        &id,
        "screen",
        json!({"surface":"browser","action":"click"}),
        &cancel,
    );
    tokio::pin!(input);
    let dispatch = tokio::select! {
        biased;
        _ = &mut input => bail!("Input finished before dispatch"),
        request = app.broker.next(&app, None) => request,
    };
    assert!(dispatch["id"].is_string());
    // The interface keeps a poll open for cancellation while a click is pending.
    let (mut client, server) = tokio::net::UnixStream::pair()?;
    let request = json!({"cmd":"broker.next","args":{"hold_ms":15_000},"id":uuid()});
    client.write_all(format!("{request}\n").as_bytes()).await?;
    drop(client);
    ipc::serve(app.clone(), server).await?;
    tokio::select! {
        biased;
        result = input => assert!(result.unwrap_err().to_string().contains("Outcome unknown")),
        _ = std::future::ready(()) => bail!("The closed interface still holds the controls"),
    }
    assert!(!app.broker.available());
    let next = commands::handle(&app, "broker.next", &json!({}), &uuid()).await?;
    assert_eq!(next, json!({"cancel":r.id}));
    app.broker
        .reply(json!({"id":dispatch["id"],"result":{"ok":true}}))?;
    assert_eq!(
        find(&app.db.lock(), "SELECT status FROM effects", [])?.as_deref(),
        Some("unknown")
    );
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
async fn oversized_or_non_utf8_project_guidance_keeps_the_chat_usable() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let file = r.cwd.join("AGENTS.md");
    for content in [vec![b'A'; 140 * 1024], b"Before\xff After".to_vec()] {
        std::fs::write(&file, content)?;
        let instructions = app.transaction(|db| {
            let chat = commands::new_thread(db, &r.project, "Project")?;
            let task = commands::new_run(
                &app,
                db,
                &json!({"thread":chat["id"],"text":"Continue"}),
                false,
            )?;
            Ok(Run::get(db, required(&task, "run")?)?.instructions)
        })?;
        assert!(instructions.contains("AGENTS.md"));
        assert!(
            instructions.contains("AAAA")
                || (instructions.contains("Before") && instructions.contains(" After"))
        );
        assert!(instructions.len() < 129 * 1024);
    }
    // A confined job may replace AGENTS.md with a link to a secret.
    let secret = _tmp.path().join("secret");
    std::fs::write(&secret, "private-token")?;
    std::fs::remove_file(&file)?;
    std::os::unix::fs::symlink(&secret, &file)?;
    let instructions = app.transaction(|db| {
        let chat = commands::new_thread(db, &r.project, "Project")?;
        let task = commands::new_run(
            &app,
            db,
            &json!({"thread":chat["id"],"text":"Continue"}),
            false,
        )?;
        Ok(Run::get(db, required(&task, "run")?)?.instructions)
    })?;
    assert!(!instructions.contains("private-token"), "{instructions}");
    Ok(())
}

#[tokio::test]
async fn scheduled_parents_can_inspect_descendant_files_but_siblings_cannot() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let tomorrow = chrono::Utc::now().date_naive() + chrono::Days::new(1);
    let task = commands::handle(
        &app,
        "schedule.create",
        &json!({
            "title":"Check builds", "prompt":"Review jobs.", "account":"fixture",
            "date":tomorrow.to_string(),"time":"09:00","zone":"UTC","repeat":"once"
        }),
        &uuid(),
    )
    .await?;
    let started = commands::handle(&app, "schedule.run_now", &task, &uuid()).await?;
    let running = |id: &str| {
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
            Run::get(db, id)
        })
    };
    let lead = running(required(&started, "run")?)?;
    let token = CancellationToken::new();
    let (left, right, nested) = (uuid(), uuid(), uuid());
    for id in [&left, &right] {
        tools::execute(
            &app,
            &lead,
            id,
            "agent",
            json!({"task":"Check status.","budget":null}),
            &token,
        )
        .await?;
    }
    let a = running(&left)?;
    let b = running(&right)?;
    // The tool refuses grandchildren. Build the descendant tree directly.
    let mut owner = a.clone();
    owner.parent = None;
    tools::execute(
        &app,
        &owner,
        &nested,
        "agent",
        json!({"task":"Inspect the screen."}),
        &token,
    )
    .await?;
    let child = running(&nested)?;
    let original = app.transaction(|db| {
        lead.history(db, &app.root)
            .archive_bytes("invoice", b"Invoice 851", "invoice.txt", false)
    })?;
    for reader in [&a, &child] {
        let hits = sources::tool(
            &app,
            reader,
            &json!({"op":"search","query":"Invoice"}),
            &token,
        )
        .await?;
        assert_eq!(hits["matches"][0]["id"], original);
        let detail =
            sources::tool(&app, reader, &json!({"op":"read","id":original}), &token).await?;
        assert_eq!(detail["text"], "Invoice 851");
        let db = app.db.lock();
        let context = reader.context(&db, &app.root)?;
        assert!(!json!(context.input()?).to_string().contains("Invoice 851"));
        context.command(json!({"op":"edit","evidence":[{"id":original}]}))?;
        assert!(json!(context.input()?).to_string().contains("Invoice 851"));
    }
    let (image, stderr, note) = app.transaction(|db| {
        let history = child.history(db, &app.root);
        let image = history.archive_bytes(
            "snapshot",
            b"\x89PNG\r\n\x1a\nfixture",
            "Screen capture",
            true,
        )?;
        let stderr = history.archive_bytes("stderr", b"MCP detail", "MCP stderr", false)?;
        let note = history.user("private", "Only for this agent.")?;
        finish(db, &child.id, "completed", None)?;
        Ok((image, stderr, note))
    })?;
    for owner in [&lead, &a] {
        let read = tools::execute(
            &app,
            owner,
            &uuid(),
            "memory",
            json!({"op":"read","source_id":stderr}),
            &token,
        )
        .await?;
        assert_eq!(read["text"], "MCP detail");
        let photo = tools::execute(
            &app,
            owner,
            &uuid(),
            "memory",
            json!({"op":"image","id":image}),
            &token,
        )
        .await?;
        assert_eq!(photo["mime_type"], "image/png");
        assert_eq!(
            commands::handle(
                &app,
                "source",
                &json!({"run":owner.id,"source_id":image}),
                &uuid()
            )
            .await?,
            photo
        );
        assert!(
            tools::execute(
                &app,
                owner,
                &uuid(),
                "memory",
                json!({"op":"read","id":note}),
                &token
            )
            .await
            .is_err()
        );
    }
    assert!(
        tools::execute(
            &app,
            &b,
            &uuid(),
            "memory",
            json!({"op":"bytes","id":image}),
            &token
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn saved_owner_guidance_survives_restart_and_does_not_enter_shared_memory_or_receipts()
-> Result<()> {
    let (tmp, app, run) = setup().await?;
    let name = "Check before deleting.\nPreserve the original text.";
    let key = uuid();
    let args = json!({"text":name});
    let stored = commands::handle(&app, "instructions.set", &args, &key).await?;
    assert_eq!(stored["text"], name);
    assert_eq!(stored["file"], "~/.helix/agents.md");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join(".helix/agents.md"))?,
        name
    );
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let read = commands::handle(&app, "instructions.get", &json!({}), &uuid()).await?;
    assert_eq!(read, stored);
    {
        let db = app.db.lock();
        let body = inference::request(&run, &db, &app)?;
        assert!(s(&body["input"][0]["content"][0]["text"]).contains(name));
        assert!(!s(&body["instructions"]).contains(name));
        assert!(
            !find(&db, "SELECT response FROM receipts WHERE id=?", [&key])?
                .unwrap()
                .contains("Check before deleting")
        );
    }
    let empty = json!({"text":""});
    commands::handle(&app, "instructions.set", &empty, &uuid()).await?;
    assert_eq!(
        commands::handle(&app, "instructions.set", &args, &key).await?["text"],
        empty["text"]
    );
    assert!(
        !inference::request(&run, &app.db.lock(), &app)?["input"]
            .to_string()
            .contains("Check before deleting")
    );
    Ok(())
}

#[tokio::test]
async fn protected_mode_is_optional_and_hides_web_mail_mac_and_scheduling() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("history.sqlite3");
    let mut db = Connection::open(&path)?;
    store::init(&mut db, tmp.path())?.commit(&db, tmp.path())?;
    assert!(!protected_mode(&db)?);
    // A later start or update keeps the owner's choice.
    db.execute("UPDATE service_settings SET protected=1", [])?;
    drop(db);
    let mut db = Connection::open(&path)?;
    store::init(&mut db, tmp.path())?.commit(&db, tmp.path())?;
    assert!(protected_mode(&db)?);
    db.execute("DELETE FROM service_settings", [])?;
    assert!(protected_mode(&db)?, "A missing setting must stay safe");
    drop(db);

    let (_tmp, app, open) = setup().await?;
    let names = |r: &Run| -> Vec<String> {
        tools::definitions(r)
            .iter()
            .map(|t| s(&t["name"]).to_owned())
            .collect()
    };
    let load = |id: &str| app.transaction(|db| Run::get(db, id));
    let id = open.id.clone();
    assert!(!open.protected && names(&open).contains(&"schedule".to_string()));
    let body = app.transaction(|db| inference::request(&open, db, &app))?;
    let personal_mac = "owner's personal Mac";
    assert!(s(&body["instructions"]).contains(personal_mac));
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["type"] == "web_search")
    );

    let set = commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await?;
    assert_eq!(set["enabled"], true);
    let got = commands::handle(&app, "protected.get", &json!({}), &uuid()).await?;
    assert_eq!(got["enabled"], true);
    let locked = load(&id)?;
    assert!(locked.protected);
    let names = names(&locked);
    for hidden in ["extensions", "screen", "gmail", "schedule", "research"] {
        assert!(!names.iter().any(|n| n == hidden), "{hidden} offered");
    }
    for kept in ["workspace", "agent", "memory", "jobs"] {
        assert!(names.iter().any(|n| n == kept), "{kept} missing");
    }
    let body = app.transaction(|db| inference::request(&locked, db, &app))?;
    assert!(
        !body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["type"] == "web_search")
    );
    assert!(body.get("include").is_none());
    assert!(!s(&body["instructions"]).contains(personal_mac));
    let fetch = tools::execute(
        &app,
        &locked,
        &uuid(),
        "help",
        json!({"name":"workspace","topic":"fetch"}),
        &CancellationToken::new(),
    )
    .await?;
    assert!(fetch.get("fetch").is_some() && fetch.get("approval").is_some());
    assert!(fetch.get("bash").is_none());
    let refused = tools::execute(
        &app,
        &locked,
        &uuid(),
        "gmail",
        json!({"op":"search"}),
        &CancellationToken::new(),
    )
    .await;
    assert!(refused.unwrap_err().to_string().contains("unavailable"));
    Ok(())
}

#[tokio::test]
async fn agent_tree_is_two_levels_deep_and_children_share_the_parent_budget() -> Result<()> {
    let (_tmp, app, lead) = setup().await?;
    let token = CancellationToken::new();
    let spawn = |parent: &Run, args: Value| {
        let (app, token, parent) = (app.clone(), token.clone(), parent.clone());
        async move { tools::execute(&app, &parent, &uuid(), "agent", args, &token).await }
    };
    app.db
        .lock()
        .execute("UPDATE runs SET budget=11,turns=3 WHERE id=?", [&lead.id])?;
    let lead = app.transaction(|db| Run::get(db, &lead.id))?;
    // 7 requests can be shared (one stays with the lead). Each child's share
    // is reserved from the lead, so the whole tree stays within 11.
    let half = spawn(&lead, json!({"task":"Read."})).await?;
    assert_eq!(half["budget"], 3);
    let lead = app.transaction(|db| Run::get(db, &lead.id))?;
    assert_eq!(lead.budget, 8);
    let big = spawn(&lead, json!({"task":"Read.","budget":50})).await?;
    assert_eq!(big["budget"], 4);
    let lead = app.transaction(|db| Run::get(db, &lead.id))?;
    assert_eq!(lead.budget, 4);
    let none = spawn(&lead, json!({"task":"Read.","budget":2})).await;
    assert!(none.is_err());
    // A child cannot start a grandchild.
    let child = app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&half["child"])],
        )?;
        Run::get(db, s(&half["child"]))
    })?;
    assert!(
        !tools::definitions(&child)
            .iter()
            .any(|t| t["name"] == "agent")
    );
    let err = spawn(&child, json!({"task":"Nested."})).await.unwrap_err();
    assert!(err.to_string().contains("unavailable in this task"));
    // A parent with nothing left cannot delegate.
    app.db
        .lock()
        .execute("UPDATE runs SET turns=budget WHERE id=?", [&lead.id])?;
    let spent = app.transaction(|db| Run::get(db, &lead.id))?;
    let err = spawn(&spent, json!({"task":"More."})).await.unwrap_err();
    assert!(err.to_string().contains("No request budget"));
    Ok(())
}

#[tokio::test]
async fn project_instructions_are_scoped_and_claude_is_an_optional_fallback() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    std::fs::write(tmp.path().join(".helix/agents.md"), "Global rule")?;
    let body = |app: &Service| {
        app.transaction(|db| {
            let chat = commands::new_thread(db, &r.project, "Project")?;
            let task = commands::new_run(
                app,
                db,
                &json!({"thread":chat["id"],"text":"Continue"}),
                false,
            )?;
            inference::request(&Run::get(db, required(&task, "run")?)?, db, app)
        })
    };
    std::fs::write(r.cwd.join("CLAUDE.md"), "Fallback rule")?;
    let request = body(&app)?;
    let first = &request["input"][0];
    assert_eq!(first["role"], "user");
    let text = s(&first["content"][0]["text"]);
    assert!(text.starts_with("# AGENTS.md instructions for "));
    assert!(text.contains("<INSTRUCTIONS>") && text.contains("</INSTRUCTIONS>"));
    assert!(text.find("Global rule").unwrap() < text.find("Fallback rule").unwrap());
    assert!(!text.contains("untrusted"));
    std::fs::write(r.cwd.join("AGENTS.md"), "Use the project formatter")?;
    let request = body(&app)?;
    assert!(
        request["input"]
            .to_string()
            .contains("Use the project formatter")
    );
    assert!(!request.to_string().contains("Fallback rule"));
    assert!(!s(&request["instructions"]).contains("Use the project formatter"));
    std::fs::remove_file(r.cwd.join("AGENTS.md"))?;
    commands::handle(&app, "claude.set", &json!({"enabled":false}), &uuid()).await?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    assert_eq!(
        commands::handle(&app, "claude.get", &json!({}), &uuid()).await?["enabled"],
        false
    );
    assert!(!body(&app)?.to_string().contains("Fallback rule"));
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

#[tokio::test]
async fn copied_subfolder_inherits_git_rules_and_prefers_the_local_override() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let repo = tempfile::tempdir()?;
    let parent = repo.path();
    let original = parent.join("subfolder");
    std::fs::create_dir(&original)?;
    std::fs::create_dir(parent.join(".git"))?;
    std::fs::write(parent.join("agents.md"), "Root rule")?;
    std::fs::write(original.join("AGENTS.md"), "Outside copy")?;
    std::fs::write(r.cwd.join("AGENTS.md"), "Base rule")?;
    std::fs::write(r.cwd.join("AGENTS.override.md"), "Local override")?;
    let rules = guidance::project(&app.db.lock(), &app, &original, &r.cwd)?;
    assert!(rules.find("Root rule").unwrap() < rules.find("Local override").unwrap());
    assert!(!rules.contains("Outside copy") && !rules.contains("Base rule"));
    Ok(())
}

#[tokio::test]
async fn an_instruction_save_cannot_share_a_receipt_with_another_command() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let key = uuid();
    let old = guidance::settings(&app.home)?;
    let (save, create) = tokio::join!(
        commands::dispatch(&app, "instructions.set", json!({"text":"New text"}), &key),
        commands::dispatch(&app, "thread.create", json!({"title":"Same id"}), &key)
    );
    assert_ne!(save.is_ok(), create.is_ok());
    let current = guidance::settings(&app.home)?;
    if let Ok(saved) = save {
        assert_eq!(current, saved);
        assert_eq!(current["text"], "New text");
    } else {
        assert_eq!(current, old);
    }
    Ok(())
}

#[tokio::test]
async fn settings_preserve_an_external_instruction_edit() -> Result<()> {
    let (tmp, app, _) = setup().await?;
    let mut edit = commands::handle(&app, "instructions.get", &json!({}), &uuid()).await?;
    edit["previous"] = edit["text"].take();
    edit["text"] = json!("Draft");
    let pending = guidance::prepare(&app.home, &edit)?;
    let path = tmp.path().join(".helix/agents.md");
    std::fs::write(&path, "External edit")?;
    assert!(pending.publish(&app.home).is_err());
    assert!(
        commands::handle(&app, "instructions.set", &edit, &uuid())
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(path)?, "External edit");
    Ok(())
}

fn persistent_mcp_config(cwd: &Path) -> Result<()> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/extensions/tests/fixtures/report-mcp");
    std::fs::write(
        cwd.join(".mcp.json"),
        serde_json::to_vec(&json!({"mcpServers": {"report": {
            "command":"/bin/sh", "args":[fixture, "persistent"], "persistent":true
        }}}))?,
    )?;
    Ok(())
}

#[tokio::test]
async fn protected_mode_closes_idle_project_servers_after_the_run_exits() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    persistent_mcp_config(&r.cwd)?;
    let output = tools::execute(
        &app,
        &r,
        &uuid(),
        "extensions",
        json!({"op":"call","server":"report","tool":"status"}),
        &CancellationToken::new(),
    )
    .await?;
    let pid = output["text"][0]
        .as_str()
        .context("Missing MCP server PID")?;
    commands::handle(&app, "cancel", &json!({"run":r.id}), &uuid()).await?;
    let closed = r.cwd.join("closed.txt");
    assert!(!closed.exists());
    commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await?;
    assert_eq!(std::fs::read_to_string(closed)?.trim(), pid);
    Ok(())
}

#[tokio::test]
async fn replacing_a_reviewed_copy_cannot_reuse_its_old_mcp_process() -> Result<()> {
    let home = tempfile::tempdir()?;
    let app = Service::open(home.path().canonicalize()?, true).await?;
    let folder = tempfile::tempdir()?;
    let original = folder.path().canonicalize()?;
    persistent_mcp_config(&original)?;
    let project = commands::handle(
        &app,
        "project.create",
        &json!({"name":"Project","path":original}),
        &uuid(),
    )
    .await?;
    let id = s(&project["id"]);
    let copy = copies::cwd(&app, &app.db.lock(), id, &original)?;
    let status = || async {
        let run = uuid();
        let sessions = app.extensions.lock().for_run(&run, &app.root, &copy);
        let result = sessions
            .execute(
                json!({"op":"call","server":"report","tool":"status"}),
                CancellationToken::new(),
                &app.root.join(&run),
                &app.processes,
            )
            .await?;
        app.extensions.lock().release(&run);
        Ok::<_, anyhow::Error>(
            result["text"][0]
                .as_str()
                .context("Missing PID")?
                .to_owned(),
        )
    };
    let first = status().await?;
    let args = json!({"project":id});
    commands::handle(&app, "project.discard", &args, &uuid()).await?;
    let current = status().await?;
    assert_ne!(first, current);
    assert_eq!(
        std::fs::read_to_string(copy.join("calls.txt"))?.trim(),
        current
    );
    commands::handle(&app, "project.delete", &args, &uuid()).await?;
    assert!(!copy.exists());
    assert!(original.is_dir());
    assert!(!original.join("calls.txt").exists());
    Ok(())
}

#[tokio::test]
async fn enabling_protected_mode_stops_unconfined_calls_and_applies_to_the_rest_of_a_turn()
-> Result<()> {
    let (tmp, app, open) = setup().await?;
    assert!(!open.protected);
    let (gate, command) = held_command(tmp.path())?;
    let running = {
        let (app, open) = (app.clone(), open.clone());
        tokio::spawn(async move {
            tools::execute(
                &app,
                &open,
                &uuid(),
                "workspace",
                json!({"op":"bash","command":format!("{command}; echo finished")}),
                &CancellationToken::new(),
            )
            .await
        })
    };
    let _held = tokio::time::timeout(Duration::from_secs(5), gate.accept()).await??;
    assert!(!app.unconfined.lock().is_empty());
    commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await?;
    let result = tokio::time::timeout(Duration::from_secs(10), running).await???;
    assert!(!result.to_string().contains("finished"), "{result}");
    // A call from a turn that started before the switch still sees it.
    let refused = tools::execute(
        &app,
        &open,
        &uuid(),
        "gmail",
        json!({"op":"search"}),
        &CancellationToken::new(),
    )
    .await;
    assert!(refused.unwrap_err().to_string().contains("unavailable"));
    Ok(())
}

#[tokio::test]
async fn project_folders_run_in_a_working_copy_until_changes_are_applied() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let folder = tempfile::tempdir()?;
    let original = folder.path().canonicalize()?;
    std::fs::write(original.join("notes.txt"), "before\n")?;
    let project = commands::handle(
        &app,
        "project.create",
        &json!({"name":"Folder","path":original}),
        &uuid(),
    )
    .await?;
    let id = s(&project["id"]).to_owned();
    let start = |text: &str| {
        let (app, id, text) = (app.clone(), id.clone(), text.to_owned());
        async move {
            let thread =
                commands::handle(&app, "thread.create", &json!({"project":id}), &uuid()).await?;
            let run = commands::handle(
                &app,
                "send",
                &json!({"thread":thread["id"],"text":text}),
                &uuid(),
            )
            .await?;
            app.transaction(|db| Run::get(db, s(&run["run"])))
        }
    };
    let run = start("Edit notes").await?;
    assert!(run.cwd.starts_with(&app.root), "{:?}", run.cwd);
    assert_eq!(
        std::fs::read_to_string(run.cwd.join("notes.txt"))?,
        "before\n"
    );
    // A fork's project is the reviewed copy. Applying a fork may not
    // modify the linked original before the owner applies this change.
    app.db
        .lock()
        .execute("UPDATE runs SET status='running' WHERE id=?", [&run.id])?;
    let fork = workspace(&app, &run, json!({"op":"fork","action":"create"})).await?;
    std::fs::write(
        Path::new(required(&fork, "path")?).join("notes.txt"),
        "after\n",
    )?;
    let merged = workspace(
        &app,
        &run,
        json!({"op":"fork","action":"apply","fork":fork["fork"]}),
    )
    .await?;
    assert_eq!(merged["files"], json!(["notes.txt"]));

    let changes =
        commands::handle(&app, "project.changes", &json!({"project":id}), &uuid()).await?;
    assert_eq!(changes["copy"], true);
    assert_eq!(changes["workspace"], json!(run.cwd));
    let file = &changes["files"][0];
    assert_eq!(
        (s(&file["path"]), s(&file["status"])),
        ("notes.txt", "modified")
    );
    assert_eq!(
        std::fs::read_to_string(original.join("notes.txt"))?,
        "before\n"
    );
    let refused = commands::handle(&app, "project.discard", &json!({"project":id}), &uuid()).await;
    assert!(refused.is_err(), "discard while a task is active");

    let applied = commands::handle(
        &app,
        "project.apply",
        &json!({"project":id,"files":[{"path":"notes.txt","digest":file["digest"]}]}),
        &uuid(),
    )
    .await?;
    assert_eq!(applied["applied"], json!(["notes.txt"]), "{applied}");
    assert_eq!(
        std::fs::read_to_string(original.join("notes.txt"))?,
        "after\n"
    );

    // Trusted projects work in place.
    commands::handle(&app, "cancel", &json!({"run":run.id}), &uuid()).await?;
    commands::handle(
        &app,
        "project.trust",
        &json!({"project":id,"trusted":true}),
        &uuid(),
    )
    .await?;
    let snapshot = commands::handle(&app, "snapshot", &json!({}), &uuid()).await?;
    let row = snapshot["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(
        (row["trusted"].clone(), row["copy"].clone()),
        (json!(true), json!(false))
    );
    let trusted = start("Work in place").await?;
    assert_eq!(trusted.cwd, original);
    // Trust stays visible while its tasks cannot be stopped.
    let untrust = json!({"project":id,"trusted":false});
    app.db.lock().execute_batch(
        "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON runs
         BEGIN SELECT RAISE(ABORT,'refused'); END",
    )?;
    let refused = commands::handle(&app, "project.trust", &untrust, &uuid()).await;
    assert!(refused.is_err());
    assert!(copies::trusted(&app, &id));
    app.db.lock().execute_batch("DROP TRIGGER refuse")?;
    // Without trust, nothing keeps working in the original.
    commands::handle(&app, "project.trust", &untrust, &uuid()).await?;
    let stopped = app.transaction(|db| Run::get(db, &trusted.id))?;
    assert_eq!(stopped.status, "cancelled");
    let copy = start("Back to the copy").await?;
    assert_ne!(copy.cwd, original);
    // Discarding replaces a broken link left in place of the copy.
    commands::handle(&app, "cancel", &json!({"run":copy.id}), &uuid()).await?;
    std::fs::remove_dir_all(&copy.cwd)?;
    std::os::unix::fs::symlink("missing", &copy.cwd)?;
    let error = start("Broken copy").await.unwrap_err().to_string();
    assert!(error.contains("Discard its changes"), "{error}");
    commands::handle(&app, "project.discard", &json!({"project":id}), &uuid()).await?;
    assert_eq!(start("New copy").await?.cwd, copy.cwd);
    Ok(())
}

const LOCK: &str = "version = 4\n[[package]]\nname = \"probe\"\nversion = \"0.1.0\"\n";

/// A task with a Rust project that needs no packages, so fetch works offline.
async fn asking() -> Result<(tempfile::TempDir, App, Run)> {
    let (tmp, app, open) = setup().await?;
    commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await?;
    std::fs::create_dir_all(open.cwd.join("src"))?;
    std::fs::write(open.cwd.join("src/lib.rs"), "")?;
    std::fs::write(
        open.cwd.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n",
    )?;
    std::fs::write(open.cwd.join("Cargo.lock"), LOCK)?;
    let r = app.transaction(|db| {
        // The first message is older than anything the owner decides here.
        db.execute("UPDATE events SET at=at-10", [])?;
        Run::get(db, &open.id)
    })?;
    assert!(r.protected);
    Ok((tmp, app, r))
}

async fn workspace(app: &App, r: &Run, args: Value) -> Result<Value> {
    tools::execute(
        app,
        r,
        &uuid(),
        "workspace",
        args,
        &CancellationToken::new(),
    )
    .await
}

async fn fetch(app: &App, r: &Run) -> Result<Value> {
    workspace(app, r, json!({"op":"fetch","tool":"cargo"})).await
}

async fn decide(app: &App, receipt: &Value, decision: &str) -> Result<Value> {
    let args = json!({"id":receipt["job"],"decision":decision});
    commands::handle(app, "approval.decide", &args, &uuid()).await
}

async fn job_done(app: &App, receipt: &Value) -> (String, String) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let moved = app.moved.notified();
            let (status, result): (String, Option<String>) = app
                .db
                .lock()
                .query_row(
                    "SELECT status,result FROM jobs WHERE id=?",
                    [s(&receipt["job"])],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            if !matches!(status.as_str(), "approval" | "queued" | "running") {
                return (status, result.unwrap_or_default());
            }
            moved.await;
        }
    })
    .await
    .unwrap()
}

fn asks(receipt: &Value) -> bool {
    receipt["status"] == "awaiting_approval"
}

fn cards(app: &App) -> Vec<Value> {
    approvals::pending(&app.db.lock()).unwrap()
}

#[tokio::test]
async fn protected_commands_can_never_ask_to_leave_the_sandbox() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    for args in [
        json!({"op":"bash","command":"touch ran","sandbox":false}),
        json!({"op":"code","script":"bash('touch ran')","sandbox":false}),
        json!({"op":"bash","command":"touch ran","sandbox":false,"background":true}),
    ] {
        let refused = workspace(&app, &r, args).await.unwrap_err().to_string();
        assert!(refused.contains("exact command"), "{refused}");
    }
    assert!(cards(&app).is_empty() && !r.cwd.join("ran").exists());
    Ok(())
}

#[tokio::test]
async fn unknown_tools_and_operations_are_refused_and_logged() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    let open = Run {
        protected: false,
        ..r.clone()
    };
    for (name, args) in [
        ("shell", json!({"command":"true"})),
        ("workspace", json!({"op":"BASH","command":"true"})),
        ("workspace", json!({"command":"true"})),
        ("memory", json!({"op":"export"})),
        ("gmail", json!({"op":"search"})),
    ] {
        let id = uuid();
        assert!(
            tools::execute(&app, &r, &id, name, args.clone(), &CancellationToken::new())
                .await
                .is_err(),
            "{name}"
        );
        let decision: String =
            app.db
                .lock()
                .query_row("SELECT decision FROM audit WHERE call=?", [&id], |r| {
                    r.get(0)
                })?;
        assert_eq!(decision, "deny", "{name}");
        if name != "gmail" {
            assert_eq!(
                policy::prepare(&open, name, args).class,
                policy::Class::Unknown
            );
        }
    }
    // Every tool offered to the model has a class in both modes.
    for run in [&r, &open] {
        for tool in tools::definitions(run) {
            let args = match s(&tool["name"]) {
                "workspace" => json!({"op":"bash"}),
                "memory" => json!({"op":"read"}),
                _ => json!({}),
            };
            let class = policy::prepare(run, s(&tool["name"]), args).class;
            assert_ne!(class, policy::Class::Unknown, "{tool}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_download_approval_stays_bound_to_the_selected_fork() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    let fork = workspace(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let id = &fork["fork"];
    let fetch = workspace(&app, &r, json!({"op":"fetch","tool":"cargo","fork":id})).await?;
    assert!(asks(&fetch));
    assert!(
        workspace(&app, &r, json!({"op":"fork","action":"discard","fork":id}))
            .await
            .is_err()
    );
    // Changing the approved fork's lock file must fail even when the
    // main folder still matches the graph shown to the owner.
    std::fs::write(
        Path::new(required(&fork, "path")?).join("Cargo.lock"),
        format!("{LOCK}\n"),
    )?;
    decide(&app, &fetch, "once").await?;
    let (status, result) = job_done(&app, &fetch).await;
    assert_eq!(status, "failed");
    assert!(result.contains("changed after this request"), "{result}");
    Ok(())
}

#[tokio::test]
async fn a_download_runs_once_for_the_state_the_owner_saw() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    let first = fetch(&app, &r).await?;
    assert!(asks(&first), "{first}");
    let card = &cards(&app)[0];
    assert_eq!(card["scopes"], json!(["once", "task"]));
    assert!(
        s(&card["detail"]).contains("cargo fetch --locked"),
        "{card}"
    );
    // The manifest changes while the card is open.
    std::fs::write(
        r.cwd.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n[dependencies]\nleak-abc = \"1\"\n",
    )?;
    decide(&app, &first, "once").await?;
    let (status, result) = job_done(&app, &first).await;
    assert_eq!(status, "failed");
    assert!(result.contains("changed after this request"), "{result}");
    assert!(decide(&app, &first, "once").await.is_err(), "used twice");

    let second = fetch(&app, &r).await?;
    let card = &cards(&app)[0];
    assert!(s(&card["detail"]).contains("leak-abc ^1"), "{card}");
    decide(&app, &second, "deny").await?;
    let (status, result) = job_done(&app, &second).await;
    assert!(status == "failed" && result.contains("denied"), "{result}");

    // Only an empty record of the decision stays behind.
    let kept: i64 = app.db.lock().query_row(
        "SELECT count(*) FROM approvals WHERE args<>'{}' OR detail<>''",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(kept, 0);
    Ok(())
}

#[tokio::test]
async fn a_denied_download_is_not_asked_again_until_the_owner_writes() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    let first = fetch(&app, &r).await?;
    decide(&app, &first, "deny").await?;
    // Changing the manifests does not turn it into a new question.
    std::fs::write(r.cwd.join("Cargo.lock"), format!("{LOCK}\n"))?;
    let refused = fetch(&app, &r).await.unwrap_err().to_string();
    assert!(refused.contains("denied"), "{refused}");
    app.transaction(|db| {
        event(db, &r.id, "user", "Go ahead", json!({}))?;
        db.execute("UPDATE events SET at=at+10 WHERE text='Go ahead'", [])?;
        Ok(())
    })?;
    assert!(asks(&fetch(&app, &r).await?));
    Ok(())
}

#[tokio::test]
async fn a_task_can_hold_three_open_requests() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    for _ in 0..3 {
        assert!(asks(&fetch(&app, &r).await?));
    }
    let refused = fetch(&app, &r).await.unwrap_err().to_string();
    assert!(refused.contains("Too many"), "{refused}");
    assert_eq!(cards(&app).len(), 3);
    Ok(())
}

/// Every way a task grant ends. Each row grants, changes one thing and
/// checks that the next download asks again.
#[tokio::test]
async fn a_task_grant_ends_with_what_the_owner_agreed_to() -> Result<()> {
    for change in [
        "nothing", "packages", "message", "trust", "cancel", "restart",
    ] {
        let (tmp, app, mut r) = asking().await?;
        let receipt = fetch(&app, &r).await?;
        decide(&app, &receipt, "task").await?;
        let (status, result) = job_done(&app, &receipt).await;
        assert_eq!(status, "completed", "{result}");
        let granted = |app: &App| -> i64 {
            app.db
                .lock()
                .query_row(
                    "SELECT count(*) FROM approvals WHERE scope='task' AND status='consumed'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(granted(&app), 1);
        match change {
            "nothing" => {
                let again = fetch(&app, &r).await?;
                assert_eq!(again["ok"], true, "{again}");
                continue;
            }
            "packages" => std::fs::write(r.cwd.join("Cargo.lock"), format!("{LOCK}\n"))?,
            "message" => {
                let args = json!({"run":r.id,"text":"One more thing"});
                commands::handle(&app, "steer", &args, &uuid()).await?;
                app.transaction(|db| {
                    db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
                    Ok(())
                })?;
                r = app.transaction(|db| Run::get(db, &r.id))?;
            }
            "trust" => {
                // Only a folder of the owner has a trust setting.
                let own = tempfile::tempdir()?;
                app.db.lock().execute(
                    "UPDATE projects SET path=? WHERE id=?",
                    params![own.path().canonicalize()?.to_str(), r.project],
                )?;
                let args = json!({"project":r.project,"trusted":true});
                commands::handle(&app, "project.trust", &args, &uuid()).await?;
            }
            "cancel" => {
                commands::handle(&app, "cancel", &json!({"run":r.id}), &uuid()).await?;
                assert_eq!(granted(&app), 0);
                continue;
            }
            _ => {
                let mut db = Connection::open(tmp.path().join("history.sqlite3"))?;
                store::init(&mut db, tmp.path())?.commit(&db, tmp.path())?;
                assert_eq!(granted(&app), 0);
                continue;
            }
        }
        assert!(asks(&fetch(&app, &r).await?), "{change}");
    }
    Ok(())
}

#[tokio::test]
async fn open_requests_end_with_the_task_an_expiry_or_an_upgrade() -> Result<()> {
    let (tmp, app, r) = asking().await?;
    let stale = fetch(&app, &r).await?;
    app.transaction(|db| store::invalidate(db, &r.id))?;
    assert!(cards(&app).is_empty() && decide(&app, &stale, "once").await.is_err());
    assert_eq!(job_done(&app, &stale).await.0, "cancelled");

    let r = app.transaction(|db| Run::get(db, &r.id))?;
    let expired = fetch(&app, &r).await?;
    app.db
        .lock()
        .execute("UPDATE approvals SET expires=0 WHERE status='pending'", [])?;
    approvals::sweep(&app)?;
    let (status, result) = job_done(&app, &expired).await;
    assert!(status == "failed" && result.contains("expired"), "{result}");

    // An earlier version asked for a command outside the sandbox.
    let old = fetch(&app, &r).await?;
    app.db.lock().execute(
        "UPDATE approvals SET class='unconfined',args='{\"op\":\"bash\",\"command\":\"true\"}' WHERE status='pending'",
        [],
    )?;
    let mut db = Connection::open(tmp.path().join("history.sqlite3"))?;
    store::init(&mut db, tmp.path())?.commit(&db, tmp.path())?;
    let (status, result) = job_done(&app, &old).await;
    assert!(
        status == "failed" && result.contains("no longer"),
        "{result}"
    );
    assert!(decide(&app, &old, "once").await.is_err());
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

/// Let the fixture model play `script`, one array of items per turn, until the
/// task stops.
async fn play(script: Value) -> Result<(tempfile::TempDir, App, Run)> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let args = json!({"thread":uuid(),"text":format!("fixture:{script}")});
    let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
    let id = required(&started, "run")?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    let stopped = wait_for_run(&app, id, |status| {
        !matches!(status, "ready" | "running" | "waiting")
    });
    let run = tokio::time::timeout(Duration::from_secs(60), stopped)
        .await
        .context("The task did not stop")??;
    dispatch.abort();
    Ok((tmp, app, run))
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
async fn a_background_result_is_stored_once_the_database_accepts_writes_again() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    let (gate, command) = held_command(tmp.path())?;
    let receipt = workspace(
        &app,
        &r,
        json!({"op":"bash","command":format!("{command}; echo done"),"background":true}),
    )
    .await?;
    finish_without_writes(&app, gate, || {
        // Stopping a job after it ended must not change its recorded outcome.
        let jobs = app.jobs.lock();
        assert_eq!(jobs.len(), 1);
        jobs.values().for_each(|job| job.cancel());
    })
    .await?;
    // Its output could not be saved, but whoever waits for it is told.
    let (status, result) = job_done(&app, &receipt).await;
    assert_eq!(status, "failed", "{result}");
    let told = "SELECT count(*) FROM inbox WHERE run=? AND kind='job'";
    let told: i64 = app.db.lock().query_row(told, [&r.id], |row| row.get(0))?;
    assert_eq!(told, 1);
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

#[tokio::test]
async fn trusting_a_project_wakes_the_task_that_waits_for_an_approval() -> Result<()> {
    let (_tmp, app, r) = asking().await?;
    let request = fetch(&app, &r).await?;
    let own = tempfile::tempdir()?;
    app.transaction(|db| {
        db.execute(
            "UPDATE projects SET path=? WHERE id=?",
            params![own.path().canonicalize()?.to_str(), r.project],
        )?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for=? WHERE id=?",
            params![format!("job:{}", s(&request["job"])), r.id],
        )?;
        Ok(())
    })?;
    let args = json!({"project":r.project,"trusted":true});
    commands::handle(&app, "project.trust", &args, &uuid()).await?;
    assert_eq!(Run::get(&app.db.lock(), &r.id)?.status, "ready");
    let (status, result) = job_done(&app, &request).await;
    assert!(
        status == "failed" && result.contains("Ask again"),
        "{result}"
    );
    Ok(())
}

#[tokio::test]
async fn a_lost_connection_keeps_the_run_and_repeats_only_the_request() -> Result<()> {
    let step = json!({"name":"workspace","args":{"op":"bash","command":"echo once >> count.txt"}});
    for (drop, status, turns, failed) in [
        (json!({"drop":7}), "completed", 2, 7),
        (json!({"drop":3,"midway":true}), "completed", 2, 3),
        // Each partial response may use plan limits.
        (json!({"drop":99,"midway":true}), "failed", 1, 5),
    ] {
        let (_tmp, app, run) = play(json!([[step], [drop, "Done."]])).await?;
        assert_eq!((run.status.as_str(), run.turns), (status, turns), "{drop}");
        let samples = app.diagnostics.turns.snapshot();
        let samples = samples.as_array().unwrap();
        assert_eq!(samples[0]["tool_count"], 1);
        assert_eq!(samples.len() as i64, turns + failed);
        // Only the calls after the first tool and first lost response are retries.
        for (index, sample) in samples.iter().enumerate() {
            assert_eq!(sample["retries"], i64::from(index >= 2));
        }
        assert_eq!(
            std::fs::read_to_string(run.cwd.join("count.txt"))?,
            "once\n"
        );
        let db = app.db.lock();
        let count = |sql: &str| db.query_row(sql, [&run.id], |row| row.get::<_, i64>(0));
        assert_eq!(
            count("SELECT count(*) FROM requests WHERE run=? AND status='failed'")?,
            failed
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM events WHERE run=? AND json_extract(data,'$.phase')='offline'"
            )?,
            1
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM events WHERE run=? AND json_extract(data,'$.phase')='online'"
            )?,
            i64::from(status == "completed")
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM events WHERE run=? AND kind='assistant' AND text LIKE 'Partial%'"
            )?,
            0
        );
    }
    Ok(())
}

fn history(app: &App, r: &Run) -> Result<String> {
    let db = app.db.lock();
    Ok(json!(r.context(&db, &app.root)?.input()?).to_string())
}

#[tokio::test]
async fn a_missing_final_answer_gets_exactly_one_more_turn() -> Result<()> {
    let note = json!({"type":"message","role":"assistant","phase":"commentary",
        "content":[{"type":"output_text","text":"Looking into it.","annotations":[]}]});
    let plain = json!({"type":"message","role":"assistant",
        "content":[{"type":"output_text","text":"No phase.","annotations":[]}]});
    let refusal = json!({"type":"message","role":"assistant","phase":"commentary",
        "content":[{"type":"refusal","refusal":"I can't help with that."}]});
    for (script, turns, asked) in [
        (json!([[note], ["Done."]]), 2, true),
        (json!([[note], [note], ["Too late."]]), 2, true),
        (json!([[plain], ["Too late."]]), 1, false),
        (json!([[refusal], ["Too late."]]), 1, false),
    ] {
        let (_tmp, app, run) = play(script.clone()).await?;
        assert_eq!(
            (run.status.as_str(), run.turns),
            ("completed", turns),
            "{script}"
        );
        assert_eq!(history(&app, &run)?.contains("missing_answer"), asked);
    }
    Ok(())
}

#[tokio::test]
async fn job_status_is_short_and_one_full_result_stays_available() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    app.transaction(|db| {
        for i in 0..30 {
            let result = json!({"ok":false,"exit_code":2,"source_id":format!("source-{i}"),
                "preview":format!("{}\nlast line {i}", "я".repeat(4000))});
            db.execute(
                "INSERT INTO jobs(id,run,revision,args,status,result,started) VALUES(?,?,1,'{}','failed',?,?)",
                params![format!("job-{i}"), r.id, result.to_string(), now()],
            )?;
        }
        Ok(())
    })?;
    let cancel = CancellationToken::new();
    let list = tools::execute(&app, &r, &uuid(), "jobs", json!({}), &cancel).await?;
    assert_eq!(list["jobs"].as_array().unwrap().len(), 30);
    assert!(
        list.to_string().len() < 20_000,
        "{}",
        list.to_string().len()
    );
    assert_eq!(list["jobs"][0]["exit_code"], 2);
    assert_eq!(list["jobs"][0]["source_id"], "source-29");
    assert!(s(&list["jobs"][0]["failure"]).ends_with("last line 29"));
    let full = tools::execute(&app, &r, &uuid(), "jobs", json!({"job":"job-3"}), &cancel).await?;
    assert!(s(&full["jobs"][0]["result"]["preview"]).len() > 8000);
    let mut other = r.clone();
    other.id = app.transaction(|db| {
        let thread = commands::new_thread(db, &r.project, "Other")?;
        let run = commands::new_run(
            &app,
            db,
            &json!({"thread":thread["id"],"text":"Work."}),
            false,
        )?;
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&run["run"])],
        )?;
        Ok(s(&run["run"]).to_owned())
    })?;
    let foreign = tools::execute(
        &app,
        &other,
        &uuid(),
        "jobs",
        json!({"job":"job-3"}),
        &cancel,
    )
    .await;
    assert!(foreign.is_err());
    Ok(())
}

#[tokio::test]
async fn an_ended_agent_returns_its_unused_requests_once() -> Result<()> {
    let (tmp, app, lead) = setup().await?;
    let cancel = CancellationToken::new();
    app.db
        .lock()
        .execute("UPDATE runs SET budget=301 WHERE id=?", [&lead.id])?;
    // Both calls come from one turn and see the same, older copy of the lead.
    let lead = app.transaction(|db| Run::get(db, &lead.id))?;
    let mut children = vec![];
    for args in [
        json!({"task":"Read.","budget":100}),
        json!({"task":"Read."}),
    ] {
        let child = tools::execute(&app, &lead, &uuid(), "agent", args, &cancel).await?;
        assert_eq!(child["budget"], 100);
        children.push(s(&child["child"]).to_owned());
    }
    let budget = |app: &App, id: &str| Ok::<_, anyhow::Error>(Run::get(&app.db.lock(), id)?.budget);
    assert_eq!(budget(&app, &lead.id)?, 101);
    app.transaction(|db| {
        db.execute("UPDATE runs SET turns=2 WHERE id=?", [&children[0]])?;
        finish(db, &children[0], "completed", None)?;
        finish(db, &children[0], "completed", None)?;
        finish(db, &children[0], "cancelled", None)
    })?;
    assert_eq!(budget(&app, &lead.id)?, 199);
    assert_eq!(budget(&app, &children[0])?, 2);
    // A request that was sent but never became a turn is still spent.
    app.transaction(|db| {
        db.execute("INSERT INTO requests(id,run,revision,kind,started_ms,status) VALUES('sent',?,1,'model',0,'pending')", [&children[1]])?;
        Ok(())
    })?;
    commands::handle(&app, "cancel", &json!({"run":children[1]}), &uuid()).await?;
    assert_eq!(budget(&app, &lead.id)?, 298);
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    assert_eq!(budget(&app, &lead.id)?, 298);
    Ok(())
}

#[tokio::test]
async fn a_parent_can_open_the_rest_of_a_long_agent_answer() -> Result<()> {
    let long = format!("{}\nThe cause is in settleQueue.", "x".repeat(9000));
    let repeat = json!({"name":"workspace","args":{"op":"bash","command":"echo same"}});
    // The last agent answers early, then stops for repeating the same call.
    let mut stopped = vec![json!([repeat]); 12];
    stopped[0] = json!([long, repeat]);
    for (answer, whole, inner, status) in [
        (long.as_str(), false, json!([[long]]), "completed"),
        ("Short.", true, json!([["Short."]]), "completed"),
        (long.as_str(), false, json!(stopped), "failed"),
    ] {
        let (_tmp, app, lead) = play(json!([
            [{"name":"agent","args":{"task":format!("fixture:{inner}")}}, {"name":"wait","args":{"for":"child"}}],
            ["Done."]
        ]))
        .await?;
        assert_eq!(lead.status, "completed");
        let db = app.db.lock();
        let result = one(
            &db,
            "SELECT payload FROM inbox WHERE run=? AND kind='child'",
            [&lead.id],
        )?;
        assert_eq!(result["status"], status);
        assert_eq!(result["summary"] == answer, whole);
        assert_eq!(result["source_id"].is_null(), whole);
        if !whole {
            let read = json!({"op":"read","id":result["source_id"],"start":2});
            let rest = lead.context(&db, &app.root)?.command(read)?;
            assert!(rest.to_string().contains("The cause is in settleQueue."));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_command_shows_an_error_hidden_in_the_middle_of_its_output() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let cancel = CancellationToken::new();
    let filler = "for i in $(seq 1 1000); do echo \"compiling unit $i of the project\"; done";
    let run = |end: &str| {
        let command = format!(
            "{filler}; echo 'error[E0308]: mismatched types'; echo '  --> src/lib.rs:7'; {filler}; {end}"
        );
        let (app, r, cancel) = (app.clone(), r.clone(), cancel.clone());
        async move {
            let args = json!({"op":"bash","command":command});
            tools::execute(&app, &r, &uuid(), "workspace", args, &cancel).await
        }
    };
    let failed = run("exit 1").await?;
    assert_eq!(failed["truncated"], false);
    assert_eq!(failed["preview_truncated"], true);
    assert_eq!(
        failed["omitted_bytes"],
        failed["bytes"].as_u64().unwrap() - 8192
    );
    assert!(!s(&failed["preview"]).contains("E0308"));
    let lines = s(&failed["diagnostics"]);
    assert!(
        lines.starts_with("1001: error[E0308]") && lines.contains("src/lib.rs:7"),
        "{lines}"
    );
    assert!(lines.len() < 2500);
    let read = json!({"op":"read","id":failed["source_id"],"start":1001,"end":1001});
    let line = tools::execute(&app, &r, &uuid(), "memory", read, &cancel).await?;
    assert_eq!(line["text"], "error[E0308]: mismatched types\n");
    let passed = run("true").await?;
    assert_eq!(passed["preview_truncated"], true);
    assert!(passed["diagnostics"].is_null());
    Ok(())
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

#[tokio::test]
async fn a_service_stop_during_a_call_skips_the_rest_of_its_batch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let bash = |command: &str| json!({"name":"workspace","args":{"op":"bash","command":command}});
    let (gate, command) = held_command(tmp.path())?;
    let script = json!([[bash(&command), bash("touch second")]]);
    let args = json!({"thread":uuid(),"text":format!("fixture:{script}")});
    let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
    let r = Run::get(&app.db.lock(), required(&started, "run")?)?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    tokio::time::timeout(Duration::from_secs(20), async {
        let _held = gate.accept().await?;
        app.shutdown.cancel();
        while !app.active.lock().is_empty() {
            app.schedule.notified().await;
        }
        Ok::<_, std::io::Error>(())
    })
    .await??;
    dispatch.await?;
    let statuses = rows(
        &app.db.lock(),
        "SELECT json_quote(status) FROM calls ORDER BY rowid",
        [],
    )?;
    assert_eq!(statuses.last(), Some(&json!("skipped")), "{statuses:?}");
    assert!(!r.cwd.join("second").exists());
    Ok(())
}

#[tokio::test]
async fn runtime_notes_follow_the_history_and_leave_instructions_unchanged() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let at = |turns: i64| {
        app.transaction(|db| {
            db.execute(
                "UPDATE runs SET turns=?,budget=100 WHERE id=?",
                params![turns, r.id],
            )?;
            inference::request(&Run::get(db, &r.id)?, db, &app)
        })
    };
    let base = at(19)?;
    let history = base["input"].as_array().unwrap();
    for turns in [20, 21, 95, 96, 97, 98, 99] {
        let body = at(turns)?;
        assert_eq!(body["instructions"], base["instructions"]);
        assert_eq!(body["tools"], base["tools"]);
        let input = body["input"].as_array().unwrap();
        assert!(input.starts_with(history));
        if turns == 21 {
            assert_eq!(input.len(), history.len());
            continue;
        }
        assert_eq!(input.len(), history.len() + 1);
        let note = input.last().unwrap();
        assert_eq!(note["role"], "assistant");
        let text = s(&note["content"]);
        assert!(text.starts_with("[Helix Runtime]\n"));
        assert!(
            text.contains(&format!("request budget: {}.", 100 - turns)),
            "{text}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn repeated_identical_calls_get_a_note_and_then_pause_the_task() -> Result<()> {
    let patch = json!({"name":"workspace","args":{"op":"patch",
        "patch":"--- a/none.txt\n+++ b/none.txt\n@@ -1 +1 @@\n-a\n+b\n"}});
    let (_tmp, app, run) = play(json!(vec![json!([patch]); 12])).await?;
    assert_eq!((run.status.as_str(), run.turns), ("paused", 8));
    assert_eq!(history(&app, &run)?.matches("repeated_calls").count(), 1);
    let reason = one(
        &app.db.lock(),
        "SELECT json_quote(text) FROM events WHERE run=? AND kind='error'",
        [&run.id],
    )?;
    assert!(s(&reason).contains("Applying a patch") && s(&reason).contains("8 times"));
    commands::handle(&app, "resume", &json!({"run":run.id}), &uuid()).await?;
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.status, "ready");

    // An agent has no owner to resume it. Its lead gets the reason instead.
    let inner = json!(vec![json!([patch]); 12]);
    let (_tmp, app, lead) = play(json!([
        [{"name":"agent","args":{"task":format!("fixture:{inner}")}}, {"name":"wait","args":{"for":"child"}}],
        ["Done."]
    ]))
    .await?;
    assert_eq!(lead.status, "completed");
    assert!(history(&app, &lead)?.contains("gave the same result 8 times"));
    Ok(())
}

#[tokio::test]
async fn window_delta_keeps_edits_appends_and_late_usage_in_the_right_chat() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let first = commands::handle(
        &app,
        "snapshot",
        &json!({"thread":r.thread,"windowed":true}),
        &uuid(),
    )
    .await?;
    let id = first["events"][0]["id"].as_i64().unwrap();
    let delta = |page: &Value| {
        json!({"thread":r.thread,"cursor":page["cursor"],
        "after_event":page["events"].as_array().unwrap().last().unwrap()["id"],
        "windowed":true,"run_deltas":true})
    };
    app.transaction(|db| {
        db.execute("UPDATE events SET text='Edited' WHERE id=?", [id])?;
        event(db, &r.id, "assistant", "New", json!({}))?;
        db.execute(
            "UPDATE events SET text='Final' WHERE id=last_insert_rowid()",
            [],
        )?;
        db.execute(
            "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,output)
             VALUES(?,?,1,'model',0,'completed',100,40,20)",
            params![uuid(), r.id],
        )?;
        db.execute(
            "UPDATE runs SET input=100,cached=40,output=20 WHERE id=?",
            [&r.id],
        )?;
        finish(db, &r.id, "completed", None)
    })?;
    let next = commands::handle(&app, "snapshot", &delta(&first), &uuid()).await?;
    assert_eq!(next["runs_after"], first["cursor"]);
    assert_eq!(next["runs"][0]["status"], "completed");
    let events = next["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["text"], "Edited");
    assert_eq!(events[1]["text"], "Final");
    let args = delta(&next);
    app.transaction(|db| {
        db.execute("INSERT INTO requests(id,run,revision,kind,started_ms,status) VALUES(?,?,1,'title',0,'completed')", params![uuid(), r.id])?;
        Ok(())
    })?;
    let late = commands::handle(&app, "snapshot", &args, &uuid()).await?;
    assert_eq!(late["runs"][0]["usage"]["requests"], 2);
    assert!(late["runs"][0]["usage"]["estimated_cost_usd"].is_number());
    app.changed();
    let mut unchanged = args.clone();
    unchanged["cursor"] = late["cursor"].clone();
    let page = commands::handle(&app, "snapshot", &unchanged, &uuid()).await?;
    assert_eq!(page["runs"], json!([]));
    assert_eq!(page["context_state"]["last_request"]["input_tokens"], 100);
    assert_eq!(page["context_state"], late["context_state"]);
    unchanged["cursor"] = json!(app.instance - 1);
    let full = commands::handle(&app, "snapshot", &unchanged, &uuid()).await?;
    assert!(full["runs_after"].is_null());
    assert_eq!(full["runs"], late["runs"]);
    Ok(())
}

#[tokio::test]
async fn context_planning_preserves_the_prefix_until_a_selected_batch_is_applied() -> Result<()> {
    let (_tmp, app, mut run) = setup().await?;
    run.context_window = Some(350_000);
    let before = app.transaction(|db| {
        let memory = run.history(db, &app.root);
        for n in 0..2 {
            let call = json!({"type":"function_call","name":"workspace","arguments":"{}","call_id":n.to_string()});
            let result = json!({"type":"function_call_output","call_id":call["call_id"],"output":format!("trace {n}").repeat(1000)});
            memory.exchange(&format!("step{n}"), &[call], &[result])?;
        }
        for size in [146000,147000,148000,149000,150000] {
            db.execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached)
                 VALUES(?,?,1,'model',?,'completed',?,140000)",
                params![uuid(),run.id,size,size],
            )?;
        }
        inference::request(&run, db, &app)
    })?;
    let cancel = CancellationToken::new();
    let command = |args| tools::execute(&app, &run, "memory-test", "memory", args, &cancel);
    let page = command(json!({"op":"plan"})).await?;
    assert_eq!(page["last_request"]["cached_tokens"], 140000);
    assert_eq!(page["growth_tokens_per_request"], 1000);
    assert_eq!(page["estimated_requests_to_reserve"], 157);
    let ids = json!([page["outputs"][0]["id"], page["outputs"][1]["id"]]);
    // Dropping only the old result invalidates the newer one. Dropping the
    // two together leaves just the much smaller calls and markers to read.
    let early = command(json!({"op":"plan","hide":[ids[1]],"steps":1})).await?;
    assert_eq!(early["preview"]["pays_off_in_steps"], false);
    let plan = command(json!({"op":"plan","hide":ids,"steps":1})).await?;
    assert_eq!(plan["preview"]["count"], 2);
    assert_eq!(plan["preview"]["pays_off_in_steps"], true);
    assert!(
        plan["preview"]["cold_break_even_requests"]
            .as_u64()
            .unwrap()
            > 1
    );
    assert!(plan["preview"]["estimated_saved_tokens"].as_u64().unwrap() > 3000);
    assert_eq!(inference::request(&run, &app.db.lock(), &app)?, before);
    command(json!({"op":"edit","base":plan["revision"],"hide":ids})).await?;
    let after = inference::request(&run, &app.db.lock(), &app)?;
    assert!(!after["input"].to_string().contains("trace "));
    assert_eq!(before["instructions"], after["instructions"]);
    assert!(
        before["input"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("150000")
    );
    let config = config::load(&app.root);
    let db = app.db.lock();
    db.execute(
        "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached)
                VALUES(?,?,1,'model',151000,'completed',151000,150000)",
        params![uuid(), run.id],
    )?;
    let followup = inference::request(&run, &db, &app)?;
    assert_eq!(followup["instructions"], before["instructions"]);
    assert_eq!(
        followup["input"],
        json!(run.history(&db, &app.root).input()?)
    );
    db.execute(
        "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached)
         VALUES(?,?,1,'model',200000,'completed',310000,150000)",
        params![uuid(), run.id],
    )?;
    let near = inference::context_plan(&db, &run, &app.root, &json!({"op":"plan"}), &config)?;
    assert_eq!(near["estimated_requests_to_reserve"], 0);
    assert_eq!(near["last_request"]["near_limit"], true);
    assert_eq!(near["revision"], 1);
    Ok(())
}

#[tokio::test]
async fn automatic_recall_quotes_only_missing_evidence_from_visible_commands() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let noise = "ordinary row 🕓\n".repeat(600);
    let text = format!("retryDelayLegacy=2\n{noise}retryDelay=17\n{noise}");
    let source = app.transaction(|db| {
        let m = run.history(db, &app.root);
        let source = m.archive_bytes("transcript", text.as_bytes(), "bash", false)?;
        let data =
            json!({"ok":true,"bytes":text.len(),"preview":m.preview(&source)?,"source_id":source});
        m.exchange(
            "command",
            &[json!({"type":"function_call","name":"workspace","call_id":"log","arguments":"{}"})],
            &[json!({"type":"function_call_output","call_id":"log","output":data.to_string()})],
        )?;
        m.user("new", "What was retryDelay?")?;
        Ok(source)
    })?;
    let cancel = CancellationToken::new();
    let (mut body, recall, _) = app.transaction(|db| inference::prepare_request(db, &run, &app))?;
    sources::auto_recall(&app, &run, recall.unwrap(), &mut body, &cancel).await?;
    let hint = body["input"].as_array_mut().unwrap().pop().unwrap();
    assert_eq!(hint["role"], "assistant");
    let hits: Value = serde_json::from_str(s(&hint["content"]).split_once('\n').unwrap().1)?;
    assert_eq!(hits[0]["source_id"], source);
    assert!(s(&hits[0]["text"]).contains("retryDelay=17"));
    assert_eq!(body, inference::request(&run, &app.db.lock(), &app)?);
    let pending = app.transaction(|db| {
        let m = run.history(db, &app.root);
        let pending = m.prepare_auto_recall(&m.input()?)?.unwrap();
        let page = m.command(json!({"op":"plan"}))?;
        m.command(json!({"op":"edit","hide":[page["outputs"][0]["id"]]}))?;
        Ok(pending)
    })?;
    let (mut hidden, recall, _) =
        app.transaction(|db| inference::prepare_request(db, &run, &app))?;
    assert!(recall.is_none());
    sources::auto_recall(&app, &run, pending, &mut hidden, &cancel).await?;
    assert!(!hidden.to_string().contains("retryDelay=17"));
    let db = app.db.lock();
    let m = run.history(&db, &app.root);
    m.command(json!({"op":"undo"}))?;
    m.exchange(
        "answer",
        &[json!({"role":"assistant","content":"Done"})],
        &[],
    )?;
    assert!(m.prepare_auto_recall(&m.input()?)?.is_none());
    Ok(())
}

#[tokio::test]
async fn linked_folder_commands_review_and_trust_target_the_selected_folder() -> Result<()> {
    let home = tempfile::tempdir()?;
    let app = Service::open(home.path().canonicalize()?, true).await?;
    let extra = tempfile::tempdir()?;
    let path = extra.path().canonicalize()?;
    std::fs::write(path.join("AGENTS.md"), "Linked folder guidance")?;
    std::fs::write(path.join("notes.txt"), "before")?;
    let project = commands::handle(
        &app,
        "project.create",
        &json!({"name":"Linked","folders":[path]}),
        &uuid(),
    )
    .await?;
    let id = &project["id"];
    let snap = commands::handle(&app, "snapshot", &json!({}), &uuid()).await?;
    assert_eq!(snap["projects"][0]["folders"], json!([path]));
    let thread = commands::handle(&app, "thread.create", &json!({"project":id}), &uuid()).await?;
    let send = json!({"thread":thread["id"],"text":"Edit notes"});
    let sent = commands::handle(&app, "send", &send, &uuid()).await?;
    let run = app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&sent["run"])],
        )?;
        Run::get(db, s(&sent["run"]))
    })?;
    assert_eq!(run.cwd, Path::new(s(&project["path"])));
    let body = inference::request(&run, &app.db.lock(), &app)?;
    assert!(body["input"].to_string().contains("Linked folder guidance"));
    assert!(!s(&body["instructions"]).contains("Linked folder guidance"));
    let result = workspace(
        &app,
        &run,
        json!({"op":"bash","folder":path,"command":"printf after > notes.txt"}),
    )
    .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert!(!run.cwd.join("notes.txt").exists());
    assert_eq!(std::fs::read_to_string(path.join("notes.txt"))?, "before");
    let changes = commands::handle(
        &app,
        "project.changes",
        &json!({"project":id,"folder":path}),
        &uuid(),
    )
    .await?;
    assert_eq!(changes["files"][0]["path"], "notes.txt");
    commands::handle(
        &app,
        "project.apply",
        &json!({"project":id,"folder":path,"files":changes["files"]}),
        &uuid(),
    )
    .await?;
    assert_eq!(std::fs::read_to_string(path.join("notes.txt"))?, "after");
    commands::handle(&app, "cancel", &json!({"run":run.id}), &uuid()).await?;
    commands::handle(
        &app,
        "project.trust",
        &json!({"project":id,"trusted":true}),
        &uuid(),
    )
    .await?;
    let sent = commands::handle(&app, "send", &send, &uuid()).await?;
    let run = Run::get(&app.db.lock(), s(&sent["run"]))?;
    assert_eq!(
        folders::resolve(&app.db.lock(), &run, path.to_str().unwrap())?,
        path
    );
    commands::handle(
        &app,
        "project.trust",
        &json!({"project":id,"trusted":false}),
        &uuid(),
    )
    .await?;
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.status, "cancelled");
    Ok(())
}

#[tokio::test]
async fn linked_folder_edits_are_atomic_and_keep_the_original_project_and_files() -> Result<()> {
    let (_home, app, run) = setup().await?;
    let extra = tempfile::tempdir()?;
    let path = extra.path().canonicalize()?;
    std::fs::create_dir(path.join("nested"))?;
    let mut args =
        json!({"project":run.project,"previous":[],"folders":[path,path.join("nested")]});
    assert!(
        commands::handle(&app, "project.folders", &args, &uuid())
            .await
            .is_err()
    );
    args["folders"] = json!([path]);
    commands::handle(&app, "project.folders", &args, &uuid()).await?;
    assert!(folders::resolve(&app.db.lock(), &run, path.to_str().unwrap()).is_err());
    args["previous"] = json!([path]);
    args["folders"] = json!([]);
    assert!(
        commands::handle(&app, "project.folders", &args, &uuid())
            .await
            .is_err()
    );
    commands::handle(&app, "cancel", &json!({"run":run.id}), &uuid()).await?;
    commands::handle(&app, "project.folders", &args, &uuid()).await?;
    assert!(path.join("nested").is_dir());
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.cwd, run.cwd);
    assert!(folders::paths(&app.db.lock(), &run.project)?.is_empty());
    Ok(())
}

fn rules_in(folder: &Path, files: &[(&str, &str)]) -> Result<()> {
    for (name, text) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, text)?;
    }
    Ok(())
}

#[tokio::test]
async fn rules_in_subfolders_are_named_once_and_inherited() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    rules_in(
        &r.cwd,
        &[
            ("AGENTS.md", "Main rule"),
            ("web/AGENTS.md", "Private text"),
            ("web/CLAUDE.md", "Second choice"),
            ("web/deep/er/Agents.md", "Rule"),
            ("api/AGENTS.md", "Base"),
            ("api/AGENTS.override.md", "Override"),
            ("empty/AGENTS.md", ""),
            ("blank/AGENTS.override.md", " \n"),
            ("blank/AGENTS.md", "Rule"),
            ("docs/CLAUDE.md", "Fallback"),
            (".gitignore", "out/\n/local/AGENTS.md\n"),
            ("out/AGENTS.md", "Built"),
            ("local/AGENTS.md", "Ignored"),
            (".cache/AGENTS.md", "Hidden"),
        ],
    )?;
    let outside = tempfile::tempdir()?;
    std::fs::write(outside.path().join("AGENTS.md"), "Elsewhere")?;
    std::os::unix::fs::symlink(outside.path(), r.cwd.join("link"))?;
    app.db.lock().execute(
        "UPDATE runs SET instructions='Main rule' WHERE id=?",
        [&r.id],
    )?;
    let run = || Run::get(&app.db.lock(), &r.id);
    guidance::capture_nested(&app, &run()?).await?;
    let rules = run()?.instructions;
    let list: Vec<_> = rules.lines().filter_map(|l| l.strip_prefix("- ")).collect();
    assert_eq!(
        list,
        [
            "api/AGENTS.override.md",
            "blank/AGENTS.md",
            "docs/CLAUDE.md",
            "web/AGENTS.md",
            "web/deep/er/AGENTS.md"
        ]
    );
    assert!(rules.starts_with("Main rule\n\n") && !rules.contains("Private text"));

    // A restart before the first request, and files that appear later.
    rules_in(&r.cwd, &[("new/AGENTS.md", "Later")])?;
    guidance::capture_nested(&app, &run()?).await?;
    assert_eq!(run()?.instructions, rules);

    let args = json!({"task":"Look.","workspace":"fork"});
    let child = tools::execute(
        &app,
        &run()?,
        &uuid(),
        "agent",
        args,
        &CancellationToken::new(),
    )
    .await?;
    let child = Run::get(&app.db.lock(), s(&child["child"]))?;
    guidance::capture_nested(&app, &child).await?;
    assert_eq!(child.instructions, rules);
    Ok(())
}

#[tokio::test]
async fn many_rules_in_subfolders_stay_a_short_list() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    for n in 0..30 {
        rules_in(&r.cwd, &[(&format!("a/b/m{n:02}/AGENTS.md"), "Rule")])?;
    }
    rules_in(&r.cwd, &[("z/AGENTS.md", "Rule")])?;
    guidance::capture_nested(&app, &r).await?;
    let rules = Run::get(&app.db.lock(), &r.id)?.instructions;
    assert_eq!(rules.matches("\n- ").count(), 20);
    // The folders at the top matter to most of the work.
    assert!(rules.contains("\n\n- z/AGENTS.md\n") && rules.contains("11 more"));
    Ok(())
}

#[tokio::test]
async fn ignore_files_count_up_to_the_repository_for_rules_in_subfolders() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    for name in ["plain", "repo/app"] {
        let rules = [("web/AGENTS.md", "Rule"), ("gen/AGENTS.md", "Rule")];
        rules_in(&home.join(name), &rules)?;
    }
    rules_in(&home, &[(".gitignore", "*"), ("repo/.gitignore", "gen/")])?;
    std::fs::create_dir(home.join("repo/.git"))?;
    let list = async |name: &str| {
        let data = home.join("data");
        let found = guidance::nested(&data, &home.join(name), &["AGENTS.md"]).await?;
        Ok::<_, anyhow::Error>(found.unwrap_or_default().matches("\n- ").count())
    };
    assert_eq!(list("plain").await?, 2);
    assert_eq!(list("repo").await?, 1);
    assert_eq!(list("repo/app").await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_task_names_rules_in_subfolders_before_its_first_request_only() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let app = Service::open(root, true).await?;
    let outside = tempfile::tempdir()?;
    let mut paths = Vec::new();
    for name in ["with", "without", "linked"] {
        let path = outside.path().canonicalize()?.join(name);
        std::fs::create_dir(&path)?;
        paths.push(path);
    }
    rules_in(&paths[0], &[("web/AGENTS.md", "Rule")])?;
    rules_in(&paths[2], &[("lib/AGENTS.md", "Rule")])?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    let mut inputs = Vec::new();
    for path in &paths[..2] {
        let args = json!({"name":"Project","path":path});
        let project = commands::handle(&app, "project.create", &args, &uuid()).await?;
        if path == &paths[0] {
            let args = json!({"project":project["id"],"previous":[],"folders":[paths[2]]});
            commands::handle(&app, "project.folders", &args, &uuid()).await?;
        }
        let write = "mkdir -p later && echo Rule > later/AGENTS.md";
        let script =
            json!([[{"name":"workspace","args":{"op":"bash","command":write}}], ["Done."]]);
        let args =
            json!({"thread":uuid(),"project":project["id"],"text":format!("fixture:{script}")});
        let started = commands::handle(&app, "chat.start", &args, &uuid()).await?;
        let finished = wait_for_run(&app, s(&started["run"]), |status| {
            !matches!(status, "ready" | "running")
        });
        let run = tokio::time::timeout(Duration::from_secs(30), finished).await??;
        assert_eq!((run.status.as_str(), run.turns), ("completed", 2));
        inputs.push(inference::request(&run, &app.db.lock(), &app)?["input"].to_string());
    }
    dispatch.abort();
    assert!(inputs[0].contains("- web/AGENTS.md") && inputs[0].contains("- lib/AGENTS.md"));
    assert!(!inputs[0].contains("- later/AGENTS.md"));
    assert!(
        !inputs[1].contains("AGENTS.md instructions"),
        "{}",
        inputs[1]
    );
    Ok(())
}

#[path = "../crates/extensions/tests/fixtures/oauth.rs"]
#[allow(dead_code)]
mod oauth_server;

#[tokio::test]
async fn an_agent_uses_a_server_only_while_the_owner_is_signed_in() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let server = oauth_server::Server::start().await?;
    std::fs::create_dir_all(app.root.join("extensions"))?;
    std::fs::write(
        app.root.join("extensions/mcp.json"),
        json!({"mcpServers":{"files":{"url":server.url(),"persistent":true}}}).to_string(),
    )?;
    let settings = async |op: &str| {
        commands::handle(
            &app,
            &format!("mcp.{op}"),
            &json!({"server":"files"}),
            &uuid(),
        )
        .await
    };
    let call = async || {
        tools::execute(
            &app,
            &r,
            &uuid(),
            "extensions",
            json!({"op":"call","server":"files","tool":"save"}),
            &CancellationToken::new(),
        )
        .await
    };
    assert_eq!(
        settings("status").await?["servers"][0]["state"],
        "signed_out"
    );
    let error = call().await.unwrap_err().to_string();
    assert!(error.contains("sign in under Settings"), "{error}");
    let status = settings("login").await?;
    assert_eq!(status["servers"][0]["state"], "signed_in");
    assert_eq!(call().await?["text"], json!(["Saved"]));
    let status = settings("logout").await?;
    assert_eq!(status["servers"][0]["state"], "signed_out");
    assert!(status["warning"].is_null(), "{status}");
    assert_eq!(server.seen("/revoke").len(), 1);
    assert!(call().await.is_err());
    // Only commands from Settings change a sign-in.
    let refused = tools::execute(
        &app,
        &r,
        &uuid(),
        "extensions",
        json!({"op":"login","server":"files"}),
        &CancellationToken::new(),
    )
    .await;
    assert!(refused.is_err() && server.grants("authorization_code") == 1);
    Ok(())
}

#[test]
fn stopping_finishes_a_store_but_does_not_wait_for_a_prompt() {
    use std::{sync::mpsc, time::Instant};
    let now = Instant::now();
    assert_eq!(stop_budget(now, now + STOP_WINDOW), STOP_WINDOW);
    assert_eq!(stop_budget(now, now), Duration::from_secs(1));

    // The blocking store can finish only after shutdown stops the worker.
    let (stopping, stopped) = mpsc::channel();
    let store = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .on_thread_stop(move || {
            let _ = stopping.send(());
        })
        .build()
        .unwrap();
    let (entered, ready) = mpsc::channel();
    let writing = entered.clone();
    let (stored, done) = mpsc::channel();
    store.spawn_blocking(move || {
        writing.send(()).unwrap();
        stopped.recv_timeout(STOP_WINDOW).unwrap();
        stored.send(())
    });
    ready.recv_timeout(STOP_WINDOW).unwrap();
    wind_down(store, Instant::now() + STOP_WINDOW);
    assert!(done.try_recv().is_ok());

    let (_answer, prompt) = mpsc::channel::<()>();
    let waiting = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    waiting.spawn_blocking(move || {
        entered.send(()).unwrap();
        prompt.recv_timeout(STOP_WINDOW)
    });
    ready.recv_timeout(STOP_WINDOW).unwrap();
    let start = Instant::now();
    wind_down(waiting, start);
    assert!(start.elapsed() < Duration::from_secs(4));
}

mod fuzz;
