use super::*;
use crate::tests::setup;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::atomic::Ordering;

async fn call(app: &App, cmd: &str, args: Value) -> Result<Value> {
    commands::handle(app, cmd, &args, &uuid()).await
}

async fn ask(app: &App, r: &Run, args: Value) -> Result<Value> {
    tools::execute(app, r, &uuid(), "document", args, &CancellationToken::new()).await
}

fn file(folder: &Path, name: &str, text: &str) -> PathBuf {
    let path = folder.join(name);
    fs::write(&path, text).unwrap();
    path.canonicalize().unwrap()
}

fn ids(versions: &Value) -> Vec<String> {
    versions
        .as_array()
        .unwrap()
        .iter()
        .map(|v| s(&v["id"]).to_owned())
        .collect()
}

/// Stands in for the Swift helper. A "PDF" holds its page text after line one.
fn helper(app: &App, folder: &Path, script: &str) {
    let path = folder.join("helper.sh");
    fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    *app.documents.helper.lock() = Some(path);
}

/// Text reading, editing and creation live in helix-documents. Tests that need
/// them say so and pass once it provides them.
fn engine() -> bool {
    let built =
        helix_documents::create(Path::new("a.txt"), &json!("x"), &|_| bail!("none")).is_ok();
    if !built {
        eprintln!("SKIPPED: helix-documents has no text support yet");
    }
    built
}

#[tokio::test]
async fn outside_changes_restore_and_stale_bases_keep_every_state() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let target = file(files.path(), "notes.txt", "one\n");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640))?;
    let link = files.path().join("link.txt");
    symlink(&target, &link)?;
    let path = json!(link);

    let opened = call(&app, "document.open", json!({"path":path})).await?;
    assert_eq!(opened["document"]["path"], json!(target));
    assert_eq!(opened["document"]["version"], "v1");
    assert_eq!(opened["document"]["reviewed"], "v1");
    assert_eq!(opened["versions"][0]["author"], "outside");

    fs::write(&target, "two\n")?;
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(state["document"]["version"], "v2");
    assert!(state["model"].is_null() && state["comments"].is_array());

    // A stale base is refused, and the outside change it missed is kept.
    fs::write(&target, "three\n")?;
    let stale = call(
        &app,
        "document.edit",
        json!({"path":path,"base":"v2","changes":[{"at":"line=1","text":"mine"}]}),
    )
    .await;
    assert!(stale.unwrap_err().to_string().contains("document changed"));
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]), ["v1", "v2", "v3"]);

    let attribute = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "org.helix.test", "kept"])
        .arg(&target)
        .status()?;
    assert!(attribute.success());
    let restored = call(
        &app,
        "document.restore",
        json!({"path":path,"version":"v1"}),
    )
    .await?;
    assert_eq!(fs::read_to_string(&target)?, "one\n");
    assert!(fs::symlink_metadata(&link)?.is_symlink());
    assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o777, 0o640);
    let attribute = std::process::Command::new("/usr/bin/xattr")
        .args(["-p", "org.helix.test"])
        .arg(&target)
        .output()?;
    assert_eq!(attribute.stdout, b"kept\n");
    assert_eq!(restored["document"]["version"], "v4");
    assert_eq!(restored["document"]["reviewed"], "v4");
    assert_eq!(restored["versions"][3]["author"], "user");

    let kept = call(&app, "document.review", json!({"path":path,"version":"v2"})).await?;
    assert_eq!(kept["document"]["reviewed"], "v2");
    let earlier = call(&app, "document.open", json!({"path":path,"version":"v2"})).await?;
    assert_eq!(earlier["document"]["editable"], false);
    assert_eq!(
        fs::read_to_string(s(&earlier["document"]["source"]))?,
        "two\n"
    );

    fs::set_permissions(&target, fs::Permissions::from_mode(0o440))?;
    let refused = call(
        &app,
        "document.restore",
        json!({"path":path,"version":"v2"}),
    )
    .await;
    assert!(refused.unwrap_err().to_string().contains("read-only"));
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]).len(), 4);
    assert_eq!(fs::read_to_string(&target)?, "one\n");

    let recent = call(&app, "document.recent", json!({})).await?;
    assert_eq!(recent["documents"][0]["path"], json!(target));
    assert_eq!(recent["documents"][0]["kind"], "text");
    Ok(())
}

