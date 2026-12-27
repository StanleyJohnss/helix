use super::*;
use crate::tests::setup;
use std::os::unix::fs::symlink;

async fn call(app: &App, r: &Run, a: Value) -> Result<Value> {
    tools::execute(app, r, &uuid(), "workspace", a, &app.shutdown).await
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let status = shadow::git(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .status()?;
    ensure!(status.success(), "Git setup failed");
    Ok(())
}

#[tokio::test]
async fn baseline_recovers_dirty_and_untracked_sources_without_touching_the_project_index()
-> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    git(root, &["init", "--quiet", "--template="])?;
    let source = root.join("source");
    fs::write(&source, "committed\n")?;
    git(root, &["add", "source"])?;
    git(root, &["commit", "-qm", "Original"])?;
    fs::write(&source, "staged\n")?;
    git(root, &["add", "source"])?;
    fs::write(&source, "owner dirty\ncontext\nother\n")?;
    fs::write(root.join("untracked"), "owner\n")?;
    fs::write(root.join(".gitignore"), ".env\n")?;
    for name in ["target", "node_modules"] {
        fs::create_dir(root.join(name))?;
        fs::write(root.join(name).join("cached"), "keep")?;
    }
    fs::write(root.join(".env"), "local")?;
    File::create(root.join("large.bin"))?.set_len(5 * 1024 * 1024 + 1)?;
    let index = fs::read(root.join(".git/index"))?;
    let head = fs::read(root.join(".git/HEAD"))?;
    assert!(baseline_id(&app.db.lock(), &r.id)?.is_none());
    // Concurrent first actions share a single checkpoint.
    tokio::try_join!(
        baseline(&app, &r, &app.shutdown),
        baseline(&app, &r, &app.shutdown)
    )?;
    let start = call(&app, &r, json!({"op":"snapshot","action":"list"})).await?;
    let baseline = &start["baseline"];
    assert!(baseline.is_string());
    let list = start["snapshots"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["kind"], "baseline");
    assert_eq!(list[0]["changed_files"], 3);
    assert_eq!(list[0]["skipped_large_files"], json!(["large.bin"]));
    let before = Observation::start(&app, &r, &app.shutdown).await?.unwrap();
    fs::write(&source, "command\ncontext\nother\n")?;
    fs::remove_file(root.join("untracked"))?;
    fs::write(root.join("added"), "agent")?;
    before.finish(&app, &r).await?;
    fs::write(&source, "command\ncontext\nowner later\n")?;
    fs::write(root.join(".env"), "local later")?;
    let result = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":baseline}),
    )
    .await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["head_changed"], false);
    assert_eq!(
        fs::read_to_string(&source)?,
        "owner dirty\ncontext\nowner later\n"
    );
    assert_eq!(fs::read_to_string(root.join("untracked"))?, "owner\n");
    assert!(!root.join("added").exists());
    assert_eq!(fs::read_to_string(root.join(".env"))?, "local later");
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    assert_eq!(fs::read(root.join(".git/HEAD"))?, head);
    let undo = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":result["safety_snapshot"]}),
    )
    .await?;
    assert_eq!(undo["ok"], true, "{undo}");
    assert_eq!(
        fs::read_to_string(&source)?,
        "command\ncontext\nowner later\n"
    );
    assert!(root.join("added").exists() && !root.join("untracked").exists());
    Ok(())
}

#[tokio::test]
async fn explicit_history_branches_keeps_json_and_reports_restore_conflicts_and_head_changes()
-> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let path = r.cwd.join("trial");
    git(&r.cwd, &["init", "--quiet", "--template="])?;
    fs::write(&path, "first\n")?;
    let first = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"create","label":"first",
        "metadata":{"score":3,"params":[true,"a"]}}),
    )
    .await?;
    let id = &first["id"];
    let edit = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"metadata","id":id,"metadata":{"score":4}}),
    )
    .await?;
    assert_eq!(edit["metadata"], json!({"score":4,"params":[true,"a"]}));
    call(
        &app,
        &r,
        json!({"op":"snapshot","action":"pin","id":id,"pinned":true}),
    )
    .await?;
    fs::write(&path, "second\n")?;
    let next = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    assert_eq!(next["parent"], *id);
    assert_eq!(next["insertions"], 1);
    assert_eq!(next["deletions"], 1);
    let branch = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"create","parent":id}),
    )
    .await?;
    assert_eq!(branch["parent"], *id);
    let tree = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"list","format":"tree","metadata":true}),
    )
    .await?;
    let parent = &tree["tree"][1];
    assert_eq!(parent["depth"], 1);
    assert_eq!(parent["children"], json!([next["id"], branch["id"]]));
    assert_eq!(parent["children"].as_array().unwrap().len(), 2);
    assert_eq!(parent["metadata"], edit["metadata"]);
    assert_eq!(parent["pinned"], true);
    let diff = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"diff","from":id,"to":next["id"],"format":"patch"}),
    )
    .await?;
    assert!(s(&diff["patch"]).contains("+second"));
    fs::write(&path, "owner\n")?;
    git(&r.cwd, &["add", "trial"])?;
    git(&r.cwd, &["commit", "-qm", "Owner"])?;
    let undo = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":id}),
    )
    .await?;
    assert_eq!(undo["conflicts"], json!(["trial"]));
    assert_eq!(undo["head_changed"], true);
    assert_eq!(fs::read_to_string(&path)?, "owner\n");
    assert!(undo["safety_snapshot"].is_string());
    Ok(())
}

#[test]
fn refuse_home_and_volume_root_before_enumerating_files() -> Result<()> {
    for root in [
        PathBuf::from("/"),
        std::env::home_dir().unwrap().canonicalize()?,
    ] {
        assert!(check_root(&root).unwrap_err().to_string().contains("$HOME"));
    }
    Ok(())
}

