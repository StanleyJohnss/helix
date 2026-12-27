//! Rewind, driven through the run loop with fixture turns.
use crate::*;

fn bash(command: &str) -> Value {
    json!({"name":"workspace","args":{"op":"bash","command":command}})
}

struct Chat {
    _tmp: tempfile::TempDir,
    app: App,
    thread: String,
    dispatch: tokio::task::JoinHandle<()>,
}

impl Chat {
    async fn open() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
        Ok(Self {
            _tmp: tmp,
            app,
            thread: uuid(),
            dispatch,
        })
    }

    async fn start(&self, script: Value) -> Result<Run> {
        let first = find(
            &self.app.db.lock(),
            "SELECT id FROM threads WHERE id=?",
            [&self.thread],
        )?
        .is_none();
        let args = json!({"thread":self.thread,"text":format!("fixture:{script}")});
        let name = if first { "chat.start" } else { "send" };
        let started = commands::handle(&self.app, name, &args, &uuid()).await?;
        let db = self.app.db.lock();
        Run::get(&db, required(&started, "run")?)
    }

    /// Wait until the run stops working.
    async fn stopped(&self, id: &str) -> Result<Run> {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let run = Run::get(&self.app.db.lock(), id)?;
                if !matches!(run.status.as_str(), "ready" | "running" | "waiting")
                    && !self.app.active.lock().contains_key(id)
                {
                    return Ok::<_, anyhow::Error>(run);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("The task did not stop")?
    }

    async fn until(&self, mut ready: impl FnMut() -> bool) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .context("Condition not reached")
    }

    async fn command(&self, name: &str, args: Value) -> Result<Value> {
        commands::handle(&self.app, name, &args, &uuid()).await
    }

    fn event_id(&self, run: &str) -> Result<i64> {
        Ok(self.app.db.lock().query_row(
            "SELECT min(id) FROM events WHERE run=? AND kind='user'",
            [run],
            |r| r.get(0),
        )?)
    }

    fn count(&self, sql: &str, value: &str) -> Result<i64> {
        Ok(self.app.db.lock().query_row(sql, [value], |r| r.get(0))?)
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.dispatch.abort();
    }
}

/// Two turns: the second changes one file and adds another.
async fn two_turns() -> Result<(Chat, Run, Run)> {
    let chat = Chat::open().await?;
    let first = chat
        .start(json!([[bash("echo one > a")], ["First."]]))
        .await?;
    let first = chat.stopped(&first.id).await?;
    let second = chat
        .start(json!([[bash("echo two > a; echo new > b")], ["Second."]]))
        .await?;
    let second = chat.stopped(&second.id).await?;
    Ok((chat, first, second))
}

/// The model input of a run's next request.
fn request_input(chat: &Chat, run: &str) -> Result<String> {
    let db = chat.app.db.lock();
    let run = Run::get(&db, run)?;
    Ok(json!(run.history(&db, &chat.app.root).input()?).to_string())
}

fn read(run: &Run, name: &str) -> String {
    std::fs::read_to_string(run.cwd.join(name)).unwrap_or_default()
}