#[tokio::test]
async fn a_version_recorded_before_a_crash_is_dropped_when_the_file_never_changed() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let path = file(files.path(), "plan.txt", "before");
    call(&app, "document.open", json!({"path":path})).await?;
    let dir = store::folder(&app.root, &store::path_id(&path));
    let crash = |bytes: &str| -> Result<()> {
        store::write_private(&dir.join("blobs").join(digest(bytes)), bytes.as_bytes())?;
        let mut state: Value = serde_json::from_slice(&fs::read(dir.join("state.json"))?)?;
        state["writing"] = json!(true);
        state["versions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"v2","at":1,
            "author":"astra","digest":digest(bytes),"bytes":bytes.len()}));
        store::write_private(&dir.join("state.json"), state.to_string().as_bytes())
    };
    crash("never written")?;
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]), ["v1"]);
    assert!(!dir.join("blobs").join(digest("never written")).exists());

    // The crash came after the file was renamed: the version stands.
    crash("written")?;
    fs::write(&path, "written")?;
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]), ["v1", "v2"]);
    Ok(())
}

#[tokio::test]
async fn a_failed_write_keeps_old_versions_and_an_outside_save_wins() -> Result<()> {
    if !engine() {
        return Ok(());
    }
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let path = file(files.path(), "log.txt", "one\n");
    call(&app, "document.open", json!({"path":path})).await?;
    fs::write(&path, "two\n")?;
    call(&app, "document.state", json!({"path":path})).await?;
    app.documents.max_versions.store(2, Ordering::Relaxed);
    let changes = [Change {
        find: Some("two".into()),
        replace: Some("three".into()),
        ..Change::default()
    }];
    let stamp = || Stamp {
        author: "astra",
        note: None,
        run: None,
        thread: None,
    };
    let save = |check: &dyn Fn() -> Result<()>| {
        edit(&app, &path, None, None, &changes, stamp(), check).map(|_| ())
    };
    assert!(save(&|| bail!("Cancelled")).is_err());
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]), ["v1", "v2"]);
    // Another app saves while the new file is being prepared.
    let outside = save(&|| Ok(fs::write(&path, "two, by hand\n")?));
    assert!(outside.unwrap_err().to_string().contains("saved elsewhere"));
    assert_eq!(fs::read_to_string(&path)?, "two, by hand\n");
    Ok(())
}

/// Runs `act` once, the first time the service reaches `point`.
fn at(app: &App, point: &'static str, act: impl FnOnce() + Send + 'static) {
    let act = Mutex::new(Some(act));
    *app.documents.hook.lock() = Some(std::sync::Arc::new(move |reached: &str| {
        if reached == point
            && let Some(act) = act.lock().take()
        {
            act();
        }
    }));
}

/// Another program's way of saving: a new file renamed over the old one.
fn replaced(path: &Path, text: &str) {
    let next = path.with_extension("next");
    fs::write(&next, text).unwrap();
    fs::rename(next, path).unwrap();
}

async fn mine(app: &App, path: &Path, base: &str) -> Result<Value> {
    let changes = json!([{"find":"one","replace":"mine"}]);
    let args = json!({"path":path,"base":base,"changes":changes});
    call(app, "document.edit", args).await
}