#[tokio::test]
async fn independent_forks_transfer_only_selected_sources_and_preserve_owner_edits() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let project = &r.cwd;
    fs::create_dir(project.join("node_modules"))?;
    fs::write(project.join("node_modules/a"), "dependency")?;
    fs::write(project.join(".gitignore"), ".env\n")?;
    fs::write(project.join(".env"), "local")?;
    fs::write(project.join("one"), "old\nb\nc\n")?;
    fs::write(project.join("two"), "old\n")?;
    let old = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    fs::write(project.join("one"), "a\nb\nc\n")?;
    fs::write(project.join("newer"), "new")?;
    let from = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":old["id"],"mode":"fork"}),
    )
    .await?;
    let old_copy = Path::new(required(&from, "path")?);
    assert_eq!(fs::read_to_string(old_copy.join("one"))?, "old\nb\nc\n");
    assert!(!old_copy.join("newer").exists());
    assert_eq!(
        fs::read_to_string(old_copy.join("node_modules/a"))?,
        "dependency"
    );
    assert_eq!(fs::read_to_string(old_copy.join(".env"))?, "local");
    let copy = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let fork = &copy["fork"];
    let path = Path::new(required(&copy, "path")?);
    fs::write(path.join("one"), "A\nb\nc\n")?;
    fs::write(path.join("two"), "fork\n")?;
    fs::write(path.join("node_modules/a"), "never copy")?;
    fs::write(path.join(".env"), "fork config")?;
    fs::write(path.join("added"), "from fork\n")?;
    let nested = call(&app, &r, json!({"op":"fork","action":"create","from":fork})).await?;
    assert_eq!(
        fs::read_to_string(Path::new(required(&nested, "path")?).join("two"))?,
        "fork\n"
    );
    fs::write(path.join("Отчёт.txt"), "итог\n")?;
    let named = call(
        &app,
        &r,
        json!({"op":"fork","action":"diff","fork":fork,"format":"patch","files":["Отчёт.txt"]}),
    )
    .await?;
    assert!(s(&named["patch"]).contains("+++ b/Отчёт.txt"), "{named}");
    fs::remove_file(path.join("Отчёт.txt"))?;
    let summary = call(&app, &r, json!({"op":"fork","action":"diff","fork":fork})).await?;
    assert_eq!(summary["files"], json!(["added", "one", "two"]));
    let patch=call(&app,&r,json!({"op":"fork","action":"diff","from":from["fork"],"to":fork,"format":"patch","files":["one"]})).await?;
    assert_eq!(patch["changed_files"], 1);
    assert!(s(&patch["patch"]).contains("-old"));
    fs::write(project.join("one"), "a\nB\nc\n")?;
    fs::write(project.join("unrelated"), "unrelated")?;
    let first = call(
        &app,
        &r,
        json!({"op":"fork","action":"apply","fork":fork,"files":["one"]}),
    )
    .await?;
    assert_eq!(first["files"], json!(["one"]), "{first}");
    assert_eq!(fs::read_to_string(project.join("one"))?, "A\nB\nc\n");
    assert_eq!(fs::read_to_string(project.join("two"))?, "old\n");
    assert!(!project.join("added").exists());
    let full = call(&app, &r, json!({"op":"fork","action":"apply","fork":fork})).await?;
    assert_eq!(full["ok"], true, "{full}");
    assert_eq!(fs::read_to_string(project.join("two"))?, "fork\n");
    assert_eq!(fs::read_to_string(project.join("added"))?, "from fork\n");
    assert_eq!(fs::read_to_string(project.join(".env"))?, "local");
    assert_eq!(
        fs::read_to_string(project.join("node_modules/a"))?,
        "dependency"
    );
    let undo = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":first["safety_snapshot"]}),
    )
    .await?;
    assert_eq!(undo["ok"], true, "{undo}");
    assert_eq!(fs::read_to_string(project.join("one"))?, "a\nB\nc\n");
    assert_eq!(fs::read_to_string(project.join("unrelated"))?, "unrelated");
    assert!(!project.join("added").exists());
    fs::write(project.join("one"), "owner\nb\nc\n")?;
    let conflict = call(&app, &r, json!({"op":"fork","action":"apply","fork":fork})).await?;
    assert_eq!(conflict["conflicts"], json!(["one"]));
    assert_eq!(fs::read_to_string(project.join("one"))?, "owner\nb\nc\n");
    let list = call(&app, &r, json!({"op":"fork","action":"list"})).await?;
    assert_eq!(list["forks"].as_array().unwrap().len(), 3);
    assert!(list["forks"][0]["size_bytes"].is_number());
    Ok(())
}

#[tokio::test]
async fn filtering_is_not_a_deletion_and_a_replaced_parent_cannot_redirect_an_apply() -> Result<()>
{
    let (_tmp, app, r) = setup().await?;
    let outside = app.root.join("untouched");
    fs::create_dir(&outside)?;
    fs::write(outside.join("file"), "owner")?;
    fs::write(r.cwd.join("hidden"), "keep")?;
    fs::write(r.cwd.join("binary"), "keep")?;
    fs::write(r.cwd.join("pipe"), "keep")?;
    fs::create_dir(r.cwd.join("dir"))?;
    fs::write(r.cwd.join("dir/file"), "source")?;
    let fork = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let path = Path::new(required(&fork, "path")?);
    fs::write(path.join(".gitignore"), ".gitignore\nhidden\n")?;
    File::create(path.join("binary"))?.set_len(6 * 1024 * 1024)?;
    fs::write(path.join("dir/file"), "new")?;
    fs::remove_file(path.join("pipe"))?;
    assert!(
        std::process::Command::new("/usr/bin/mkfifo")
            .arg(path.join("pipe"))
            .status()?
            .success()
    );
    fs::rename(r.cwd.join("dir"), r.cwd.join("old"))?;
    symlink(&outside, r.cwd.join("dir"))?;
    let result = call(
        &app,
        &r,
        json!({"op":"fork","action":"apply","fork":fork["fork"]}),
    )
    .await?;
    assert_eq!(result["conflicts"], json!(["dir/file"]), "{result}");
    assert_eq!(result["excluded"], json!(["binary", "hidden", "pipe"]));
    assert_eq!(fs::read_to_string(r.cwd.join("pipe"))?, "keep");
    assert_eq!(fs::read_to_string(r.cwd.join("hidden"))?, "keep");
    assert_eq!(fs::read_to_string(r.cwd.join("binary"))?, "keep");
    assert_eq!(fs::read_to_string(outside.join("file"))?, "owner");
    Ok(())
}

#[tokio::test]
async fn restart_keeps_a_waiting_fork_and_publishes_its_result_once_before_discard() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    fs::write(r.cwd.join("one"), "old\n")?;
    let child = uuid();
    let receipt = tools::execute(
        &app,
        &r,
        &child,
        "agent",
        json!({"task":"Edit","workspace":"fork"}),
        &app.shutdown,
    )
    .await?;
    let fork = &receipt["fork"];
    let path = PathBuf::from(required(&receipt, "path")?);
    let discard = json!({"op":"fork","action":"discard","fork":fork});
    let before = app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='answer' WHERE id=?",
            [&child],
        )?;
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='child' WHERE id=?",
            [&r.id],
        )?;
        baseline_id(db, &r.id)
    })?;
    drop(app);
    let home = tmp.path().canonicalize()?;
    let app = Service::open(home.clone(), true).await?;
    let parent = app.transaction(|db| {
        let run = Run::get(db, &child)?;
        assert_eq!(run.fork.as_deref(), fork.as_str());
        assert_eq!(run.cwd, path);
        assert_eq!(run.status, "waiting");
        assert_eq!(baseline_id(db, &r.id)?, before);
        db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
        Run::get(db, &r.id)
    })?;
    assert!(
        call(&app, &parent, discard.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("active agent")
    );
    fs::write(path.join("one"), "new\n")?;
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='waiting',wait_for='child' WHERE id=?",
            [&r.id],
        )?;
        finish(db, &child, "completed", None)?;
        assert!(waits::outstanding(db, &r, "child")?);
        assert_eq!(Run::get(db, &r.id)?.status, "waiting");
        Ok(())
    })?;
    // Lose the parent receipt after the result snapshot has committed.
    app.db.lock().execute_batch(
        "CREATE TEMP TRIGGER lose_child_event BEFORE INSERT ON inbox
        WHEN NEW.kind='child' BEGIN SELECT raise(abort,'lost receipt'); END;",
    )?;
    assert!(publish(&app, &child).await.is_err());
    let saved = find(
        &app.db.lock(),
        "SELECT id FROM workspace_snapshots WHERE run=? AND kind='result'",
        [&child],
    )?
    .unwrap();
    drop(app);
    fs::write(path.join("late"), "new data")?;
    let app = Service::open(home, true).await?;
    publish(&app, &child).await?;
    let job = uuid();
    let parent = app.transaction(|db| {
        assert_eq!(Run::get(db,&r.id)?.status, "ready");
        let messages = rows(db,"SELECT payload FROM inbox WHERE run=? AND kind='child'",[&r.id])?;
        assert_eq!(messages.len(),1);
        let message = &messages[0];
        assert_eq!(message["fork"], *fork);
        assert_eq!(message["base_snapshot"],receipt["base_snapshot"]);
        assert_eq!(message["result_snapshot"],saved);
        assert_eq!(message["files"],json!(["one"]));
        assert_eq!(message["insertions"],1);
        assert_eq!(message["deletions"],1);
        db.execute("UPDATE runs SET status='running' WHERE id=?",[&r.id])?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started,fork) VALUES(?,?,1,'{}','queued',?,?)",
            params![job,r.id,now(),fork.as_str()])?;
        Run::get(db,&r.id)
    })?;
    let jobs = tools::execute(&app, &parent, &uuid(), "jobs", json!({}), &app.shutdown).await?;
    assert_eq!(jobs["jobs"][0]["fork"], *fork);
    assert_eq!(jobs["agents"][0]["fork"], *fork);
    assert!(
        call(&app, &parent, discard.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("job")
    );
    app.db
        .lock()
        .execute("UPDATE jobs SET status='completed' WHERE id=?", [job])?;
    let lease = Selection::new(&app, &parent, &discard)?;
    assert!(call(&app, &parent, discard.clone()).await.is_err());
    drop(lease);
    assert_eq!(call(&app, &parent, discard).await?["discarded"], true);
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(r.cwd.join("one"))?, "old\n");
    assert!(Selection::new(&app, &parent, &receipt).is_err());
    Ok(())
}

