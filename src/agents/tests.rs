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
async fn activity_callsigns_and_titles_do_not_replace_the_assignment() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let task = "Check these samples. ".repeat(120);
    let args = json!({"task":task,"name":"  North\n\t Star  ",
        "title":"  Review sample data  ","status":"Starting review"});
    call(&app, &run, "agent", args).await?;
    let args = json!({"task":"Read the report.","name":" \n ",
        "title":"  ","status":"Checking the report"});
    call(&app, &run, "agent", args).await?;
    call(&app, &run, "agent", json!({"task":"Check the chart."})).await?;

    let items = activity::subagents(&app.db.lock(), Some(&run.thread))?;
    assert_eq!(items[2]["name"], "North Star");
    assert_eq!(items[2]["event"]["data"]["name"], "North Star");
    assert_eq!(items[2]["title"], "Review sample data");
    assert_eq!(items[2]["event"]["data"]["title"], "Review sample data");
    assert_eq!(items[2]["event"]["text"], task);
    assert_eq!(items[1]["title"], "Checking the report");
    assert!(items[1]["name"].is_null());
    assert_eq!(items[0]["title"], "Check the chart.");
    assert!(items[0]["name"].is_null());
    Ok(())
}

#[tokio::test]
async fn snapshot_keeps_a_bounded_callsign_on_the_child_run() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let name = format!("{}é", "A".repeat(31));
    let args = json!({"task":"Read the report.","name":format!("{name}tail")});
    let child = call(&app, &run, "agent", args).await?["child"].clone();
    let view = snapshot::read(&app, json!({"thread":run.thread})).await?;
    assert_eq!(view["subagents"][0]["name"], name);
    assert_eq!(view["runs"][1]["id"], child);
    assert_eq!(view["runs"][1]["name"], name);
    assert!(view["runs"][0]["name"].is_null());
    Ok(())
}

#[tokio::test]
async fn requests_are_the_same_without_types() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let plain = tools::definitions(&run);
    let expected = plain.iter().find(|t| t["name"] == "agent").unwrap();
    assert_eq!(&schema(&app, &run)?, expected);
    let help = call(&app, &run, "help", json!({"name":"agent"})).await?;
    assert!(help.get("type").is_none() && help.get("types").is_none());
    // Folders without a usable type change nothing either.
    write(&app.home.join("agents"), "notes.txt", "text")?;
    write(
        &app.home.join("agents"),
        "empty.md",
        "---\ndescription: Nothing\n---\n",
    )?;
    assert_eq!(&schema(&app, &run)?, expected);
    let help = call(&app, &run, "help", json!({"name":"agent"})).await?;
    assert!(s(&help["type_issues"][0]).contains("empty.md"), "{help}");
    let error = call(&app, &run, "agent", json!({"task":"Read.","type":"empty"})).await;
    assert!(error.unwrap_err().to_string().contains("Add instructions"));
    Ok(())
}

#[tokio::test]
async fn a_type_adds_instructions_and_effort_to_its_agent_only() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    app.db.lock().execute(
        "UPDATE runs SET instructions='Project rules.',effort='high' WHERE id=?",
        [&run.id],
    )?;
    let run = Run::get(&app.db.lock(), &run.id)?;
    let dir = app.home.join("agents");
    write(
        &dir,
        "reviewer.md",
        "---\ndescription: 'Finds bugs'\neffort: low\nmodel: other\n---\nReport only defects.\n",
    )?;
    write(
        &dir,
        "проверка.md",
        "---\ndescription: Check facts\n---\nCite sources.\n",
    )?;
    write(
        &dir,
        "bad.md",
        "---\ndescription: Slow\neffort: enormous\n---\nThink.\n",
    )?;
    assert_eq!(
        schema(&app, &run)?["parameters"]["properties"]["type"]["enum"],
        json!(["bad", "reviewer", "проверка"])
    );
    let help = call(&app, &run, "help", json!({"name":"agent"})).await?;
    assert_eq!(
        help["types"][1],
        json!({"name":"reviewer","description":"Finds bugs","effort":"low","source":"~/.helix/agents"})
    );

    let made = call(
        &app,
        &run,
        "agent",
        json!({"task":"Read.","type":"reviewer"}),
    )
    .await?;
    assert_eq!(made["type"], "reviewer");
    let child = Run::get(&app.db.lock(), s(&made["child"]))?;
    assert_eq!(
        (&child.effort, &child.model),
        (&Some("low".into()), &run.model)
    );
    let request = inference::request(&child, &app.db.lock(), &app)?.to_string();
    for text in ["Project rules.", "Report only defects."] {
        assert!(request.contains(text), "{text}");
    }
    // The file is read once: an edit does not change an agent at work.
    write(
        &dir,
        "reviewer.md",
        "---\ndescription: x\n---\nSomething else.\n",
    )?;
    let request = inference::request(&child, &app.db.lock(), &app)?.to_string();
    assert!(request.contains("Report only defects."));
    let lead = inference::request(&run, &app.db.lock(), &app)?.to_string();
    assert!(!lead.contains("Report only defects."));

    let made = call(
        &app,
        &run,
        "agent",
        json!({"task":"Read.","type":"проверка"}),
    )
    .await?;
    let child = Run::get(&app.db.lock(), s(&made["child"]))?;
    assert_eq!(child.effort.as_deref(), Some("high"));

    let made = call(&app, &run, "agent", json!({"task":"Read."})).await?;
    assert!(made.get("type").is_none());
    let child = Run::get(&app.db.lock(), s(&made["child"]))?;
    assert_eq!(child.instructions, "Project rules.");

    let before = Run::get(&app.db.lock(), &run.id)?.budget;
    for (kind, text) in [
        ("bad", "effort enormous"),
        ("missing", "Available: bad, reviewer"),
    ] {
        let error = call(&app, &run, "agent", json!({"task":"Read.","type":kind})).await;
        let error = error.unwrap_err().to_string();
        assert!(error.contains(text), "{error}");
    }
    assert_eq!(Run::get(&app.db.lock(), &run.id)?.budget, before);
    Ok(())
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
