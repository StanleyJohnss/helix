use super::*;

const DAY: i64 = 86_400;

async fn service() -> Result<(tempfile::TempDir, App)> {
    let dir = tempfile::tempdir()?;
    let app = Service::open(dir.path().canonicalize()?, true).await?;
    Ok((dir, app))
}

/// A chat whose only task ran `commands` and then ended as `status`.
fn chat_with(app: &App, title: &str, status: &str, commands: &[(&str, usize)]) -> Result<String> {
    app.transaction(|db| {
        let thread = chats::create(db, &Value::Null, title)?;
        let args = json!({"thread":thread["id"],"mode":"local","text":"Go"});
        let run = commands::new_run(app, db, &args, false)?;
        let run = Run::get(db, s(&run["run"]))?;
        add(app, db, &run, "one", commands)?;
        let ended = matches!(status, "completed" | "failed" | "cancelled").then(now);
        db.execute(
            "UPDATE runs SET status=?,ended=? WHERE id=?",
            params![status, ended, run.id],
        )?;
        Ok(s(&thread["id"]).to_owned())
    })
}

fn add(app: &App, db: &Connection, run: &Run, key: &str, commands: &[(&str, usize)]) -> Result<()> {
    let mut calls = vec![];
    let mut results = vec![];
    for (n, (command, size)) in commands.iter().enumerate() {
        let id = format!("{key}-{n}");
        let args = json!({"op":"bash","command":command}).to_string();
        calls
            .push(json!({"type":"function_call","call_id":id,"name":"workspace","arguments":args}));
        results
            .push(json!({"type":"function_call_output","call_id":id,"output":"x".repeat(*size)}));
    }
    if !calls.is_empty() {
        run.history(db, &app.root).exchange(key, &calls, &results)?;
    }
    Ok(())
}

async fn call(app: &App, cmd: &str, args: Value) -> Result<Value> {
    commands::handle(app, cmd, &args, &uuid()).await
}

async fn get(app: &App) -> Result<Value> {
    call(app, "workflow.get", json!({})).await
}

/// Starts the review the way the window does, with a chat that ends as `status`.
async fn review_chat(app: &App, status: &str) -> Result<String> {
    let thread = uuid();
    let reply = call(app, "usage.workflow_summary", json!({"thread":thread})).await?;
    assert!(reply["summary"].is_string(), "{reply}");
    app.transaction(|db| {
        chats::insert(db, &thread, &Value::Null, "Routine review")?;
        let args = json!({"thread":thread,"mode":"local","text":"Review"});
        let run = commands::new_run(app, db, &args, false)?;
        add(
            app,
            db,
            &Run::get(db, s(&run["run"]))?,
            "r",
            &[("sqlite3 -readonly x", 900_000)],
        )?;
        let ended = (status == "completed" || status == "cancelled").then(now);
        db.execute(
            "UPDATE runs SET status=?,ended=? WHERE id=?",
            params![status, ended, s(&run["run"])],
        )?;
        Ok(())
    })?;
    Ok(thread)
}