#[tokio::test]
async fn collection_respects_live_work_pins_and_referenced_bases() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let create = json!({"op":"fork","action":"create"});
    let first = call(&app, &r, create.clone()).await?;
    let second = call(&app, &r, create).await?;
    let version = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"create","fork":first["fork"]}),
    )
    .await?;
    call(
        &app,
        &r,
        json!({"op":"snapshot","action":"pin","id":version["id"],"pinned":true}),
    )
    .await?;
    let a = Path::new(required(&first, "path")?);
    let b = Path::new(required(&second, "path")?);
    let at = now() + 32 * 86_400;
    app.db.lock().execute_batch(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10005)
         INSERT INTO receipts SELECT 'old'||x,'','{}' FROM n;",
    )?;
    let nonce = find(&app.db.lock(), "SELECT nonce FROM memory_store", [])?.unwrap();
    let tickets = app.root.join(format!(".staging-{nonce}"));
    fs::create_dir_all(&tickets)?;
    fs::write(tickets.join(uuid::Uuid::new_v4().to_string()), "")?;
    let cleanup = |time| {
        let service = app.clone();
        tokio::task::spawn_blocking(move || collect(&service, time))
    };
    app.db
        .lock()
        .execute("UPDATE runs SET status='paused' WHERE id=?", [&r.id])?;
    cleanup(at).await??;
    assert!(a.is_dir() && b.is_dir());
    let kept = "SELECT count(*)||min(id='old10005') FROM receipts WHERE id='old10005'
        OR rowid<=(SELECT max(rowid) FROM receipts)-10000";
    assert_eq!(find(&app.db.lock(), kept, [])?.as_deref(), Some("11"));
    assert_eq!(fs::read_dir(&tickets)?.count(), 0);
    app.transaction(|db| finish(db, &r.id, "completed", None))?;
    cleanup(at + 86_400).await??;
    assert!(a.is_dir() && !b.exists());
    let project = project(&app.db.lock(), &r)?;
    {
        let db = app.db.lock();
        let retained: usize =
            db.query_row("SELECT count(*) FROM workspace_snapshots", [], |row| {
                row.get(0)
            })?;
        assert_eq!(retained, 2);
        assert_eq!(
            find(
                &db,
                "SELECT base_snapshot FROM workspace_forks WHERE id=?",
                [first["fork"].as_str()]
            )?
            .as_deref(),
            first["base_snapshot"].as_str()
        );
        assert!(
            rows(
                &db,
                "SELECT json_array(\"table\",rowid) FROM pragma_foreign_key_check",
                []
            )?
            .is_empty()
        );
        db.execute("UPDATE workspace_snapshots SET pinned=0", [])?;
    }

    // A failed prune must be retried even after all history has expired.
    let repo = repository(&app, &project);
    let saved = repo.with_extension("unavailable");
    fs::rename(&repo, &saved)?;
    fs::write(&repo, "unavailable")?;
    cleanup(at + 2 * 86_400).await??;
    assert!(!a.exists());
    let pending = || find(&app.db.lock(), "SELECT project FROM workspace_prune", []);
    assert_eq!(pending()?.as_ref(), Some(&project));
    assert!(find(&app.db.lock(), "SELECT id FROM workspace_snapshots", [])?.is_none());
    fs::remove_file(&repo)?;
    fs::rename(&saved, &repo)?;
    cleanup(at + 3 * 86_400).await??;
    assert!(pending()?.is_none());
    let refs = shadow::git(&repo).arg("for-each-ref").output()?;
    assert!(refs.status.success() && refs.stdout.is_empty());
    Ok(())
}

#[tokio::test]
async fn replacement_conflicts_keep_the_original_file_and_unrelated_metadata() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    fs::create_dir(r.cwd.join("docs"))?;
    fs::write(r.cwd.join("docs/intro"), "important")?;
    fs::write(r.cwd.join("title"), "original")?;
    let updated = r.cwd.join("updated");
    fs::write(&updated, "original")?;
    let attr = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "org.helix.fixture", "keep"])
        .arg(&updated)
        .status()?;
    ensure!(attr.success(), "Could not prepare test file metadata");
    let fork = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let path = Path::new(required(&fork, "path")?);
    fs::rename(path.join("title"), path.join("Title"))?;
    fs::remove_file(path.join("docs/intro"))?;
    fs::remove_dir(path.join("docs"))?;
    fs::write(path.join("docs"), "replacement")?;
    fs::write(path.join("updated"), "changed")?;
    fs::write(r.cwd.join("docs/local"), "local")?;
    let result = call(
        &app,
        &r,
        json!({"op":"fork","action":"apply","fork":fork["fork"]}),
    )
    .await?;
    assert!(
        result["conflicts"]
            .as_array()
            .unwrap()
            .contains(&json!("docs"))
    );
    assert_eq!(fs::read_to_string(r.cwd.join("docs/intro"))?, "important");
    assert_eq!(fs::read_to_string(r.cwd.join("docs/local"))?, "local");
    assert!(r.cwd.join("title").is_file() || r.cwd.join("Title").is_file());
    assert_eq!(fs::read_to_string(&updated)?, "changed");
    let attr = std::process::Command::new("/usr/bin/xattr")
        .args(["-p", "org.helix.fixture"])
        .arg(updated)
        .output()?;
    assert_eq!(attr.stdout, b"keep\n");
    Ok(())
}