#[tokio::test]
async fn a_save_by_another_program_at_the_last_moment_is_not_overwritten() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let path = file(files.path(), "log.txt", "one\n");
    call(&app, "document.open", json!({"path":path})).await?;
    let other = path.clone();
    at(&app, "rename", move || replaced(&other, "theirs\n"));
    let refused = mine(&app, &path, "v1").await;
    assert_eq!(fs::read_to_string(&path)?, "theirs\n");
    assert!(refused.unwrap_err().to_string().contains("saved elsewhere"));
    let state = call(&app, "document.state", json!({"path":path})).await?;
    assert_eq!(ids(&state["versions"]), ["v1", "v3"]);
    // Nothing is left beside the user's file.
    assert_eq!(fs::read_dir(files.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn blobs_stay_while_referenced_and_damaged_ones_are_never_written_back() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let path = file(files.path(), "log.txt", "a");
    call(&app, "document.open", json!({"path":path})).await?;
    app.documents.max_versions.store(2, Ordering::Relaxed);
    app.documents.max_bytes.store(1 << 20, Ordering::Relaxed);
    let state = || call(&app, "document.state", json!({"path":path}));
    fs::write(&path, "b")?;
    state().await?;
    // v1 is reviewed and stays; v3 shares its blob.
    fs::write(&path, "a")?;
    assert_eq!(ids(&state().await?["versions"]), ["v1", "v3"]);
    let blobs = store::folder(&app.root, &store::path_id(&path)).join("blobs");
    assert_eq!(fs::read(blobs.join(digest("a")))?, b"a");
    assert!(!blobs.join(digest("b")).exists());
    fs::write(&path, "c")?;
    state().await?;
    // A blob cut short by a crash or a full disk.
    fs::write(blobs.join(digest("a")), "")?;
    let restore = json!({"path":path,"version":"v1"});
    let refused = call(&app, "document.restore", restore.clone()).await;
    assert!(refused.unwrap_err().to_string().contains("damaged"));
    assert_eq!(fs::read_to_string(&path)?, "c");
    // Seeing the same contents again repairs it.
    fs::write(&path, "a")?;
    state().await?;
    assert_eq!(fs::read(blobs.join(digest("a")))?, b"a");
    Ok(())
}

/// A document with two kept versions, the file holding the second.
async fn two_versions(app: &App, folder: &Path) -> Result<(PathBuf, PathBuf)> {
    let path = file(folder, "notes.txt", "one\n");
    call(app, "document.open", json!({"path":path})).await?;
    fs::write(&path, "two\n")?;
    call(app, "document.state", json!({"path":path})).await?;
    let dir = store::folder(&app.root, &store::path_id(&path));
    Ok((path, dir))
}

/// The contents every listed version restores to, sorted.
fn contents(dir: &Path, versions: &Value) -> Vec<String> {
    let mut found: Vec<_> = versions
        .as_array()
        .unwrap()
        .iter()
        .map(|v| fs::read_to_string(dir.join("blobs").join(s(&v["digest"]))).unwrap())
        .collect();
    found.sort();
    found
}

#[tokio::test]
async fn a_damaged_history_is_kept_aside_and_rebuilt_from_what_survived() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let (path, dir) = two_versions(&app, files.path()).await?;
    let whole = fs::read(dir.join("state.json"))?;
    let half = whole[..whole.len() / 2].to_vec();
    let padded = [half.clone(), vec![0; whole.len() - half.len()]].concat();
    let damage: [&[u8]; 8] = [
        &half,
        b"",
        b"[]",
        b"{}",
        br#"{"versions":5}"#,
        b"null",
        &padded,
        b"\xff\xfe\0",
    ];
    for (number, damaged) in damage.into_iter().enumerate() {
        fs::write(dir.join("state.json"), damaged)?;
        let opened = call(&app, "document.open", json!({"path":path})).await?;
        let kept = match number {
            0 => "state.json.corrupt".to_owned(),
            n => format!("state.json.corrupt.{}", n + 1),
        };
        assert_eq!(fs::read(dir.join(&kept))?, damaged, "case {number}");
        let versions = opened["versions"].as_array().unwrap();
        assert_eq!(contents(&dir, &opened["versions"]), ["one\n", "two\n"]);
        // The file's contents are current. Nothing else is claimed to be known.
        let current = versions.last().unwrap();
        assert_eq!(opened["document"]["version"], current["id"]);
        assert_eq!(current["digest"], digest("two\n"));
        for version in versions {
            assert_eq!(version["author"], "recovered");
            assert_eq!(version["at"], 0);
            assert!(s(&version["note"]).contains("unknown"));
        }
        let notice = s(&opened["document"]["notice"]);
        assert!(
            notice.contains("damaged") && notice.contains(&kept),
            "{notice}"
        );
        // Told once.
        let again = call(&app, "document.open", json!({"path":path})).await?;
        assert!(again["document"]["notice"].is_null());
        assert_eq!(again["versions"], opened["versions"]);
    }
    assert_eq!(fs::read_to_string(&path)?, "two\n");
    // The first damaged file was never written over.
    assert_eq!(fs::read(dir.join("state.json.corrupt"))?, half);
    Ok(())
}

