use super::*;
use crate::tests::setup;

fn write(dir: &Path, name: &str, text: &str) -> Result<()> {
    fs::create_dir_all(dir)?;
    Ok(fs::write(dir.join(name), text)?)
}

fn schema(app: &App, run: &Run) -> Result<Value> {
    let request = inference::request(run, &app.db.lock(), app)?;
    let tools = request["tools"].as_array().unwrap();
    Ok(tools
        .iter()
        .find(|t| t["name"] == "agent")
        .cloned()
        .unwrap_or_default())
}

async fn call(app: &App, run: &Run, tool: &str, args: Value) -> Result<Value> {
    tools::execute(app, run, &uuid(), tool, args, &CancellationToken::new()).await
}

#[tokio::test]
async fn project_types_need_trust() -> Result<()> {
    let (tmp, app, run) = setup().await?;
    let outside = tempfile::tempdir()?;
    let path = outside.path().canonicalize()?;
    let project = commands::handle(
        &app,
        "project.create",
        &json!({"name":"Folder","path":path}),
        &uuid(),
    )
    .await?;
    app.db.lock().execute(
        "UPDATE threads SET project=? WHERE id=?",
        params![s(&project["id"]), run.thread],
    )?;
    let run = Run::get(&app.db.lock(), &run.id)?;
    write(
        &app.home.join("agents"),
        "tester.md",
        "---\ndescription: Mine\n---\nMine.\n",
    )?;
    let local = path.join(".helix/agents");
    write(
        &local,
        "tester.md",
        "---\ndescription: Theirs\n---\nTheirs.\n",
    )?;
    write(&local, "local.md", "---\ndescription: Local\n---\nLocal.\n")?;
    let names = || {
        Ok::<_, anyhow::Error>(
            schema(&app, &run)?["parameters"]["properties"]["type"]["enum"].clone(),
        )
    };
    assert_eq!(names()?, json!(["tester"]));
    let marker = tmp.path().join("projects").join(s(&project["id"]));
    fs::create_dir_all(&marker)?;
    fs::write(marker.join("trusted"), "")?;
    assert_eq!(names()?, json!(["local", "tester"]));
    let help = call(&app, &run, "help", json!({"name":"agent"})).await?;
    assert_eq!(help["types"][1]["description"], "Theirs");

    // A broken project file does not start the owner's type of that name.
    write(&local, "tester.md", "Theirs.\n")?;
    assert_eq!(names()?, json!(["local"]));
    let error = call(&app, &run, "agent", json!({"task":"Read.","type":"tester"})).await;
    assert!(error.unwrap_err().to_string().contains("Add a description"));

    // Mac apps store some letters as two characters; the name is one.
    write(
        &local,
        "крити\u{306}.md",
        "---\ndescription: Split\n---\nSplit.\n",
    )?;
    assert_eq!(names()?, json!(["local", "крит\u{439}"]));
    let args = json!({"task":"Read.","type":"крит\u{439}"});
    assert_eq!(
        call(&app, &run, "agent", args).await?["type"],
        "крит\u{439}"
    );
    Ok(())
}

#[tokio::test]
async fn the_role_pins_its_fork_budget_and_catalog_settings_across_restart() -> Result<()> {
    let (tmp, app, run) = setup().await?;
    let dir = app.home.join("agents");
    write(
        &dir,
        "tester.md",
        "---\ndescription: Test\nworkspace: fork\nbudget: 9\nmodel: gpt-6.2-astra\neffort: high\nspeed: ultrafast\n---\nCheck the task.",
    )?;
    let made = call(&app, &run, "agent", json!({
        "task":"Check", "type":"tester", "budget":100, "workspace":"shared", "model":"fixture-mini"
    })).await?;
    assert_eq!(made["workspace"], "fork");
    assert_eq!(made["budget"], 9);
    fs::remove_file(dir.join("tester.md"))?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let snapshot = snapshot::read(&app, json!({"thread":run.thread})).await?;
    let agent = snapshot["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == made["child"])
        .unwrap();
    assert_eq!(agent["speed"], "ultrafast");
    let db = app.db.lock();
    let child = Run::get(&db, required(&made, "child")?)?;
    let parent = Run::get(&db, &run.id)?;
    assert_eq!(parent.model, run.model);
    assert_eq!(parent.speed, run.speed);
    assert_eq!(parent.budget, run.budget - 9);
    assert_eq!(child.budget, 9);
    assert_ne!(child.cwd, parent.cwd);
    assert_eq!(child.fork.as_deref(), Some(required(&made, "fork")?));
    let request = inference::request(&child, &db, &app)?;
    assert_eq!(request["model"], "gpt-6.2-astra");
    assert_eq!(request["reasoning"]["effort"], "high");
    assert_eq!(request["service_tier"], "ultrafast");
    Ok(())
}

#[tokio::test]
async fn unknown_or_incompatible_role_settings_never_reserve_a_child() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let dir = app.home.join("agents");
    app.db.lock().execute(
        "UPDATE events SET data=json_set(data,'$.speed','priority') WHERE run=? AND kind='user'",
        [&run.id],
    )?;
    let run = Run::get(&app.db.lock(), &run.id)?;
    assert_eq!(run.speed.as_deref(), Some("priority"));
    for (header, problem) in [
        ("model: missing", "model"),
        ("model: fixture-mini", "speed"),
        (
            "model: fixture-mini\nspeed: standard\neffort: max",
            "effort",
        ),
        ("budget: 0", "budget"),
        ("workspace: typo", "workspace"),
    ] {
        write(
            &dir,
            "tester.md",
            &format!("---\ndescription: Test\n{header}\n---\nCheck."),
        )?;
        let err = call(&app, &run, "agent", json!({"type":"tester","task":"Check"}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains(problem), "{err}");
    }
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.budget, run.budget);
    write(
        &dir,
        "tester.md",
        "---\ndescription: Test\nmodel: fixture-mini\nspeed: standard\neffort: minimal\n---\nCheck.",
    )?;
    let made = call(&app, &run, "agent", json!({"type":"tester","task":"Check"})).await?;
    let child = Run::get(&app.db.lock(), required(&made, "child")?)?;
    assert_eq!(child.speed, None);
    assert_eq!(child.context_window, Some(128_000));
    Ok(())
}