// Only APFS exchanges two files. FAT reports success and replaces one.
#[tokio::test]
async fn restore_works_on_external_volumes() -> Result<()> {
    struct Volume(std::path::PathBuf);
    impl Drop for Volume {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.0)
                .status();
        }
    }
    for kind in ["MS-DOS", "ExFAT", "HFS+"] {
        let (tmp, app, r) = setup().await?;
        let (image, mount) = (tmp.path().join("disk.dmg"), r.cwd.parent().unwrap());
        for args in [
            vec![
                "create", "-quiet", "-size", "20m", "-fs", kind, "-volname", "HELIX",
            ],
            vec![
                "attach",
                "-quiet",
                "-nobrowse",
                "-mountpoint",
                mount.to_str().unwrap(),
            ],
        ] {
            let status = std::process::Command::new("/usr/bin/hdiutil")
                .args(args)
                .arg(&image)
                .status()?;
            ensure!(status.success(), "Could not prepare a {kind} volume");
        }
        let _volume = Volume(mount.to_path_buf());
        fs::create_dir(&r.cwd)?;
        fs::write(r.cwd.join("edited"), "first")?;
        let deleted_path = r.cwd.join("deleted");
        fs::write(&deleted_path, "keep")?;
        let status = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "org.helix.fixture", "keep"])
            .arg(&deleted_path)
            .status()?;
        ensure!(status.success(), "Could not prepare test file metadata");
        let version = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
        fs::write(r.cwd.join("edited"), "second")?;
        fs::remove_file(r.cwd.join("deleted"))?;
        fs::write(r.cwd.join("added"), "extra")?;
        // FAT keeps attributes in "._+page", which moves along with "+page".
        fs::write(r.cwd.join("+page"), "extra")?;
        let latest = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
        for (id, edited, deleted, added) in [
            (&version["id"], "first", true, false),
            (&latest["id"], "second", false, true),
        ] {
            let result = call(
                &app,
                &r,
                json!({"op":"snapshot","action":"restore","id":id}),
            )
            .await?;
            assert_eq!(result["errors"], json!([]), "{kind}: {result}");
            assert_eq!(result["conflicts"], json!([]), "{kind}: {result}");
            assert_eq!(fs::read_to_string(r.cwd.join("edited"))?, edited, "{kind}");
            assert_eq!(deleted_path.exists(), deleted, "{kind}");
            // HFS+ keeps attributes in the file system, outside versions.
            if deleted && kind != "HFS+" {
                let attr = std::process::Command::new("/usr/bin/xattr")
                    .args(["-p", "org.helix.fixture"])
                    .arg(&deleted_path)
                    .output()?;
                assert_eq!(attr.stdout, b"keep\n", "{kind}");
            }
            assert_eq!(r.cwd.join("added").exists(), added, "{kind}");
            assert_eq!(r.cwd.join("+page").exists(), added, "{kind}");
        }
        let left: Vec<_> = fs::read_dir(&r.cwd)?
            .map(|v| v.map(|v| v.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()?;
        assert!(
            !left.iter().any(|v| v.contains(".helix-")),
            "{kind}: {left:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_transfer_can_restore_its_safety_version_without_replaying_the_apply()
-> Result<()> {
    let (tmp, app, r) = setup().await?;
    fs::write(r.cwd.join("one"), "owner\n")?;
    fs::write(r.cwd.join("two"), "original\n")?;
    let fork = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let path = PathBuf::from(required(&fork, "path")?);
    fs::write(path.join("one"), "fork\n")?;
    fs::write(path.join("two"), "fork\n")?;
    // Interrupt the bookkeeping transaction after the filesystem writes.
    app.db.lock().execute_batch(
        "CREATE TEMP TRIGGER lose_receipt BEFORE INSERT ON workspace_edits WHEN NEW.safety=''
        BEGIN SELECT raise(abort,'lost receipt'); END;",
    )?;
    let failed = call(
        &app,
        &r,
        json!({"op":"fork","action":"apply","fork":fork["fork"]}),
    )
    .await;
    assert!(failed.is_err());
    assert_eq!(fs::read_to_string(r.cwd.join("one"))?, "fork\n");
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let safety = app.transaction(|db| {
        db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
        Ok(find(
            db,
            "SELECT id FROM workspace_snapshots WHERE kind='safety'",
            [],
        )?
        .unwrap())
    })?;
    fs::write(r.cwd.join("two"), "owner after restart\n")?;
    let result = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":safety}),
    )
    .await?;
    assert_eq!(fs::read_to_string(r.cwd.join("one"))?, "owner\n");
    assert_eq!(
        fs::read_to_string(r.cwd.join("two"))?,
        "owner after restart\n"
    );
    assert_eq!(result["conflicts"], json!(["two"]));
    Ok(())
}

#[tokio::test]
async fn long_history_tree_fits_in_a_single_tool_result_without_deep_json_nesting() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    baseline(&app, &r, &app.shutdown).await?;
    app.transaction(|db|{
        let mut parent=baseline_id(db,&r.id)?.unwrap();
        for _ in 0..150 {
            let next=uuid();
            db.execute("INSERT INTO workspace_snapshots(id,project,run,parent,kind,created,tree,metadata,skipped,ignored,changed_files,insertions,deletions)
                SELECT ?1,project,run,id,'manual',created,tree,metadata,skipped,ignored,0,0,0 FROM workspace_snapshots WHERE id=?2",
                params![next,parent])?;
            parent=next;
        }
        Ok(())
    })?;
    let tree = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"list","format":"tree"}),
    )
    .await?;
    let result: Value = serde_json::from_str(&tree.to_string())?;
    assert_eq!(result["baseline"], tree["baseline"]);
    assert_eq!(result["tree"][150]["depth"], 150);
    Ok(())
}

#[tokio::test]
async fn undo_keeps_an_owner_edit_that_predates_a_later_command_in_the_same_file() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let name = r.cwd.join("shared.txt");
    fs::write(&name, "one\ntwo\nthree\n")?;
    baseline(&app, &r, &app.shutdown).await?;
    let id = baseline_id(&app.db.lock(), &r.id)?.unwrap();
    fs::write(&name, "one\nowner\nthree\n")?;
    let before = Observation::start(&app, &r, &app.shutdown).await?.unwrap();
    fs::write(&name, "one\nowner\ncommand\n")?;
    before.finish(&app, &r).await?;
    let result = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":id}),
    )
    .await?;
    assert_eq!(result["conflicts"], json!([]));
    assert_eq!(fs::read_to_string(name)?, "one\nowner\nthree\n");
    Ok(())
}

#[tokio::test]
async fn unfinished_allocations_and_discards_are_reconciled_by_identity() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let incomplete = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let path = Path::new(required(&incomplete, "path")?);
    let allocation = path.parent().unwrap();
    let removed = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let discarded = Path::new(required(&removed, "path")?);
    fs::remove_dir(discarded)?;
    let replaced = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    let moved = Path::new(required(&replaced, "path")?);
    fs::rename(moved, moved.with_file_name("original"))?;
    fs::create_dir(moved)?;
    fs::write(moved.join("keep"), "owner")?;
    app.transaction(|db| {
        db.execute(
            "UPDATE workspace_forks SET pending='clone',identity=?,base_snapshot=NULL WHERE id=?",
            params![apfs::identify(allocation)?, incomplete["fork"].as_str()],
        )?;
        db.execute(
            "UPDATE workspace_forks SET pending='discard' WHERE id IN (?,?)",
            params![removed["fork"].as_str(), replaced["fork"].as_str()],
        )?;
        Ok(())
    })?;
    forks::recover(&app)?;
    assert!(!allocation.exists());
    assert_eq!(fs::read_to_string(moved.join("keep"))?, "owner");
    assert!(
        find(
            &app.db.lock(),
            "SELECT id FROM workspace_forks WHERE id=? AND discarded IS NOT NULL",
            [removed["fork"].as_str()]
        )?
        .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn cancellation_leaves_the_project_queue_while_another_scan_is_running() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let project = project(&app.db.lock(), &r)?;
    let gate = app.workspaces.gate(&project);
    let held = gate.try_lock().unwrap();
    let cancel = CancellationToken::new();
    let request = baseline(&app, &r, &cancel);
    tokio::pin!(request);
    tokio::select! {
        biased;
        _ = &mut request => panic!("Baseline did not wait for the project"),
        _ = tokio::task::yield_now() => {}
    }
    cancel.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), request).await;
    drop(held);
    assert_eq!(result?.unwrap_err().to_string(), "Cancelled");
    assert!(baseline_id(&app.db.lock(), &r.id)?.is_none());
    Ok(())
}

#[test]
fn workspace_upgrade_preserves_both_schema_sevens_and_retires_old_settings() -> Result<()> {
    for source in ["workspace", "settings", "approvals"] {
        let home = tempfile::tempdir()?;
        let path = home.path().join("history.sqlite3");
        let db = Connection::open(&path)?;
        for migration in [
            include_str!("../schema.sql"),
            include_str!("../migration_002.sql"),
            include_str!("../migration_003.sql"),
            include_str!("../migration_004.sql"),
            include_str!("../migration_005.sql"),
            include_str!("../migration_006.sql"),
        ] {
            db.execute_batch(migration)?;
        }
        if source == "workspace" {
            // This is exactly the schema of the pre-release workspace branch,
            // whose user_version number collided with the settings migration.
            db.execute_batch(include_str!("../migration_009.sql"))?;
            db.execute_batch("PRAGMA user_version=7;
                INSERT INTO workspace_snapshots(id,project,kind,created,tree,metadata,ignored,skipped,changed_files,insertions,deletions)
                VALUES('s','test','manual',0,'tree','{}','[]','[]',0,0,0)")?;
        } else {
            db.execute_batch(include_str!("../migration_007.sql"))?;
            db.execute("UPDATE service_settings SET protected=0", [])?;
            if source == "approvals" {
                db.execute_batch(include_str!("../migration_008.sql"))?;
            }
        }
        drop(db);
        for _ in 0..2 {
            let mut db = Connection::open(&path)?;
            store::init(&mut db, home.path())?.commit(&db, home.path())?;
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                11
            );
            assert!(!db.table_exists(None, "service_settings")?);
            assert!(db.table_exists(None, "approvals")?);
            assert_eq!(
                find(&db, "SELECT tree FROM workspace_snapshots WHERE id='s'", [])?.as_deref(),
                (source == "workspace").then_some("tree")
            );
        }
    }
    Ok(())
}