#[tokio::test]
async fn a_crash_in_the_middle_of_recovery_loses_nothing() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let (path, dir) = two_versions(&app, files.path()).await?;
    fs::write(dir.join("state.json"), "{")?;
    *app.documents.hook.lock() = Some(Arc::new(|point| {
        assert_ne!(point, "recover:kept", "stopped here");
    }));
    assert!(
        call(&app, "document.open", json!({"path":path}))
            .await
            .is_err()
    );
    assert_eq!(fs::read(dir.join("state.json"))?, b"{");
    assert_eq!(fs::read(dir.join("state.json.corrupt"))?, b"{");
    *app.documents.hook.lock() = None;
    let opened = call(&app, "document.open", json!({"path":path})).await?;
    assert_eq!(contents(&dir, &opened["versions"]), ["one\n", "two\n"]);
    assert!(s(&opened["document"]["notice"]).contains("damaged"));
    assert!(!dir.join("state.json.corrupt.2").exists());
    Ok(())
}

/// A helper that starts a child of its own and hangs, the first time. Later
/// calls answer with a page.
const HANGS: &str = r#"if [ -e "$0.pids" ]; then
  echo '{"page":1,"pages":1,"text":"second answer","ocr":true,"width":1,"height":1}'
else
  sleep 30 &
  echo "$$ $!" > "$0.pids"
  /usr/bin/nc -dU "$0.ready"
  wait
fi
"#;

/// The helper and its child, once both run.
async fn started(folder: &Path, ready: &tokio::net::UnixListener) -> Vec<i32> {
    drop(
        tokio::time::timeout(Duration::from_secs(5), ready.accept())
            .await
            .expect("The helper never started")
            .unwrap(),
    );
    fs::read_to_string(folder.join("helper.sh.pids"))
        .unwrap()
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect()
}