#[tokio::test]
async fn rewind_restores_chat_and_files_and_undo_brings_them_back() -> Result<()> {
    let (chat, first, second) = two_turns().await?;
    let event = chat.event_id(&second.id)?;
    let args = json!({"thread":chat.thread,"event":event});
    let preview = chat.command("rewind.preview", args.clone()).await?;
    assert_eq!(preview["turns"], 1, "{preview}");
    assert_eq!(
        preview["files"],
        json!([{"path":"a","change":"modified"},{"path":"b","change":"deleted"}])
    );
    assert_eq!(preview["effects"][0]["kind"], "shell command");
    assert!(preview["blocked"].is_null());

    let mut apply = args;
    apply["files"] = json!(true);
    let done = chat.command("rewind.apply", apply).await?;
    let branch = required(&done, "branch")?.to_owned();
    assert_eq!(read(&second, "a"), "one\n");
    assert!(!second.cwd.join("b").exists());
    let runs = "SELECT count(*) FROM runs WHERE thread=?";
    assert_eq!(chat.count(runs, &chat.thread)?, 1);
    assert_eq!(chat.count(runs, &branch)?, 1);
    // The next request of this chat no longer contains the rewound turn.
    let input = request_input(&chat, &first.id)?;
    assert!(
        input.contains("First.") && !input.contains("Second."),
        "{input}"
    );
    let view = chat
        .command("snapshot", json!({"thread":chat.thread}))
        .await?;
    assert_eq!(view["rewind"]["id"], done["id"]);
    assert!(!view["events"].to_string().contains("Second."));

    let undone = chat
        .command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    assert_eq!(undone["conflicts"], json!([]));
    assert_eq!(
        (read(&second, "a"), read(&second, "b")),
        ("two\n".into(), "new\n".into())
    );
    assert_eq!(chat.count(runs, &chat.thread)?, 2);
    assert_eq!(
        chat.count("SELECT count(*) FROM threads WHERE id=?", &branch)?,
        0
    );
    let input = request_input(&chat, &second.id)?;
    assert!(input.contains("First.") && input.contains("Second."));
    Ok(())
}

#[tokio::test]
async fn undo_keeps_later_edits_and_later_turns() -> Result<()> {
    let (chat, _, second) = two_turns().await?;
    let event = chat.event_id(&second.id)?;
    let done = chat
        .command(
            "rewind.apply",
            json!({"thread":chat.thread,"event":event,"files":true}),
        )
        .await?;
    std::fs::write(second.cwd.join("a"), "mine\n")?;
    let third = chat.start(json!([["Third."]])).await?;
    chat.stopped(&third.id).await?;
    let undone = chat
        .command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    assert_eq!(undone["conflicts"], json!(["a"]));
    assert_eq!(
        (read(&second, "a"), read(&second, "b")),
        ("mine\n".into(), "new\n".into())
    );
    let kept = required(&undone, "kept")?;
    assert_eq!(
        chat.count("SELECT count(*) FROM runs WHERE thread=?", kept)?,
        1
    );
    assert_eq!(
        chat.count("SELECT count(*) FROM runs WHERE thread=?", &chat.thread)?,
        2
    );
    Ok(())
}

#[tokio::test]
async fn rewind_is_refused_while_work_is_active() -> Result<()> {
    let (chat, _, second) = two_turns().await?;
    let event = chat.event_id(&second.id)?;
    let third = chat.start(json!([[bash("touch began; sleep 30")]])).await?;
    chat.until(|| third.cwd.join("began").exists()).await?;
    let args = json!({"thread":chat.thread,"event":event,"files":true});
    let preview = chat.command("rewind.preview", args.clone()).await?;
    assert!(preview["blocked"].is_string(), "{preview}");
    assert!(chat.command("rewind.apply", args).await.is_err());
    assert_eq!(read(&second, "a"), "two\n");
    chat.command("cancel", json!({"run":third.id})).await?;
    chat.stopped(&third.id).await?;
    Ok(())
}

#[tokio::test]
async fn an_undo_that_was_not_saved_can_be_tried_again() -> Result<()> {
    let (chat, _first, second) = two_turns().await?;
    let event = chat.event_id(&second.id)?;
    let args = json!({"thread":chat.thread,"event":event});
    let done = chat.command("rewind.apply", args).await?;
    let undo = json!({"id":done["id"]});
    // The transaction fails after the turns have moved and before its commit.
    chat.app.db.lock().execute_batch(
        "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF cursor ON run_edits WHEN OLD.cursor=-1 AND NEW.cursor>0 BEGIN SELECT RAISE(ABORT,'refused'); END",
    )?;
    assert!(chat.command("rewind.undo", undo.clone()).await.is_err());
    chat.app
        .db
        .lock()
        .execute_batch("DROP TRIGGER temp.refuse")?;
    chat.command("rewind.undo", undo.clone()).await?;
    let runs = "SELECT count(*) FROM runs WHERE thread=?";
    assert_eq!(chat.count(runs, &chat.thread)?, 2);
    assert!(chat.command("rewind.undo", undo).await.is_err());
    Ok(())
}