#[test]
fn a_text_merge_keeps_adjacent_edits_but_never_guesses_where_moved_lines_went() {
    let merge = |base: &str, ours: &str, theirs: &str| {
        merge::merge_lines(base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
            .map(|bytes| String::from_utf8(bytes).unwrap())
    };
    let merged = merge("a\nb\nc\n", "A\nb\nc\n", "a\nB\nc\n");
    assert_eq!(merged.as_deref(), Some("A\nB\nc\n"));

    let block = |name: &str, debug: bool| format!("{name}:\n  host: {name}\n  debug: {debug}\n");
    let base = block("dev", true) + &block("prod", true);
    let swapped = block("prod", true) + &block("dev", true);
    let edited = block("dev", true) + &block("prod", false);
    assert_eq!(merge(&base, &swapped, &edited), None);
    assert_eq!(merge(&base, &edited, &swapped), None);

    // The shared lines can match in place, so that only the names look edited.
    let base = "dev:\n  t\n  x\nprod:\n  t\n  x\n";
    let swapped = "prod:\n  t\n  x\ndev:\n  t\n  x\n";
    let edited = "dev:\n  t\n  x\nprod:\n  f\n  x\n";
    assert_eq!(merge(base, swapped, edited), None);
    assert_eq!(merge(base, edited, swapped), None);

    let base = "t\nx\ndev\nt\nx\nprod";
    let swapped = "t\nx\nprod\nt\nx\ndev";
    assert_eq!(merge(base, swapped, "t\nx\ndev\nt\nf\nprod"), None);

    // Editors add the missing last line break. That moves nothing.
    assert_eq!(merge("a\nb", "A\nb", "a\nb\n").as_deref(), Some("A\nb\n"));
    assert_eq!(merge("a\nb\n", "a\nb", "A\nb\n").as_deref(), Some("A\nb"));
}

async fn follow(app: &App, r: &Run) -> Result<Run> {
    app.transaction(|db| store::finish(db, &r.id, "completed", None))?;
    let thread = find(
        &app.db.lock(),
        "SELECT thread FROM runs WHERE id=?",
        [&r.id],
    )?;
    let message = json!({"thread":thread,"text":"Continue."});
    let sent = commands::handle(app, "send", &message, &uuid()).await?;
    app.transaction(|db| {
        db.execute(
            "UPDATE runs SET status='running' WHERE id=?",
            [s(&sent["run"])],
        )?;
        Run::get(db, s(&sent["run"]))
    })
}

fn mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(fs::set_permissions(path, PermissionsExt::from_mode(mode))?)
}

async fn bash(app: &App, r: &Run, command: &str) -> Result<Value> {
    let result = call(app, r, json!({"op":"bash","command":command})).await?;
    assert_eq!(result["exit_code"], 0, "{result}");
    Ok(result)
}