/// No process and no zombie is left under these ids.
async fn gone(pids: &[i32]) {
    // SAFETY: signal zero checks for the helper without sending a signal.
    let alive = |pid: &i32| unsafe { libc::kill(*pid, 0) } == 0;
    for _ in 0..300 {
        if !pids.iter().any(alive) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let left: Vec<_> = pids.iter().filter(|p| alive(p)).collect();
    for pid in &left {
        // SAFETY: the fixture reports positive PIDs for its shell and sleep child.
        unsafe { libc::kill(**pid, libc::SIGKILL) };
    }
    panic!("Still running: {left:?} of {pids:?}");
}

#[tokio::test]
async fn cancelling_recognition_ends_the_helper_and_its_children() -> Result<()> {
    let (tmp, app, r) = setup().await?;
    helper(&app, tmp.path(), HANGS);
    let ready = tokio::net::UnixListener::bind(tmp.path().join("helper.sh.ready"))?;
    file(&r.cwd, "scan.pdf", "%PDF-1.7\nx\n");
    let pids = tmp.path().join("helper.sh.pids");
    let args = json!({"op":"read","path":"scan.pdf"});

    // Stopped by the turn, with another request right behind it.
    let cancel = CancellationToken::new();
    let call = uuid();
    let reading = tools::execute(&app, &r, &call, "document", args.clone(), &cancel);
    let stop = async {
        let found = started(tmp.path(), &ready).await;
        cancel.cancel();
        found
    };
    let (result, found) = tokio::join!(reading, stop);
    assert!(result.unwrap_err().to_string().contains("Cancelled"));
    let next = ask(&app, &r, args.clone()).await?;
    assert!(s(&next["text"]).contains("second answer"), "{next}");
    gone(&found).await;

    // Abandoned: whoever asked stopped waiting.
    fs::remove_file(&pids)?;
    fs::remove_dir_all(app.root.join("documents"))?;
    let (never, call) = (CancellationToken::new(), uuid());
    let found = tokio::select! {
        result = tools::execute(&app, &r, &call, "document", args, &never) => {
            panic!("The hung helper answered: {result:?}")
        }
        found = started(tmp.path(), &ready) => found,
    };
    gone(&found).await;

    // The service stops while the interface is searching a scan.
    fs::remove_file(&pids)?;
    let path = r.cwd.join("scan.pdf");
    let search = json!({"path":path,"query":"x"});
    let stop = async {
        let found = started(tmp.path(), &ready).await;
        app.shutdown.cancel();
        found
    };
    let (result, found) = tokio::join!(call_until_stopped(&app, search), stop);
    assert!(result.unwrap_err().to_string().contains("Cancelled"));
    gone(&found).await;
    Ok(())
}

async fn call_until_stopped(app: &App, args: Value) -> Result<Value> {
    super::command(app, "search", args).await
}

/// Change the saved state of a document as JSON.
fn rewrite_state(dir: &Path, change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut state);
    let bytes = serde_json::to_vec(&state).unwrap();
    fs::write(path, &bytes).unwrap();
    bytes
}

#[tokio::test]
async fn a_state_from_a_newer_build_is_not_taken_for_damage() -> Result<()> {
    let (_tmp, app, _) = setup().await?;
    let files = tempfile::tempdir()?;
    let (path, dir) = two_versions(&app, files.path()).await?;
    let note = json!({"path":path,"op":"add","text":"keep me"});
    call(&app, "document.comment", note).await?;

    // A kind this build does not know is read again from the file.
    rewrite_state(&dir, |state| state["kind"] = json!("model"));
    let opened = call(&app, "document.open", json!({"path":path})).await?;
    assert_eq!(opened["comments"][0]["text"], "keep me");
    assert_eq!(ids(&opened["versions"]), ["v1", "v2"]);
    assert!(opened["document"]["notice"].is_null());
    assert!(!dir.join("state.json.corrupt").exists());

    // Anything else it can't understand is left alone for the build that can.
    let newer = rewrite_state(&dir, |state| state["seen"] = json!({"at":1}));
    let refused = call(&app, "document.open", json!({"path":path})).await;
    assert!(refused.unwrap_err().to_string().contains("can't read"));
    assert_eq!(fs::read(dir.join("state.json"))?, newer);
    assert!(!dir.join("state.json.corrupt").exists());

    // With the versions unusable, what else parses is carried over.
    rewrite_state(&dir, |state| state["versions"] = json!([{"id":1}]));
    let opened = call(&app, "document.open", json!({"path":path})).await?;
    assert_eq!(opened["comments"][0]["text"], "keep me");
    assert_eq!(contents(&dir, &opened["versions"]), ["one\n", "two\n"]);
    let notice = s(&opened["document"]["notice"]);
    assert!(notice.contains("Comments were kept"), "{notice}");
    Ok(())
}
