//! Real repositories and a disposable service database, with no provider.
use super::*;

async fn call(app: &App, command: &str, args: &Value) -> Result<Value> {
    commands::handle(app, command, args, &uuid()).await
}

async fn fixture(subdir: &str) -> Result<(World, App, String)> {
    let world = World::new().await?;
    let project = world.dir().join(subdir);
    fs::create_dir_all(&project)?;
    fs::write(project.join("notes.txt"), "original\n")?;
    world.put("AGENTS.md", "Rules from the base branch.")?;
    world.put(".gitignore", "private.local\n")?;
    world.git(&["add", "-A"])?;
    world.git(&["commit", "-qm", "Initial"])?;
    let home = world.tmp.path().join("service");
    fs::create_dir(&home)?;
    let app = Service::open(home.canonicalize()?, true).await?;
    let linked = call(
        &app,
        "project.create",
        &json!({"name":"Example","path":project}),
    )
    .await?;
    Ok((world, app, required(&linked, "id")?.to_owned()))
}

async fn create(app: &App, project: &str, thread: &str, branch: &str) -> Result<Value> {
    let response = call(
        app,
        "git.worktree_create",
        &json!({
            "project":project, "thread":thread, "branch":branch, "base":"main"
        }),
    )
    .await?;
    let tree = &response["worktree"];
    assert_eq!(tree["branch"], branch, "{response}");
    assert_eq!(tree["pr_base"], "main");
    Ok(tree.clone())
}

fn scope(tree: &Value) -> Value {
    json!({"project":tree["project"], "thread":tree["thread"], "worktree":tree["id"]})
}

async fn start(app: &App, tree: &Value, first: bool) -> Result<Run> {
    let mut args = scope(tree);
    args["text"] = json!("Edit the notes");
    let receipt = call(app, if first { "chat.start" } else { "send" }, &args).await?;
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&receipt["run"])],
        )?;
        Run::get(db, s(&receipt["run"]))
    })
}

async fn execute(app: &App, run: &Run, args: Value) -> Result<Value> {
    tools::execute(app, run, &uuid(), "workspace", args, &app.shutdown).await
}