async fn back(app: &App, r: &Run) -> Result<(Vec<(String, &'static str)>, Value)> {
    let id = baseline_id(&app.db.lock(), &r.id)?.unwrap();
    let listed = differences(app, r, id.clone()).await?;
    let restored = call(app, r, json!({"op":"snapshot","action":"restore","id":id})).await?;
    assert_eq!(restored["ok"], true, "{restored}");
    Ok((
        listed.into_iter().map(|d| (d.path, d.change)).collect(),
        restored,
    ))
}

#[tokio::test]
async fn unreadable_entries_never_stop_a_command_or_look_like_deletions() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = r.cwd.clone();
    let mode = |name: &str, bits| mode(&root.join(name), bits);
    let bash = |run: Run, command: &'static str| {
        let app = app.clone();
        async move { bash(&app, &run, command).await }
    };
    for dir in ["locked", "rules"] {
        fs::create_dir(root.join(dir))?;
        fs::write(root.join(dir).join("file"), "owner")?;
    }
    fs::write(root.join("rules/.gitignore"), "file\n")?;
    fs::write(root.join("secret"), "owner")?;
    fs::write(root.join("plain"), "owner")?;
    for name in ["locked", "secret", "rules/.gitignore"] {
        mode(name, 0o000)?;
    }

    // The first command of the run needs both a baseline and an observation.
    let first = bash(r.clone(), "echo agent > plain").await?;
    assert_eq!(first["exit_code"], 0, "{first}");
    let note = s(&first["workspace_error"]);
    for name in ["locked", "rules", "secret"] {
        assert!(note.contains(name), "{first}");
    }
    let id = baseline_id(&app.db.lock(), &r.id)?.unwrap();
    // A file whose ignore rules are unknown must not enter a snapshot.
    let git = Shadow::open(&repository(&app, root.to_str().unwrap()))?;
    let tree = one(
        &app.db.lock(),
        "SELECT json_quote(tree) FROM workspace_snapshots WHERE id=?",
        [&id],
    )?;
    assert_eq!(
        git.entries(s(&tree))?.into_keys().collect::<Vec<_>>(),
        [PathBuf::from("plain")]
    );
    // A nested call in Code Mode ends one observation and starts another.
    let nested = call(
        &app,
        &r,
        json!({"op":"code","script":"bash('true'); tool('workspace', {op: 'snapshot', action: 'list'}); return 'nested ok'"}),
    )
    .await?;
    assert!(nested.to_string().contains("nested ok"), "{nested}");
    assert!(s(&nested["workspace_error"]).contains("locked"), "{nested}");
    // Explicit versions still need every file.
    let explicit = call(&app, &r, json!({"op":"snapshot","action":"create"})).await;
    assert!(explicit.is_err_and(|e| e.to_string().contains("locked")));

    // The command that repairs the folder runs too.
    let second = bash(
        r.clone(),
        "chmod 700 locked && chmod 600 secret rules/.gitignore && echo agent > locked/new",
    )
    .await?;
    assert_eq!(second["exit_code"], 0, "{second}");
    let third = bash(r.clone(), "echo agent > last").await?;
    assert_eq!(third["workspace_error"], Value::Null, "{third}");

    // The preview and the restore leave what the baseline could not read.
    let listed: Vec<_> = differences(&app, &r, id.clone())
        .await?
        .into_iter()
        .map(|d| (d.path, d.change))
        .collect();
    assert_eq!(
        listed,
        [("last".into(), "deleted"), ("plain".into(), "modified")]
    );
    let back = call(
        &app,
        &r,
        json!({"op":"snapshot","action":"restore","id":id}),
    )
    .await?;
    assert_eq!(back["ok"], true, "{back}");
    for name in ["locked/file", "secret", "rules/file", "plain"] {
        assert_eq!(
            fs::read_to_string(root.join(name))?.trim(),
            "owner",
            "{name}"
        );
    }
    assert!(root.join("locked/new").exists() && !root.join("last").exists());

    // A later run whose parent snapshot still has these files.
    call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    mode("locked", 0o000)?;
    mode("secret", 0o000)?;
    let next = follow(&app, &r).await?;
    let result = bash(next.clone(), "echo agent > plain").await;
    mode("locked", 0o700)?;
    mode("secret", 0o600)?;
    assert_eq!(result?["exit_code"], 0);
    let id = baseline_id(&app.db.lock(), &next.id)?.unwrap();
    let back = call(
        &app,
        &next,
        json!({"op":"snapshot","action":"restore","id":id}),
    )
    .await?;
    assert_eq!(back["ok"], true, "{back}");
    for name in ["locked/file", "locked/new", "secret"] {
        assert!(root.join(name).exists(), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn a_restore_keeps_owner_files_that_a_command_moved_out_of_a_gap() -> Result<()> {
    let open = "chmod 700 locked && chmod 600 secret";
    for (steps, kept) in [
        (
            vec![format!("{open} && mv locked open && mv secret public")],
            "owner",
        ),
        // The second command sees the files before it moves them.
        (
            vec![open.into(), "mv locked open && mv secret public".into()],
            "owner",
        ),
        // The files get new inodes.
        (
            vec![format!(
                "{open} && cp -R locked open && rm -rf locked && sed s/owner/agent/ secret > public && rm secret"
            )],
            "agent",
        ),
    ] {
        let (_tmp, app, r) = setup().await?;
        let root = &r.cwd;
        fs::create_dir(root.join("locked"))?;
        fs::write(root.join("locked/file"), "owner folder")?;
        // The same content exists in a file that stays.
        fs::write(root.join("locked/empty"), "")?;
        fs::write(root.join("empty"), "")?;
        fs::write(root.join("secret"), "owner")?;
        mode(&root.join("locked"), 0)?;
        mode(&root.join("secret"), 0)?;
        for step in &steps {
            bash(&app, &r, step).await?;
        }
        // A label must not remove the record of the gap.
        let id = baseline_id(&app.db.lock(), &r.id)?.unwrap();
        let label =
            |value: Value| json!({"op":"snapshot","action":"metadata","id":id,"metadata":value});
        call(&app, &r, label(json!({"unreadable":1,"note":"first"}))).await?;
        assert!(call(&app, &r, label(json!("note"))).await.is_err());
        let (listed, restored) = back(&app, &r).await?;
        assert_eq!(listed, []);
        assert_eq!(restored["files"], json!([]), "{restored}");
        assert!(root.join("open/empty").exists());
        assert_eq!(fs::read_to_string(root.join("open/file"))?, "owner folder");
        assert_eq!(fs::read_to_string(root.join("public"))?.trim(), kept);
    }

    // The baseline is complete. The folder is locked only between commands.
    let (_tmp, app, r) = setup().await?;
    fs::create_dir(r.cwd.join("locked"))?;
    fs::write(r.cwd.join("locked/file"), "owner")?;
    bash(&app, &r, "chmod 000 locked").await?;
    bash(&app, &r, "chmod 700 locked && mv locked open").await?;
    back(&app, &r).await?;
    assert_eq!(fs::read_to_string(r.cwd.join("open/file"))?, "owner");
    Ok(())
}

#[tokio::test]
async fn a_gap_does_not_stop_the_deletion_of_files_that_a_snapshot_holds() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::write(root.join("plain"), "owner")?;
    let first = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    fs::write(root.join("made"), "agent")?;
    fs::write(root.join("secret"), "owner")?;
    mode(&root.join("secret"), 0)?;
    let next = follow(&app, &r).await?;
    bash(&app, &next, "chmod 600 secret").await?;
    let id = baseline_id(&app.db.lock(), &next.id)?.unwrap();
    let fork = call(
        &app,
        &next,
        json!({"op":"snapshot","action":"restore","mode":"fork","id":id}),
    )
    .await?;
    fs::remove_file(Path::new(s(&fork["path"])).join("plain"))?;
    let applied = call(
        &app,
        &next,
        json!({"op":"fork","action":"apply","fork":fork["fork"],"files":["plain"]}),
    )
    .await?;
    assert_eq!(applied["files"], json!(["plain"]), "{applied}");
    let restored = call(
        &app,
        &next,
        json!({"op":"snapshot","action":"restore","id":first["id"]}),
    )
    .await?;
    assert!(!root.join("made").exists(), "{restored}");
    assert_eq!(fs::read_to_string(root.join("secret"))?, "owner");
    Ok(())
}

#[tokio::test]
async fn an_ignored_folder_that_cannot_be_read_never_stops_a_command() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::create_dir(root.join("private"))?;
    fs::write(root.join("private/key"), "owner")?;
    fs::write(root.join("plain"), "owner")?;
    // The command hides the folder. Its other edits must still be recorded.
    let result = bash(
        &app,
        &r,
        "echo private/ > .gitignore; chmod 000 private; echo agent > plain",
    )
    .await?;
    assert!(
        s(&result["workspace_error"]).contains("private"),
        "{result}"
    );
    mode(&root.join("private"), 0o700)?;
    back(&app, &r).await?;
    assert_eq!(fs::read_to_string(root.join("plain"))?, "owner");

    // The parent snapshot has a file that the next baseline cannot look at.
    call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    fs::write(root.join(".gitignore"), "private/\n")?;
    mode(&root.join("private"), 0)?;
    let next = follow(&app, &r).await?;
    let result = bash(&app, &next, "true").await;
    mode(&root.join("private"), 0o700)?;
    result?;
    back(&app, &next).await?;
    assert_eq!(fs::read_to_string(root.join("private/key"))?, "owner");
    Ok(())
}

#[tokio::test]
async fn unusual_unreadable_entries_never_stop_a_command() -> Result<()> {
    // Git prints a control character as a question mark and splits its
    // warning at a line break.
    for name in ["a\u{1}b", "n\nl", "dir/a\u{1}b"] {
        let (_tmp, app, r) = setup().await?;
        let folder = r.cwd.join(name);
        fs::create_dir_all(&folder)?;
        fs::create_dir_all(r.cwd.join("a?b"))?;
        fs::write(folder.join("file"), "owner")?;
        mode(&folder, 0)?;
        let result = bash(&app, &r, "true").await;
        mode(&folder, 0o700)?;
        assert!(result?["workspace_error"].is_string());
        assert_eq!(back(&app, &r).await?.0, []);
        assert_eq!(fs::read_to_string(folder.join("file"))?, "owner");
    }

    let (_tmp, app, r) = setup().await?;
    symlink("x", r.cwd.join("link"))?;
    let status = std::process::Command::new("/bin/chmod")
        .args(["-h", "000"])
        .arg(r.cwd.join("link"))
        .status()?;
    assert!(status.success());
    // An old file is not opened by the observation, only by the baseline.
    fs::write(r.cwd.join("secret"), "owner")?;
    mode(&r.cwd.join("secret"), 0)?;
    app.db.lock().execute(
        "UPDATE runs SET started=started+1000 WHERE id=?",
        [&r.root_run],
    )?;
    let result = bash(&app, &r, "true").await?;
    assert!(s(&result["workspace_error"]).contains("secret"), "{result}");

    let (_tmp, app, r) = setup().await?;
    fs::write(r.cwd.join("file"), "owner")?;
    mode(&r.cwd, 0o311)?;
    let result = bash(&app, &r, "chmod 755 .").await;
    mode(&r.cwd, 0o755)?;
    result?;
    assert_eq!(back(&app, &r).await?.0, []);
    assert_eq!(fs::read_to_string(r.cwd.join("file"))?, "owner");
    Ok(())
}

async fn restore(app: &App, r: &Run, id: &Value) -> Result<Value> {
    let result = call(app, r, json!({"op":"snapshot","action":"restore","id":id})).await?;
    assert_eq!(result["ok"], true, "{result}");
    Ok(result)
}

async fn rewind(app: &App, r: &Run, id: &Value) -> Result<Vec<String>> {
    let id = s(id).to_owned();
    let paths: Vec<_> = differences(app, r, id.clone())
        .await?
        .into_iter()
        .map(|d| d.path)
        .collect();
    revert(app, r, None, id, paths.clone(), |_, _| Ok(())).await?;
    Ok(paths)
}