#[tokio::test]
async fn either_threshold_shows_the_card_and_only_finished_chats_count() -> Result<()> {
    let (_dir, app) = service().await?;
    let empty = get(&app).await?;
    assert_eq!(
        (empty["enabled"].clone(), empty["due"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(
        (empty["chats"].clone(), empty["reviewed"].clone()),
        (json!(0), json!(false))
    );
    for n in 0..19 {
        chat_with(&app, &format!("Chat {n}"), "completed", &[])?;
    }
    chat_with(&app, "Busy", "running", &[])?;
    chat_with(&app, "Broken", "failed", &[])?;
    let seen = get(&app).await?;
    assert_eq!(
        (seen["chats"].clone(), seen["due"].clone()),
        (json!(19), json!(false))
    );
    let last = chat_with(&app, "Twentieth", "completed", &[])?;
    assert_eq!(get(&app).await?["due"], true);
    call(&app, "thread.delete", json!({"thread":last})).await?;
    assert_eq!(get(&app).await?["due"], false);

    // 49 large results are not enough, and neither are 50 small ones.
    let (_dir, app) = service().await?;
    chat_with(&app, "Large", "running", &[("cat log", 20_000); 49])?;
    assert_eq!(get(&app).await?["due"], false);
    chat_with(&app, "One more", "running", &[("cat log", 1)])?;
    let seen = get(&app).await?;
    assert_eq!(
        (seen["calls"].clone(), seen["due"].clone()),
        (json!(50), json!(true))
    );
    assert_eq!(seen["output_bytes"], 980_001);
    let (_dir, app) = service().await?;
    chat_with(&app, "Small", "completed", &[("ls", 10); 60])?;
    assert_eq!(get(&app).await?["due"], false);
    Ok(())
}

#[tokio::test]
async fn later_and_the_switch_hide_the_card() -> Result<()> {
    let (_dir, app) = service().await?;
    chat_with(&app, "Logs", "completed", &[("cat log", 20_000); 50])?;
    assert_eq!(get(&app).await?["due"], true);
    let later = call(&app, "workflow.later", json!({})).await?;
    assert_eq!(
        (later["due"].clone(), later["calls"].clone()),
        (json!(false), json!(50))
    );
    let stored = load(&app)["snoozed_until"].as_i64().unwrap();
    assert!((stored - now() - SNOOZE).abs() <= 2);
    // The cooldown ends.
    let mut state = load(&app);
    state["snoozed_until"] = json!(now() - 1);
    save(&app, &state)?;
    assert_eq!(get(&app).await?["due"], true);
    // A clock set back leaves no more than one cooldown.
    state["snoozed_until"] = json!(now() + 400 * DAY);
    save(&app, &state)?;
    assert_eq!(get(&app).await?["due"], false);
    assert!(load(&app)["snoozed_until"].as_i64().unwrap() <= now() + SNOOZE);

    state["snoozed_until"] = Value::Null;
    save(&app, &state)?;
    call(&app, "workflow.set", json!({"enabled":false})).await?;
    let off = get(&app).await?;
    assert_eq!(
        (off["enabled"].clone(), off["due"].clone()),
        (json!(false), json!(false))
    );
    assert_eq!(off["calls"], 50);
    assert!(
        call(&app, "workflow.set", json!({"enabled":1}))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_finished_review_starts_the_next_batch_and_does_not_count_itself() -> Result<()> {
    let (_dir, app) = service().await?;
    chat_with(&app, "Logs", "completed", &[("cat log", 20_000); 50])?;
    // Everything so far happened before the review.
    app.transaction(|db| {
        db.execute_batch(
            "UPDATE runs SET ended=ended-60; UPDATE memory_blocks SET observed=observed-60;",
        )?;
        Ok(())
    })?;
    let thread = review_chat(&app, "completed").await?;
    let after = get(&app).await?;
    assert_eq!(after["due"], false);
    assert_eq!(after["reviewed"], true);
    assert_eq!(
        (after["chats"].clone(), after["calls"].clone()),
        (json!(0), json!(0))
    );
    assert!(load(&app)["pending"].is_null());
    // Deleting it later changes nothing.
    call(&app, "thread.delete", json!({"thread":thread})).await?;
    assert_eq!(get(&app).await?["reviewed"], true);

    // A clock that was ahead during a review does not hide later work.
    let mut state = load(&app);
    state["last_workflow_review_at"] = json!(now() + 90 * DAY);
    save(&app, &state)?;
    get(&app).await?;
    assert!(load(&app)["last_workflow_review_at"].as_i64().unwrap() <= now());
    Ok(())
}

#[tokio::test]
async fn a_review_in_progress_or_stopped_keeps_the_count() -> Result<()> {
    let (_dir, app) = service().await?;
    chat_with(&app, "Logs", "completed", &[("cat log", 20_000); 50])?;
    let thread = review_chat(&app, "running").await?;
    let running = get(&app).await?;
    assert_eq!(running["due"], false);
    assert_eq!(running["reviewing"], thread.as_str());
    assert_eq!(running["calls"], 50);
    // A second click or window opens the same chat.
    let again = call(&app, "usage.workflow_summary", json!({"thread":uuid()})).await?;
    assert_eq!(again, json!({"reviewing":thread}));

    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='cancelled' WHERE thread=?",
            [&thread],
        )?;
        Ok(())
    })?;
    let stopped = get(&app).await?;
    assert_eq!(stopped["due"], false);
    assert_eq!(
        (stopped["calls"].clone(), stopped["reviewed"].clone()),
        (json!(50), json!(false))
    );
    assert!(stopped["reviewing"].is_null());
    assert!(load(&app)["snoozed_until"].as_i64().unwrap() > now());

    // Asking the owner to choose counts as a review, even if never answered.
    let thread = review_chat(&app, "waiting").await?;
    app.transaction(|db| {
        db.execute(
            "INSERT INTO questions(id,run,revision,items,status)
             SELECT 'q',id,1,'[]','open' FROM runs WHERE thread=?",
            [&thread],
        )?;
        Ok(())
    })?;
    assert_eq!(get(&app).await?["reviewed"], true);

    // A message that was never sent changes nothing.
    let before = load(&app)["last_workflow_review_at"].clone();
    call(&app, "usage.workflow_summary", json!({"thread":uuid()})).await?;
    assert!(get(&app).await?["reviewing"].is_null());
    assert_eq!(load(&app)["last_workflow_review_at"], before);
    Ok(())
}

#[tokio::test]
async fn the_summary_is_stable_bounded_and_local() -> Result<()> {
    let (_dir, app) = service().await?;
    let commands = [
        ("cargo test --workspace 2>&1 | tail -50", 40_000),
        (
            "curl -H 'Authorization: Bearer sk-SECRET' https://x.test",
            100,
        ),
        ("cargo test --workspace 2>&1 | tail -20", 30_000),
    ];
    let first = chat_with(&app, "Fix \"the\"\nbuild — сборка", "completed", &commands)?;
    for n in 0..30 {
        let title = format!("Chat {n} {}", "long title ".repeat(9));
        let many: Vec<_> = (0..12)
            .map(|n| (format!("tool{n} --flag{n}"), 9_000))
            .collect();
        let many: Vec<_> = many.iter().map(|(c, n)| (c.as_str(), *n)).collect();
        chat_with(&app, &title, "completed", &many)?;
    }
    // A subagent's commands belong to its chat.
    app.transaction(|db| {
        db.execute(
            "INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,grants,status,started,budget,instructions)
             SELECT 'child',thread,id,id,cwd,account,mode,grants,'completed',started,budget,'' FROM runs WHERE thread=?",
            [&first],
        )?;
        let child = Run::get(db, "child")?;
        add(&app, db, &child, "c", &[("cargo test --workspace | tail", 1_000)])
    })?;
    let counted = |db: &Connection| -> Result<Vec<Value>> {
        rows(
            db,
            "SELECT json_array((SELECT count(*) FROM requests),(SELECT count(*) FROM events),
                (SELECT count(*) FROM runs),total_changes())",
            [],
        )
    };
    let before = counted(&app.db.lock())?;
    let busy = app.models.available_permits();
    let summary = call(&app, "usage.workflow_summary", json!({})).await?;
    get(&app).await?;
    let again = call(&app, "usage.workflow_summary", json!({})).await?;
    // Nothing was requested, recorded or written.
    assert_eq!(counted(&app.db.lock())?, before);
    assert_eq!(app.models.available_permits(), busy);
    assert!(!app.root.join(FILE).exists());
    assert_eq!(summary, again);

    let text = summary["summary"].as_str().unwrap();
    assert!(text.chars().count() <= SUMMARY, "{}", text.len());
    assert!(
        !text.contains("SECRET") && !text.contains("x.test"),
        "{text}"
    );
    assert!(text.contains("cargo test --workspace | tail"), "{text}");
    assert!(
        text.contains(&first) && text.contains("Fix \"the\" build — сборка"),
        "{text}"
    );
    assert!(text.contains("sqlite3 -readonly"), "{text}");
    assert_eq!(summary["calls"], 364);
    Ok(())
}

#[tokio::test]
async fn old_work_is_outside_the_window() -> Result<()> {
    let (_dir, app) = service().await?;
    chat_with(&app, "Old", "completed", &[("cat log", 20_000); 50])?;
    app.transaction(|db| {
        db.execute_batch(&format!(
            "UPDATE runs SET ended=ended-{0}; UPDATE memory_blocks SET observed=observed-{0};",
            40 * DAY
        ))?;
        Ok(())
    })?;
    let seen = get(&app).await?;
    assert_eq!(
        (seen["chats"].clone(), seen["calls"].clone()),
        (json!(0), json!(0))
    );
    Ok(())
}
