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