#[tokio::test]
async fn an_undo_noted_late_leaves_turns_and_files_that_moved_on() -> Result<()> {
    let (chat, first, second) = two_turns().await?;
    let args = json!({"thread":chat.thread,"event":chat.event_id(&first.id)?});
    let done = chat.command("rewind.apply", args).await?;
    let undo = json!({"id":done["id"]});
    let file = chat
        .app
        .root
        .join("rewinds")
        .join(format!("{}.json", s(&done["id"])));
    let before = std::fs::read(&file)?;
    chat.command("rewind.undo", undo.clone()).await?;
    // Unpublished data in the same folder must not resurrect a finished Undo.
    std::fs::write(file.with_extension("tmp"), &before)?;
    assert!(crate::rewind::latest(&chat.app, &chat.thread).is_null());
    // The service stopped before the record was saved. Later another rewind
    // took the second turn away and the file changed.
    std::fs::write(&file, before)?;
    let other = chat.command("thread.create", json!({})).await?;
    chat.app.db.lock().execute(
        "UPDATE runs SET thread=? WHERE id=?",
        params![s(&other["id"]), second.id],
    )?;
    std::fs::write(first.cwd.join("a"), "later\n")?;
    let error = chat.command("rewind.undo", undo).await.unwrap_err();
    assert!(error.to_string().contains("have moved"), "{error}");
    assert_eq!(read(&first, "a"), "later\n");
    Ok(())
}

#[tokio::test]
async fn snapshots_are_pinned_only_while_a_rewind_can_be_undone() -> Result<()> {
    let (chat, _first, second) = two_turns().await?;
    let pins = |value: i64| -> Result<i64> {
        let sql = "SELECT count(*) FROM workspace_snapshots WHERE pinned=?";
        Ok(chat.app.db.lock().query_row(sql, [value], |r| r.get(0))?)
    };
    let args = json!({"thread":chat.thread,"event":chat.event_id(&second.id)?,"files":true});
    let done = chat.command("rewind.apply", args.clone()).await?;
    assert_eq!(pins(2)?, 2);
    chat.command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    assert_eq!(pins(2)?, 0);

    // A pin set by hand stays, also after the chat is gone.
    chat.app.db.lock().execute(
        "UPDATE workspace_snapshots SET pinned=1 WHERE run=? AND kind='baseline'",
        [&second.id],
    )?;
    chat.command("rewind.apply", args).await?;
    assert_eq!((pins(1)?, pins(2)?), (1, 1));
    // A damaged record keeps the pins and does not fail the deletion.
    let damaged = chat.app.root.join("rewinds/damaged.json");
    std::fs::write(&damaged, "{")?;
    chat.command("thread.delete", json!({"thread":chat.thread}))
        .await?;
    assert_eq!((pins(1)?, pins(2)?), (1, 1));
    std::fs::remove_file(damaged)?;
    crate::rewind::prune(&chat.app).await?;
    assert_eq!((pins(1)?, pins(2)?), (1, 0));
    Ok(())
}

