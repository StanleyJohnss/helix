use super::*;

async fn service() -> Result<(tempfile::TempDir, App)> {
    let dir = tempfile::tempdir()?;
    let app = Service::open(dir.path().canonicalize()?, true).await?;
    Ok((dir, app))
}

fn current(app: &App) -> String {
    s(&app.profiles.lock()["provider"]["account"]).to_owned()
}

/// The saved batch of the signed-in account.
fn saved(app: &App) -> Value {
    load(app)["accounts"][current(app)].clone()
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

#[tokio::test]
async fn only_the_signed_in_account_is_counted_and_summarised() -> Result<()> {
    let (_dir, app) = service().await?;
    chat_with(&app, "Mine", "completed", &[("cat log", 100)])?;
    let other = chat_with(&app, "Theirs", "completed", &[("cat log", 20_000); 60])?;
    app.db
        .lock()
        .execute("UPDATE runs SET account='someone' WHERE thread=?", [&other])?;
    let seen = get(&app).await?;
    assert_eq!(
        (
            seen["chats"].clone(),
            seen["calls"].clone(),
            seen["due"].clone()
        ),
        (json!(1), json!(1), json!(false))
    );
    let summary = call(&app, "usage.workflow_summary", json!({})).await?;
    let text = s(&summary["summary"]);
    assert!(
        text.contains("Mine") && !text.contains("Theirs") && !text.contains(&other),
        "{text}"
    );

    // Each account keeps its own batch and cooldown.
    call(&app, "workflow.later", json!({})).await?;
    let first = current(&app);
    app.profiles.lock()["provider"]["account"] = json!("someone");
    let theirs = get(&app).await?;
    assert_eq!(
        (theirs["calls"].clone(), theirs["due"].clone()),
        (json!(60), json!(true))
    );
    app.profiles.lock()["provider"]["account"] = json!(first);
    assert!(saved(&app)["snoozed_until"].as_i64().unwrap() > now());
    Ok(())
}