#[tokio::test]
async fn an_older_version_keeps_files_that_left_a_later_gap() -> Result<()> {
    let create = json!({"op":"snapshot","action":"create"});
    let leave = "chmod 700 locked && cp -R locked open && rm -rf locked";
    for (rewinds, again) in [(false, false), (true, false), (false, true), (true, true)] {
        let (_tmp, app, r) = setup().await?;
        let root = &r.cwd;
        fs::create_dir(root.join("locked"))?;
        fs::write(root.join("locked/file"), "early")?;
        let early = call(&app, &r, create.clone()).await?;
        fs::write(root.join("locked/file"), "first")?;
        let complete = call(&app, &r, create.clone()).await?;
        fs::write(root.join("locked/file"), "owner")?;
        fs::write(root.join("locked/new"), "owner")?;
        mode(&root.join("locked"), 0)?;
        let next = follow(&app, &r).await?;
        bash(&app, &next, leave).await?;
        if again {
            // The folder is back before the first restore.
            bash(&app, &next, "mkdir locked && echo agent > locked/other").await?;
        }
        let partial = json!(baseline_id(&app.db.lock(), &next.id)?);
        // Each step can create the folder again, which must not end the
        // protection for the next one.
        for id in [&complete["id"], &early["id"], &complete["id"], &partial] {
            if rewinds {
                let paths = rewind(&app, &next, id).await?;
                assert!(!paths.iter().any(|p| p.starts_with("open")), "{paths:?}");
            } else {
                restore(&app, &next, id).await?;
            }
            for name in ["open/file", "open/new"] {
                assert_eq!(fs::read_to_string(root.join(name))?, "owner", "{name}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn equal_content_elsewhere_never_exposes_a_file_that_left_a_gap() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    for dir in ["pkg", "locked"] {
        fs::create_dir(root.join(dir))?;
        fs::write(root.join(dir).join("__init__.py"), "")?;
    }
    mode(&root.join("locked"), 0)?;
    bash(
        &app,
        &r,
        "chmod 700 locked && mv locked open && rm pkg/__init__.py",
    )
    .await?;
    let (listed, _) = back(&app, &r).await?;
    assert_eq!(listed, [("pkg/__init__.py".into(), "recreated")]);
    assert!(root.join("open/__init__.py").exists() && root.join("pkg/__init__.py").exists());
    Ok(())
}

#[tokio::test]
async fn a_gap_covers_its_folder_after_a_change_of_case() -> Result<()> {
    let command = "chmod 700 locked && mv locked Locked && sed -i '' s/owner/agent/ Locked/file";
    // The baseline has the gap, or only the observation of the second command.
    for early in [true, false] {
        let (_tmp, app, r) = setup().await?;
        let folder = r.cwd.join("locked");
        fs::create_dir(&folder)?;
        fs::write(folder.join("file"), "owner")?;
        if !early {
            baseline(&app, &r, &app.shutdown).await?;
        }
        mode(&folder, 0)?;
        bash(&app, &r, command).await?;
        if early {
            assert_eq!(back(&app, &r).await?.0, []);
        } else {
            let id = baseline_id(&app.db.lock(), &r.id)?;
            restore(&app, &r, &json!(id)).await?;
        }
        assert!(r.cwd.join("Locked/file").exists(), "{early}");
    }
    Ok(())
}

#[tokio::test]
async fn custom_metadata_of_another_shape_never_blocks_a_project() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    fs::write(r.cwd.join("file"), "owner")?;
    baseline(&app, &r, &app.shutdown).await?;
    let id = baseline_id(&app.db.lock(), &r.id)?;
    for value in [
        json!("text"),
        json!({"paths":[1],"at":2}),
        json!({"paths":"x","at":"y"}),
    ] {
        app.db.lock().execute(
            "UPDATE workspace_snapshots SET metadata=? WHERE id=?",
            params![json!({"unreadable":value}).to_string(), id],
        )?;
        restore(&app, &r, &json!(id)).await?;
        let label = json!({"op":"snapshot","action":"metadata","id":id,"metadata":"note"});
        call(&app, &r, label).await?;
    }
    app.db.lock().execute(
        "UPDATE workspace_snapshots SET metadata=? WHERE id=?",
        params![json!({"unreadable":"text"}).to_string(), id],
    )?;
    let next = follow(&app, &r).await?;
    bash(&app, &next, "true").await?;
    Ok(())
}

#[tokio::test]
async fn a_folder_that_another_writer_brings_back_does_not_end_the_protection() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::create_dir(root.join("locked"))?;
    fs::write(root.join("locked/file"), "owner")?;
    mode(&root.join("locked"), 0)?;
    bash(
        &app,
        &r,
        "chmod 700 locked && cp -R locked open && rm -rf locked",
    )
    .await?;
    // A fork apply, the owner or a background job, with no command between.
    fs::create_dir(root.join("locked"))?;
    back(&app, &r).await?;
    assert_eq!(fs::read_to_string(root.join("open/file"))?, "owner");
    Ok(())
}

#[tokio::test]
async fn a_selected_restore_keeps_a_file_after_a_change_of_case() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::create_dir(root.join("locked"))?;
    fs::write(root.join("locked/file"), "first")?;
    let complete = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    fs::write(root.join("locked/file"), "owner")?;
    mode(&root.join("locked"), 0)?;
    let next = follow(&app, &r).await?;
    bash(&app, &next, "chmod 700 locked").await?;
    bash(&app, &next, "mv locked Locked").await?;
    let args = json!({"op":"snapshot","action":"restore","id":complete["id"],"files":["Locked"]});
    let result = call(&app, &next, args).await?;
    assert_eq!(
        fs::read_to_string(root.join("Locked/file"))?,
        "owner",
        "{result}"
    );
    Ok(())
}

fn files(root: &Path) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(root)?.to_string_lossy().into_owned();
                found.push((name, fs::read_to_string(&path)?));
            }
        }
    }
    found.sort();
    Ok(found)
}