#[tokio::test]
async fn undo_keeps_notes_written_by_hand_after_the_rewind() -> Result<()> {
    let (chat, first, second) = two_turns().await?;
    let edit = async |run: &Run, base: &str, note: &str| {
        let args = json!({"thread":chat.thread,"run":run.id,"base":base,"note":note});
        chat.command("memory.edit", args).await
    };
    assert_eq!(edit(&second, "", "draft").await?["revision"], 1);
    assert_eq!(edit(&second, "draft", "second turn").await?["revision"], 2);
    let third = chat.start(json!([["Third."]])).await?;
    chat.stopped(&third.id).await?;
    let event = chat.event_id(&second.id)?;
    let args = json!({"thread":chat.thread,"event":event,"files":true});
    let done = chat.command("rewind.apply", args).await?;

    // The rewound turn took its versions along, so the same number comes back.
    assert_eq!(edit(&first, "second turn", "x").await?["conflict"], "");
    assert_eq!(edit(&first, "", "after rewind").await?["revision"], 1);
    chat.command("rewind.undo", json!({"id":done["id"]}))
        .await?;

    let args = json!({"thread":chat.thread,"run":second.id});
    let history = chat.command("memory.history", args.clone()).await?;
    let numbers: Vec<_> = history["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["revision"].as_i64().unwrap(),
                r["parent"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(numbers, [(3, 2), (2, 0), (1, 0)]);
    for (revision, note) in [(3, "second turn"), (2, "draft"), (1, "after rewind")] {
        let mut args = args.clone();
        args["revision"] = json!(revision);
        assert_eq!(chat.command("memory.history", args).await?["note"], note);
    }
    let input = request_input(&chat, &second.id)?;
    assert!(input.contains("second turn"));
    // Earlier messages can name the old numbers.
    assert_eq!(input.matches("note_revisions_renumbered").count(), 1);
    assert!(input.contains("revision 1 is now 2"), "{input}");
    let owner: String = chat.app.db.lock().query_row(
        "SELECT run FROM memory_blocks WHERE items LIKE '%note_revisions_renumbered%'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(owner, second.id);
    Ok(())
}

#[tokio::test]
async fn undo_without_newer_notes_keeps_the_numbers_and_adds_nothing() -> Result<()> {
    let (chat, _, second) = two_turns().await?;
    let args = json!({"thread":chat.thread,"run":second.id,"base":"","note":"draft"});
    chat.command("memory.edit", args).await?;
    let before = request_input(&chat, &second.id)?;
    let event = chat.event_id(&second.id)?;
    let args = json!({"thread":chat.thread,"event":event});
    let done = chat.command("rewind.apply", args).await?;
    chat.command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    assert_eq!(request_input(&chat, &second.id)?, before);
    Ok(())
}

#[tokio::test]
async fn a_rewind_never_selects_a_source_that_a_project_move_retired() -> Result<()> {
    let (chat, first, second) = two_turns().await?;
    let source = {
        let db = chat.app.db.lock();
        let root = &chat.app.root;
        let peer = helix_memory::Memory::new(&db, root, &second.project, "peer", "x");
        let file = chat._tmp.path().join("log");
        std::fs::write(&file, "retired text")?;
        let source = peer.archive_file("log", &file, "bash", true)?;
        let memory = second.history(&db, root);
        memory.command(json!({"op":"edit","evidence":[{"id":source}]}))?;
        // As after a move to another project and back.
        db.execute(
            "INSERT INTO memory_scope_limits(project,thread,through_revision) VALUES(?,?,1)",
            [&second.project, &chat.thread],
        )?;
        memory.command(json!({"op":"edit","note":"second turn"}))?;
        source
    };
    let event = chat.event_id(&second.id)?;
    let args = json!({"thread":chat.thread,"event":event});
    let done = chat.command("rewind.apply", args).await?;
    {
        // The same number is free again for a new selection.
        let db = chat.app.db.lock();
        let memory = first.history(&db, &chat.app.root);
        memory.command(json!({"op":"edit","evidence":[{"id":source}]}))?;
        assert!(json!(memory.input()?).to_string().contains("retired text"));
    }
    chat.command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    let db = chat.app.db.lock();
    let memory = second.history(&db, &chat.app.root);
    let restored = memory.command(json!({"op":"history","revision":2}))?;
    assert_eq!(restored["unavailable"][0]["id"], source, "{restored}");
    memory.command(json!({"op":"restore","revision":2}))?;
    assert!(!json!(memory.input()?).to_string().contains("retired text"));
    // Later versions can select it again.
    memory.command(json!({"op":"edit","evidence":[{"id":source}]}))?;
    assert!(json!(memory.input()?).to_string().contains("retired text"));
    Ok(())
}

#[tokio::test]
async fn turn_changes_show_only_the_agents_edits_and_undo_preserves_later_work() -> Result<()> {
    let chat = Chat::open().await?;
    let first = chat
        .start(json!([
            [bash(
                "printf 'one\\ntwo\\nthree\\n' > file; echo keep > old; echo gone > gone"
            )],
            ["Ready."]
        ]))
        .await?;
    let first = chat.stopped(&first.id).await?;
    let second = chat.start(json!([[bash("printf 'new\\nfirst\\ntwo\\nthree\\n' > file; mv old renamed; rm gone; printf 'created' > fresh")], ["Edited."]])).await?;
    let second = chat.stopped(&second.id).await?;
    assert_eq!(second.status, "completed");
    let file = first.cwd.join("file");
    std::fs::write(&file, "new\nfirst\ntwo\nowner\n")?;
    std::fs::write(first.cwd.join("other"), "mine")?;
    let args = json!({"thread":chat.thread,"run":second.id});
    let view = chat.command("snapshot", args.clone()).await?;
    let preview = &view["runs"][1]["changes"];
    assert_eq!(preview["count"], 4, "{preview}");
    assert_eq!(preview["files"].as_array().unwrap().len(), 3);
    assert_eq!(preview["added"], 3);
    assert_eq!(preview["removed"], 2);
    let changes = chat.command("turn.changes", args.clone()).await?;
    assert_eq!(changes["root"], json!(first.cwd));
    let files = changes["files"].as_array().unwrap();
    let entry = |name: &str| files.iter().find(|file| file["path"] == name).unwrap();
    assert_eq!(entry("file")["status"], "modified");
    assert_eq!(entry("file")["added"], 2);
    assert_eq!(entry("file")["removed"], 1);
    assert_eq!(entry("renamed")["status"], "renamed");
    assert_eq!(entry("renamed")["from"], "old");
    assert_eq!(entry("fresh")["status"], "added");
    assert_eq!(entry("gone")["status"], "deleted");
    let patch = chat
        .command("turn.diff", json!({"run":second.id,"path":"file"}))
        .await?;
    assert!(
        s(&patch["diff"]).contains("-one\n+new\n+first\n"),
        "{patch}"
    );
    assert!(!s(&patch["diff"]).contains("owner"));
    let result = chat.command("turn.undo", args.clone()).await?;
    assert_eq!(result["undone"], true, "{result}");
    assert!(result["safety"].is_string());
    assert_eq!(read(&first, "file"), "one\ntwo\nowner\n");
    assert_eq!(read(&first, "other"), "mine");
    assert_eq!(read(&first, "old"), "keep\n");
    assert_eq!(read(&first, "gone"), "gone\n");
    assert!(!first.cwd.join("fresh").exists());
    assert!(!first.cwd.join("renamed").exists());
    let update = chat
        .command(
            "snapshot",
            json!({"thread":chat.thread,"cursor":view["cursor"],
        "after_event":view["events"].as_array().unwrap().last().unwrap()["id"],"run_deltas":true}),
        )
        .await?;
    assert_eq!(
        update["runs"].as_array().unwrap().last().unwrap()["changes"]["undone"],
        true,
        "{update}"
    );
    assert_eq!(
        chat.count("SELECT count(*) FROM runs WHERE thread=?", &chat.thread)?,
        2
    );
    Ok(())
}

#[tokio::test]
async fn turn_undo_reports_conflicts_and_never_reapplies_successful_paths() -> Result<()> {
    let chat = Chat::open().await?;
    let first = chat
        .start(json!([[bash("echo one > a")], ["First."]]))
        .await?;
    chat.stopped(&first.id).await?;
    let second = chat
        .start(json!([
            [bash("echo two > a; echo new > b; echo new > c")],
            ["Second."]
        ]))
        .await?;
    let second = chat.stopped(&second.id).await?;
    let args = json!({"run":second.id});
    std::fs::write(second.cwd.join("a"), "owner\n")?;
    // The owner already restored this path before clicking Undo.
    std::fs::remove_file(second.cwd.join("c"))?;
    let result = chat.command("turn.undo", args.clone()).await?;
    assert_eq!(result["conflicts"], json!(["a"]), "{result}");
    assert_eq!(result["undone"], false);
    assert_eq!(read(&second, "a"), "owner\n");
    assert!(!second.cwd.join("b").exists());
    std::fs::write(second.cwd.join("b"), "new\n")?;
    std::fs::write(second.cwd.join("c"), "new\n")?;
    std::fs::write(second.cwd.join("a"), "two\n")?;
    let retry = chat.command("turn.undo", args.clone()).await?;
    assert_eq!(retry["undone"], true, "{retry}");
    assert_eq!(read(&second, "a"), "one\n");
    std::fs::write(second.cwd.join("a"), "two\n")?;
    let repeated = chat.command("turn.undo", args).await?;
    assert_eq!(repeated["safety"], retry["safety"]);
    assert_eq!(read(&second, "a"), "two\n");
    assert_eq!(read(&second, "b"), "new\n");
    assert_eq!(read(&second, "c"), "new\n");
    Ok(())
}

#[tokio::test]
async fn turn_changes_in_git_survive_checkpoints_without_touching_the_index() -> Result<()> {
    let chat = Chat::open().await?;
    let first = chat
        .start(json!([
            [bash(
                "git init -q --template=; echo staged > source; git add source; echo dirty > source"
            )],
            ["Ready."]
        ]))
        .await?;
    let first = chat.stopped(&first.id).await?;
    let index = first.cwd.join(".git/index");
    let original = std::fs::read(&index)?;
    let checkpoint = json!({"name":"workspace","args":{"op":"snapshot","action":"create"}});
    let task = chat
        .start(json!([
            [
                bash("echo step > source"),
                checkpoint,
                bash("echo final >> source; printf '\\0\\1' > image.bin")
            ],
            ["Done."]
        ]))
        .await?;
    let task = chat.stopped(&task.id).await?;
    let args = json!({"run":task.id});
    let changes = chat.command("turn.changes", args.clone()).await?;
    assert_eq!(changes["count"], 2);
    assert_eq!(changes["added"], 2);
    assert_eq!(changes["removed"], 1);
    assert_eq!(changes["files"][0]["binary"], true);
    let result = chat.command("turn.undo", args).await?;
    assert_eq!(result["undone"], true);
    assert_eq!(read(&task, "source"), "dirty\n");
    assert_eq!(std::fs::read(index)?, original);
    let unchanged = chat
        .start(json!([[bash("echo ephemeral > temp; rm temp")], ["Done."]]))
        .await?;
    let unchanged = chat.stopped(&unchanged.id).await?;
    let view = chat
        .command("snapshot", json!({"thread":chat.thread}))
        .await?;
    let row = view["runs"].as_array().unwrap().last().unwrap();
    assert_eq!(row["id"], unchanged.id);
    assert!(row["changes"].is_null());
    Ok(())
}

#[tokio::test]
async fn turn_review_is_retained_and_expires_with_the_original_snapshot() -> Result<()> {
    let (mut chat, first, second) = two_turns().await?;
    // Keep the result of the second task while retiring the first, including
    // pruning unreachable objects from the shared private repository.
    chat.app.db.lock().execute(
        "UPDATE workspace_snapshots SET pinned=1 WHERE run=? AND kind='baseline'",
        [&second.id],
    )?;
    chat.dispatch.abort();
    chat.app.shutdown.cancel();
    chat.app = Service::open(chat._tmp.path().canonicalize()?, true).await?;
    let cleanup = |days: i64| {
        let app = chat.app.clone();
        tokio::task::spawn_blocking(move || workspace::collect(&app, now() + days * 86_400))
    };
    cleanup(32).await??;
    let diff = |run: &Run| chat.command("turn.diff", json!({"run":run.id, "path":"a"}));
    assert!(diff(&first).await.is_err());
    assert!(s(&diff(&second).await?["diff"]).contains("-one\n+two"));
    chat.app.db.lock().execute(
        "UPDATE workspace_snapshots SET pinned=0 WHERE run=?",
        [&second.id],
    )?;
    cleanup(33).await??;
    assert!(diff(&second).await.is_err());
    let snapshot = chat
        .command("snapshot", json!({"thread":chat.thread}))
        .await?;
    assert!(snapshot["runs"][1]["changes"].is_null());
    Ok(())
}
