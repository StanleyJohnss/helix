//! Goal verification and rewind, driven through the run loop with fixture turns.
use crate::*;

fn bash(command: &str) -> Value {
    json!({"name":"workspace","args":{"op":"bash","command":command}})
}

fn command(text: &str) -> Value {
    json!({"kind":"command","text":text})
}

struct Chat {
    tmp: tempfile::TempDir,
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
            tmp,
            app,
            thread: uuid(),
            dispatch,
        })
    }

    async fn start(&self, script: Value, goal: Value) -> Result<Run> {
        let first = find(
            &self.app.db.lock(),
            "SELECT id FROM threads WHERE id=?",
            [&self.thread],
        )?
        .is_none();
        let args = json!({"thread":self.thread,"text":format!("fixture:{script}"),"goal":goal});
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

    fn goal(&self) -> Value {
        goals::view(&self.app, &self.app.db.lock(), &self.thread).unwrap()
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

#[tokio::test]
async fn a_failed_check_goes_back_to_the_model_until_it_passes() -> Result<()> {
    let chat = Chat::open().await?;
    let script = json!([["Done."], [bash("touch fixed")], ["Fixed."]]);
    let goal = json!({"text":"Create the file","checks":[command("test -f fixed")]});
    let run = chat.start(script, goal).await?;
    let run = chat.stopped(&run.id).await?;
    let goal = chat.goal();
    assert_eq!(run.status, "completed", "{goal}");
    assert_eq!(
        (s(&goal["state"]), goal["attempt"].as_u64()),
        ("passed", Some(2))
    );
    assert_eq!(goal["results"][0]["exit_code"], 0);
    // Only the verified answer stays an answer.
    assert_eq!(
        chat.count(
            "SELECT count(*) FROM events WHERE run=? AND kind='assistant'",
            &run.id
        )?,
        1
    );
    assert_eq!(
        chat.count(
            "SELECT count(*) FROM events WHERE run=? AND kind='goal'",
            &run.id
        )?,
        2
    );
    Ok(())
}

#[tokio::test]
async fn an_unchanged_failure_pauses_instead_of_looping() -> Result<()> {
    let chat = Chat::open().await?;
    let script = json!([["Done."], ["Done."], ["Done."], ["Done."]]);
    let goal = json!({"text":"Never passes","checks":[command("echo \"broken at $(date +%s) after 0.${RANDOM}s\"; exit 3")]});
    let run = chat.start(script, goal).await?;
    let run = chat.stopped(&run.id).await?;
    let goal = chat.goal();
    assert_eq!(run.status, "paused", "{goal}");
    assert_eq!(
        (s(&goal["state"]), goal["attempt"].as_u64()),
        ("stalled", Some(3))
    );
    assert_eq!(goal["results"][0]["status"], "failed");
    assert_eq!(goal["results"][0]["exit_code"], 3);
    // Resuming gives the model another try.
    chat.command("resume", json!({"run":run.id})).await?;
    let run = chat.stopped(&run.id).await?;
    assert_eq!(run.status, "completed", "{}", chat.goal());
    assert_eq!(chat.goal()["state"], "unmet");
    Ok(())
}

#[tokio::test]
async fn attempt_and_token_limits_end_with_the_goal_unmet() -> Result<()> {
    for (limits, script, reason) in [
        (
            json!({"attempts":1}),
            json!([["Done."]]),
            "Attempt limit reached",
        ),
        (
            json!({"tokens":100}),
            json!([[bash("true")], ["Done."]]),
            "Token limit reached",
        ),
    ] {
        let chat = Chat::open().await?;
        let goal = json!({"text":"Fails","limits":limits,
            "checks":[command("false"),{"kind":"criterion","text":"quote:Done."}]});
        let run = chat.start(script, goal).await?;
        let run = chat.stopped(&run.id).await?;
        let goal = chat.goal();
        assert_eq!(run.status, "completed");
        assert_eq!((s(&goal["state"]), s(&goal["reason"])), ("unmet", reason));
        assert_eq!(goal["results"][0]["status"], "failed");
        // A criterion that was never judged is not reported as anything else.
        assert_eq!(goal["results"][1]["status"], "pending");
    }
    Ok(())
}

#[tokio::test]
async fn a_criterion_needs_evidence_that_is_in_the_record() -> Result<()> {
    let chat = Chat::open().await?;
    let script = json!([["The report is ready."]]);
    let goal = json!({"text":"Report","limits":{"attempts":1},"checks":[
        {"kind":"criterion","text":"quote:report is ready"},
        {"kind":"criterion","text":"quote:tests were run"}]});
    let run = chat.start(script, goal).await?;
    chat.stopped(&run.id).await?;
    let goal = chat.goal();
    assert_eq!(goal["results"][0]["status"], "passed", "{goal}");
    assert_eq!(goal["results"][0]["evidence"], "report is ready");
    assert_eq!(goal["results"][1]["status"], "unverified", "{goal}");
    assert_eq!(goal["state"], "unmet");
    // The judge's reply is read by the service, not shown.
    let shown = "SELECT count(*) FROM events WHERE run=? AND text LIKE '%verdict%'";
    assert_eq!(chat.count(shown, &run.id)?, 0);
    Ok(())
}

#[tokio::test]
async fn cancel_during_a_check_reports_nothing_as_passed() -> Result<()> {
    let chat = Chat::open().await?;
    let goal = json!({"text":"Slow","checks":[command("touch began; sleep 30; true")]});
    let run = chat.start(json!([["Done."]]), goal).await?;
    chat.until(|| run.cwd.join("began").exists()).await?;
    assert_eq!(chat.goal()["state"], "verifying");
    chat.command("cancel", json!({"run":run.id})).await?;
    let run = chat.stopped(&run.id).await?;
    let goal = chat.goal();
    assert_eq!(run.status, "cancelled");
    assert_eq!(goal["state"], "stopped", "{goal}");
    assert_eq!(goal["results"][0]["status"], "pending");
    Ok(())
}

#[tokio::test]
async fn a_restart_during_a_check_runs_it_again() -> Result<()> {
    let chat = Chat::open().await?;
    let goal = json!({"text":"Survives","checks":[
        command("echo x >> runs; test -f go || sleep 30")]});
    let run = chat.start(json!([["Done."]]), goal).await?;
    chat.until(|| run.cwd.join("runs").exists()).await?;
    chat.app.shutdown.cancel();
    chat.until(|| chat.app.active.lock().is_empty()).await?;
    std::fs::write(run.cwd.join("go"), "")?;
    let app = Service::open(chat.tmp.path().canonicalize()?, true).await?;
    let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
    chat.until(|| Run::get(&app.db.lock(), &run.id).unwrap().status == "completed")
        .await?;
    dispatch.abort();
    let goal = goals::view(&app, &app.db.lock(), &chat.thread)?;
    assert_eq!(
        (s(&goal["state"]), goal["attempt"].as_u64()),
        ("passed", Some(1))
    );
    assert_eq!(std::fs::read_to_string(run.cwd.join("runs"))?, "x\nx\n");
    Ok(())
}

#[tokio::test]
async fn a_correction_replaces_a_running_check() -> Result<()> {
    let chat = Chat::open().await?;
    let script = json!([["Done."], ["Done with the correction."]]);
    let goal =
        json!({"text":"Steer","checks":[command("test -f go || { touch began; sleep 30; }")]});
    let run = chat.start(script, goal).await?;
    chat.until(|| run.cwd.join("began").exists()).await?;
    std::fs::write(run.cwd.join("go"), "")?;
    chat.command(
        "steer",
        json!({"run":run.id,"text":"Also mention the correction."}),
    )
    .await?;
    let run = chat.stopped(&run.id).await?;
    assert_eq!(run.status, "completed", "{}", chat.goal());
    assert_eq!(run.turns, 2);
    assert_eq!(chat.goal()["state"], "passed");
    Ok(())
}

/// Two turns: the second changes one file and adds another.
async fn two_turns() -> Result<(Chat, Run, Run)> {
    let chat = Chat::open().await?;
    let first = chat
        .start(json!([[bash("echo one > a")], ["First."]]), Value::Null)
        .await?;
    let first = chat.stopped(&first.id).await?;
    let second = chat
        .start(
            json!([[bash("echo two > a; echo new > b")], ["Second."]]),
            Value::Null,
        )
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
    let third = chat.start(json!([["Third."]]), Value::Null).await?;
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
    let third = chat
        .start(json!([[bash("touch began; sleep 30")]]), Value::Null)
        .await?;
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
async fn rewinding_the_verified_turn_resets_the_goal_until_undone() -> Result<()> {
    let chat = Chat::open().await?;
    let run = chat
        .start(
            json!([[bash("echo one > a")], ["Done."]]),
            json!({"text":"Write a","checks":[command("test -f a")]}),
        )
        .await?;
    let run = chat.stopped(&run.id).await?;
    assert_eq!(chat.goal()["state"], "passed");
    let event = chat.event_id(&run.id)?;
    let args = json!({"thread":chat.thread,"event":event});
    let done = chat.command("rewind.apply", args).await?;
    let goal = chat.goal();
    assert_eq!(
        (&goal["state"], &goal["results"][0]["status"]),
        (&json!("active"), &json!("pending"))
    );
    chat.command("rewind.undo", json!({"id":done["id"]}))
        .await?;
    assert_eq!(chat.goal()["state"], "passed");
    Ok(())
}