#[tokio::test]
async fn restore_brings_a_file_back_after_its_name_changed_only_in_case() -> Result<()> {
    let cases = [
        ("echo x > A", "mv A a"),
        ("echo x > A", "rm A; echo y > a"),
        ("seq 9 > A", "mv A a; echo y >> a"),
        (
            "echo x > Readme.md",
            "echo new > t; rm Readme.md; mv t README.md",
        ),
        ("mkdir D; echo x > D/f", "mv D d"),
        ("mkdir D; echo x > D/f", "mv D d; echo y > d/f"),
        (
            r"echo x > $(printf '\303\251')",
            r"mv $(printf '\303\251') $(printf 'e\314\201')",
        ),
        (
            r"mkdir $(printf '\303\251'); echo x > $(printf '\303\251')/f",
            r"mv $(printf '\303\251') $(printf 'e\314\201')",
        ),
    ];
    for (before, command) in cases {
        for observed in [true, false] {
            let (_tmp, app, r) = setup().await?;
            let shell = |script: &str| {
                let mut shell = std::process::Command::new("/bin/sh");
                shell.args(["-c", script]).current_dir(&r.cwd).status()
            };
            shell(before)?;
            // A restored folder keeps the spelling that it has now.
            let content = |root: &Path| -> Result<Vec<_>> {
                Ok(files(root)?
                    .into_iter()
                    .map(|(name, text)| match name.rsplit_once('/') {
                        Some((_, name)) => (name.to_owned(), text),
                        None => (name, text),
                    })
                    .collect())
            };
            let first = content(&r.cwd)?;
            let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
            if observed {
                bash(&app, &r, command).await?;
            } else {
                shell(command)?;
                call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
            }
            let changed = files(&r.cwd)?;
            let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
            let result = call(&app, &r, back).await?;
            assert_eq!(result["ok"], true, "{command}: {result}");
            assert_eq!(content(&r.cwd)?, first, "{command}: {result}");
            let undo = json!({"op":"snapshot","action":"restore","id":result["safety_snapshot"]});
            let result = call(&app, &r, undo).await?;
            assert_eq!(result["ok"], true, "{command}: {result}");
            assert_eq!(files(&r.cwd)?, changed, "{command}: {result}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn undoing_a_rewind_leaves_nothing_in_a_folder_with_another_case() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::create_dir(root.join("Dir"))?;
    fs::write(root.join("Dir/x"), "x")?;
    let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    let id = required(&start, "id")?.to_owned();
    fs::remove_dir_all(root.join("Dir"))?;
    fs::create_dir(root.join("dir"))?;
    fs::write(root.join("dir/y"), "y")?;
    let changed = files(root)?;
    let paths: Vec<_> = differences(&app, &r, id.clone())
        .await?
        .into_iter()
        .map(|item| item.path)
        .collect();
    let result = revert(&app, &r, None, id.clone(), paths, |_, _| Ok(())).await?;
    assert_eq!(files(root)?, [("dir/x".to_owned(), "x".to_owned())]);
    let safety = required(&result, "safety")?.to_owned();
    let paths = serde_json::from_value(result["files"].clone())?;
    revert(&app, &r, Some(id), safety, paths, |_, _| Ok(())).await?;
    assert_eq!(files(root)?, changed);
    Ok(())
}

#[tokio::test]
async fn restore_keeps_a_moved_file_when_a_folder_took_its_name() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::write(root.join("notes"), "important")?;
    let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    bash(&app, &r, "mv notes old; mkdir notes; echo y > notes/new").await?;
    let changed = files(root)?;
    let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
    let result = call(&app, &r, back).await?;
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(files(root)?, changed, "{result}");
    Ok(())
}

#[tokio::test]
async fn a_restore_works_again_after_a_folder_kept_another_spelling() -> Result<()> {
    let accent = (
        r"$(printf '\303\251')".to_owned(),
        r"$(printf 'e\314\201')".to_owned(),
    );
    for (old, new) in [("D".to_owned(), "d".to_owned()), accent] {
        for next in [
            format!("mv {new} e"),
            format!("rm {new}/f"),
            format!("echo y > {new}/f"),
            format!("mv {new} {old}; echo y >> {old}/f"),
        ] {
            let (_tmp, app, r) = setup().await?;
            let before = format!("mkdir {old}; echo x > {old}/f");
            bash(&app, &r, &before).await?;
            let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
            let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
            for command in [&format!("mv {old} {new}"), &next] {
                bash(&app, &r, command).await?;
                let result = call(&app, &r, back.clone()).await?;
                assert_eq!(result["ok"], true, "{command}: {result}");
                let found = files(&r.cwd)?;
                let text: Vec<_> = found.iter().map(|(_, text)| text.as_str()).collect();
                assert_eq!(text, ["x\n"], "{command}: {found:?} {result}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn undoing_an_apply_works_in_a_folder_with_another_spelling() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::create_dir(root.join("D"))?;
    fs::write(root.join("D/f"), "x")?;
    fs::write(root.join("D/g"), "g")?;
    let fork = call(&app, &r, json!({"op":"fork","action":"create"})).await?;
    fs::remove_file(PathBuf::from(required(&fork, "path")?).join("D/f"))?;
    fs::rename(root.join("D"), root.join("d"))?;
    let changed = files(root)?;
    let apply = json!({"op":"fork","action":"apply","fork":fork["fork"]});
    let result = call(&app, &r, apply).await?;
    assert_eq!(files(root)?, [("d/g".to_owned(), "g".to_owned())]);
    let undo = json!({"op":"snapshot","action":"restore","id":result["safety_snapshot"]});
    let result = call(&app, &r, undo).await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(files(root)?, changed, "{result}");
    Ok(())
}

#[tokio::test]
async fn an_owner_edit_survives_a_command_that_only_changes_the_case() -> Result<()> {
    let (_tmp, app, r) = setup().await?;
    let root = &r.cwd;
    fs::write(root.join("A"), "x")?;
    let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
    fs::write(root.join("A"), "owner")?;
    bash(&app, &r, "mv A a").await?;
    let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
    let result = call(&app, &r, back).await?;
    assert_eq!(files(root)?[0].1, "owner", "{result}");
    assert_eq!(result["ok"], false, "{result}");
    Ok(())
}

/// A restore either brings everything back or says that it did not and keeps
/// the only copy of each file.
#[tokio::test]
async fn a_restore_never_loses_the_only_copy_of_a_file() -> Result<()> {
    let cases = [
        ("mkdir D; echo x > D/f", "mv D e; ln -s e D", ""),
        ("echo x > A", "mv A a; ln a b", ""),
        (
            "echo two > a.txt; echo x > readme.md",
            "mv readme.md README.md; cp README.md a.txt",
            "echo three > README.md",
        ),
        (
            "echo x > notes",
            "mv notes old; echo z > notes",
            "echo w > notes",
        ),
        ("echo x > notes; echo b > b", "mv notes b; mkdir notes", ""),
        (
            "echo a > A; echo x > notes",
            "rm A; mv notes a; mkdir notes",
            "",
        ),
        (
            "echo x > a; echo b > b; echo c > c",
            "rm c; mv b c; mv a b; mkdir a",
            "",
        ),
    ];
    for (before, command, owner) in cases {
        let (_tmp, app, r) = setup().await?;
        let shell = |script: &str| {
            let mut shell = std::process::Command::new("/bin/sh");
            shell.args(["-c", script]).current_dir(&r.cwd).status()
        };
        shell(before)?;
        let first = files(&r.cwd)?;
        let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
        bash(&app, &r, command).await?;
        shell(owner)?;
        let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
        let result = call(&app, &r, back).await?;
        let found = files(&r.cwd)?;
        if result["ok"] == true {
            assert_eq!(found, first, "{command}: {result}");
        }
        assert!(
            found.iter().any(|(_, text)| text == "x\n"),
            "{command}: {found:?} {result}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_conflict_does_not_stop_other_files_with_the_same_content() -> Result<()> {
    for text in ["", "same"] {
        let (_tmp, app, r) = setup().await?;
        let root = &r.cwd;
        for name in ["one", "two"] {
            fs::write(root.join(name), text)?;
        }
        fs::write(root.join("settings"), "v1")?;
        let start = call(&app, &r, json!({"op":"snapshot","action":"create"})).await?;
        bash(&app, &r, "echo v2 > one; cp two settings; cp two extra").await?;
        fs::write(root.join("one"), "mine")?;
        let back = json!({"op":"snapshot","action":"restore","id":start["id"]});
        let result = call(&app, &r, back).await?;
        assert_eq!(result["conflicts"], json!(["one"]), "{result}");
        assert_eq!(fs::read_to_string(root.join("settings"))?, "v1");
        assert!(!root.join("extra").exists());
    }
    Ok(())
}

#[tokio::test]
async fn task_undo_preserves_owner_lines_captured_in_a_manual_checkpoint() -> Result<()> {
    let (_tmp, app, run) = setup().await?;
    let path = run.cwd.join("shared");
    fs::write(&path, "one\ntwo\nthree\n")?;
    bash(&app, &run, "printf 'first\\ntwo\\nthree\\n' > shared").await?;
    fs::write(&path, "first\nowner\nthree\n")?;
    call(&app, &run, json!({"op":"snapshot","action":"create"})).await?;
    bash(&app, &run, "printf 'first\\nowner\\nlast\\n' > shared").await?;
    let saved = changes::prepare(&app, &run, &app.shutdown)
        .await?
        .context("Missing task edits")?;
    app.transaction(|db| {
        saved.commit(db, &run.id)?;
        finish(db, &run.id, "completed", None)
    })?;
    let args = json!({"run":run.id, "path":"shared"});
    let diff = commands::handle(&app, "turn.diff", &args, &uuid()).await?;
    assert!(
        s(&diff["diff"]).contains("+first\n two\n-three\n+last"),
        "{diff}"
    );
    let result = commands::handle(&app, "turn.undo", &args, &uuid()).await?;
    assert_eq!(result["undone"], true, "{result}");
    assert_eq!(fs::read_to_string(path)?, "one\nowner\nthree\n");
    Ok(())
}