#[tokio::test]
async fn worktrees_isolate_two_chats_across_a_restart() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    let (a, b) = (uuid(), uuid());
    let (first, second) = tokio::try_join!(
        create(&app, &project, &a, "helix/первая"),
        create(&app, &project, &b, "helix/second")
    )?;
    assert_ne!(first["path"], second["path"]);
    assert_eq!(first["draft"], true);
    let stale = json!({"project":project,"thread":a,"worktree":null,"all":true});
    assert!(call(&app, "git.stage", &stale).await.is_err());
    assert!(chats::list(&app.db.lock(), None)?.is_empty());
    let listing = call(&app, "git.worktree_list", &json!({"project":project})).await?;
    assert_eq!(listing["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(listing["current"], "main");
    let (left, right) = tokio::try_join!(start(&app, &first, true), start(&app, &second, true))?;
    assert_eq!(json!(left.cwd), first["path"]);
    assert_eq!(json!(right.cwd), second["path"]);
    assert!(
        call(&app, "git.worktree_remove", &scope(&first))
            .await
            .is_err()
    );
    let (bash, code) = tokio::try_join!(
        execute(
            &app,
            &left,
            json!({"op":"bash","command":"printf left > notes.txt; printf first > 'file one'"})
        ),
        execute(
            &app,
            &right,
            json!({"op":"code","script":"bash('printf right > notes.txt')"})
        )
    )?;
    assert_eq!(
        fs::read_to_string(left.cwd.join("notes.txt"))?,
        "left",
        "{bash}"
    );
    assert_eq!(
        fs::read_to_string(right.cwd.join("notes.txt"))?,
        "right",
        "{code}"
    );
    assert_eq!(
        fs::read_to_string(world.dir().join("notes.txt"))?,
        "original\n"
    );
    assert_eq!(world.git(&["status", "--porcelain"])?, "");
    let mut stage = scope(&first);
    stage["paths"] = json!(["notes.txt"]);
    let staged = call(&app, "git.stage", &stage).await?;
    assert_eq!(staged["staged_count"], 1);
    assert_eq!(
        call(&app, "git.status", &scope(&second)).await?["staged_count"],
        0
    );
    for (tree, text, count) in [(&first, "left", 2), (&second, "right", 1)] {
        let review = call(&app, "project.changes", &scope(tree)).await?;
        let files = review["files"].as_array().unwrap();
        assert_eq!(files.len(), count, "{review}");
        assert!(
            files
                .iter()
                .any(|file| s(&file["diff"]).contains(&format!("+{text}")))
        );
        assert_eq!(review["workspace"], tree["path"]);
        assert!(call(&app, "project.discard", &scope(tree)).await.is_err());
    }
    for run in [&left, &right] {
        call(&app, "cancel", &json!({"run":run.id})).await?;
    }
    // Simulate a restart between checkout and the final SQLite write.
    app.db.lock().execute(
        "UPDATE chat_worktrees SET phase='adding',identity=NULL WHERE thread=?",
        [&a],
    )?;
    let root = app.root.clone();
    drop(app);
    let app = Service::open(root, true).await?;
    let resumed = call(&app, "git.worktree_status", &scope(&first)).await?;
    assert_eq!(resumed["worktree"]["phase"], "ready");
    let snapshot = call(&app, "snapshot", &json!({"thread":a})).await?;
    let chat = snapshot["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == a)
        .unwrap();
    assert_eq!(chat["worktree"]["id"], first["id"]);
    let next = start(&app, &first, false).await?;
    assert_eq!(next.cwd, left.cwd);
    assert_eq!(fs::read_to_string(next.cwd.join("notes.txt"))?, "left");
    let db = app.db.lock();
    assert_eq!(
        db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert!(!db.prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}

#[tokio::test]
async fn removal_keeps_local_work_and_leaves_the_published_branch() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    world.remote()?;
    let tree = create(&app, &project, &uuid(), "helix/project").await?;
    let path = Path::new(required(&tree, "path")?);
    let args = scope(&tree);
    fs::write(path.join("private.local"), "keep me")?;
    let status = call(&app, "git.worktree_status", &args).await?;
    assert_eq!(status["worktree"]["ignored"], true);
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    assert_eq!(fs::read_to_string(path.join("private.local"))?, "keep me");
    fs::remove_file(path.join("private.local"))?;
    world.git_in(path, &["update-index", "--assume-unchanged", "notes.txt"])?;
    fs::write(path.join("notes.txt"), "hidden edit\n")?;
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    assert_eq!(fs::read_to_string(path.join("notes.txt"))?, "hidden edit\n");
    world.git_in(
        path,
        &["update-index", "--no-assume-unchanged", "notes.txt"],
    )?;
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    let mut stage = args.clone();
    stage["all"] = json!(true);
    let state = call(&app, "git.stage", &stage).await?;
    let mut commit = args.clone();
    commit["message"] = json!("Worktree commit");
    commit["index"] = state["index"].clone();
    let committed = call(&app, "git.commit", &commit).await?;
    let status = call(&app, "git.worktree_status", &args).await?;
    assert_eq!(status["worktree"]["ahead"], 1, "{status}");
    assert_eq!(status["worktree"]["removable"], false);
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    let changes = call(&app, "project.changes", &args).await?;
    assert!(s(&changes["files"][0]["diff"]).contains("hidden edit"));
    let mut push = push_args(&committed);
    push.as_object_mut()
        .unwrap()
        .extend(args.as_object().unwrap().clone());
    call(&app, "git.push", &push).await?;
    assert_eq!(
        call(&app, "git.worktree_status", &args).await?["worktree"]["pushed"],
        true
    );
    call(&app, "git.worktree_remove", &args).await?;
    assert!(!path.exists());
    assert_eq!(
        world.git(&["rev-parse", "helix/project"])?,
        committed["head"]
    );
    assert!(call(&app, "git.stage", &stage).await.is_err());
    assert_eq!(world.git(&["status", "--porcelain"])?, "");
    Ok(())
}

#[tokio::test]
async fn removal_detects_hidden_deletions_but_accepts_sparse_paths() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    let tree = create(&app, &project, &uuid(), "helix/missing").await?;
    let path = Path::new(required(&tree, "path")?);
    let args = scope(&tree);
    world.git_in(path, &["update-index", "--assume-unchanged", "notes.txt"])?;
    fs::remove_file(path.join("notes.txt"))?;
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    assert!(path.exists() && !path.join("notes.txt").exists());
    world.git_in(
        path,
        &["update-index", "--no-assume-unchanged", "notes.txt"],
    )?;
    world.git_in(path, &["update-index", "--skip-worktree", "notes.txt"])?;
    call(&app, "git.worktree_remove", &args).await?;
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn removal_keeps_ignored_files_created_during_the_final_diff() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    let tree = create(&app, &project, &uuid(), "helix/filter").await?;
    let path = Path::new(required(&tree, "path")?);
    world.put(".git/info/attributes", "notes.txt filter=late\n")?;
    // Only write when checking the temporary index, after the status scan.
    world.git(&[
        "config",
        "filter.late.clean",
        r#"case "$GIT_INDEX_FILE" in ""|*/worktrees/*/index) ;; *) printf keep > private.local ;; esac; cat"#,
    ])?;
    let args = scope(&tree);
    let status = call(&app, "git.worktree_status", &args).await?;
    assert_eq!(status["worktree"]["removable"], true, "{status}");
    assert!(call(&app, "git.worktree_remove", &args).await.is_err());
    assert_eq!(fs::read_to_string(path.join("private.local"))?, "keep");
    Ok(())
}

#[tokio::test]
async fn deleting_a_chat_detaches_its_dirty_checkout_without_deleting_files() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    let chat = call(&app, "thread.create", &json!({"project":project})).await?;
    let tree = create(&app, &project, s(&chat["id"]), "helix/keep").await?;
    let path = Path::new(required(&tree, "path")?);
    fs::write(path.join("local"), "pending")?;
    let mut args = scope(&tree);
    args["project"] = Value::Null;
    assert!(call(&app, "thread.assign", &args).await.is_err());
    call(&app, "thread.delete", &scope(&tree)).await?;
    let list = call(&app, "git.worktree_list", &json!({"project":project})).await?;
    let orphan = &list["worktrees"][0];
    assert_eq!(orphan["thread"], Value::Null);
    assert_eq!(orphan["draft"], false);
    assert!(
        call(&app, "git.worktree_remove", &scope(orphan))
            .await
            .is_err()
    );
    call(&app, "project.delete", &json!({"project":project})).await?;
    assert_eq!(fs::read_to_string(path.join("local"))?, "pending");
    assert!(world.git(&["worktree", "list"])?.contains("helix/keep"));
    Ok(())
}

#[tokio::test]
async fn nested_project_uses_the_branchs_rules_and_rejects_a_replaced_tree() -> Result<()> {
    let (world, app, project) = fixture("folder with spaces").await?;
    world.put("AGENTS.md", "Do not read the other checkout.")?;
    let tree = create(&app, &project, &uuid(), "helix/nested").await?;
    let root = Path::new(required(&tree, "path")?);
    let run = start(&app, &tree, true).await?;
    assert_eq!(run.cwd, root.join("folder with spaces"));
    assert!(run.instructions.contains("Rules from the base branch."));
    assert!(!run.instructions.contains("Do not read"));
    let moved = root.with_extension("moved");
    fs::rename(root, &moved)?;
    std::os::unix::fs::symlink(world.dir(), root)?;
    assert!(call(&app, "git.status", &scope(&tree)).await.is_err());
    assert!(call(&app, "project.changes", &scope(&tree)).await.is_err());
    assert!(workspace::Selection::new(&app, &run, &json!({})).is_err());
    assert_eq!(
        fs::read_to_string(world.dir().join("folder with spaces/notes.txt"))?,
        "original\n"
    );
    Ok(())
}

#[tokio::test]
async fn forks_rewind_and_undo_use_only_the_chats_checkout() -> Result<()> {
    let (world, app, project) = fixture("").await?;
    let thread = uuid();
    let tree = create(&app, &project, &thread, "helix/history").await?;
    let run = start(&app, &tree, true).await?;
    let fork = execute(&app, &run, json!({"op":"fork","action":"create"})).await?;
    let fork_path = Path::new(required(&fork, "path")?);
    assert_eq!(
        world.git_in(fork_path, &["rev-parse", "--show-toplevel"])?,
        fork_path.to_str().unwrap()
    );
    fs::write(
        fork_path.join("notes.txt"),
        "fork edit
",
    )?;
    let merged = execute(
        &app,
        &run,
        json!({"op":"fork","action":"apply","fork":fork["fork"]}),
    )
    .await?;
    assert_eq!(merged["files"], json!(["notes.txt"]), "{merged}");
    assert_eq!(
        fs::read_to_string(run.cwd.join("notes.txt"))?,
        "fork edit
"
    );
    let message: i64 = app.db.lock().query_row(
        "SELECT min(id) FROM events WHERE run=? AND kind='user'",
        [&run.id],
        |r| r.get(0),
    )?;
    call(&app, "cancel", &json!({"run":run.id})).await?;
    let before = call(
        &app,
        "rewind.apply",
        &json!({"thread":thread,"event":message,"files":true}),
    )
    .await?;
    assert_eq!(before["errors"], json!([]), "{before}");
    assert_eq!(
        fs::read_to_string(run.cwd.join("notes.txt"))?,
        "original
"
    );
    call(&app, "rewind.undo", &json!({"id":before["id"]})).await?;
    assert_eq!(
        fs::read_to_string(run.cwd.join("notes.txt"))?,
        "fork edit
"
    );
    assert_eq!(world.git(&["status", "--porcelain"])?, "");
    assert_eq!(
        call(&app, "git.status", &scope(&tree)).await?["branch"],
        tree["branch"]
    );
    Ok(())
}

#[tokio::test]
async fn turn_undo_targets_only_the_worktrees_project_subfolder() -> Result<()> {
    let (world, app, project) = fixture("nested").await?;
    let linked = world.tmp.path().canonicalize()?.join("linked");
    fs::create_dir(&linked)?;
    call(
        &app,
        "project.folders",
        &json!({"project":project,"previous":[],"folders":[linked]}),
    )
    .await?;
    call(
        &app,
        "project.trust",
        &json!({"project":project,"trusted":true}),
    )
    .await?;
    let tree = create(&app, &project, &uuid(), "helix/task").await?;
    let run = start(&app, &tree, true).await?;
    let edit = "printf 'one\\ntwo\\n' > notes.txt";
    execute(&app, &run, json!({"op":"bash","command":edit})).await?;
    execute(
        &app,
        &run,
        json!({"op":"bash","command":edit,"folder":linked}),
    )
    .await?;
    let changes = workspace::changes::prepare(&app, &run, &app.shutdown)
        .await?
        .context("Missing worktree changes")?;
    app.transaction(|db| {
        changes.commit(db, &run.id)?;
        finish(db, &run.id, "completed", None)
    })?;
    let args = json!({"run":run.id,"thread":run.thread});
    let summary = call(&app, "turn.changes", &args).await?;
    assert_eq!(summary["root"], tree["cwd"]);
    assert_eq!(summary["count"], 1);
    assert_eq!(summary["files"][0]["path"], "notes.txt");
    let status = call(&app, "git.status", &scope(&tree)).await?;
    assert_eq!(status["unstaged"][0]["path"], "nested/notes.txt");
    assert_eq!(status["unstaged"][0]["added"], 2);
    assert_eq!(status["unstaged"][0]["removed"], 1);
    world.put("nested/notes.txt", "one\ntwo\n")?;
    let other = json!({"run":run.id,"thread":uuid()});
    assert!(call(&app, "turn.undo", &other).await.is_err());
    // Git still recognizes the worktree when only its project subfolder
    // has been replaced. Do not undo against identical bytes there.
    let saved = run.cwd.with_extension("saved");
    fs::rename(&run.cwd, &saved)?;
    fs::create_dir(&run.cwd)?;
    fs::write(run.cwd.join("notes.txt"), "one\ntwo\n")?;
    assert!(call(&app, "turn.undo", &args).await.is_err());
    assert_eq!(fs::read_to_string(run.cwd.join("notes.txt"))?, "one\ntwo\n");
    fs::rename(&run.cwd, run.cwd.with_extension("replacement"))?;
    fs::rename(&saved, &run.cwd)?;
    assert_eq!(call(&app, "turn.undo", &args).await?["undone"], true);
    assert_eq!(fs::read_to_string(run.cwd.join("notes.txt"))?, "original\n");
    assert_eq!(
        fs::read_to_string(world.dir().join("nested/notes.txt"))?,
        "one\ntwo\n"
    );
    assert_eq!(fs::read_to_string(linked.join("notes.txt"))?, "one\ntwo\n");
    Ok(())
}
