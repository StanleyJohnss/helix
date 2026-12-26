//! The working notes edited by hand. Each save adds a version, and a save
//! written from notes that have changed since is refused rather than merged.
use crate::*;

pub async fn prepare(
    app: &App,
    cmd: &str,
    args: &Value,
    id: &str,
) -> Result<helix_memory::Excerpts> {
    let excerpts = helix_memory::Excerpts::default();
    {
        let db = app.db.lock();
        if find(&db, "SELECT id FROM receipts WHERE id=?", [id])?.is_some() {
            return Ok(excerpts);
        }
        let run = Run::get(&db, required(args, "run")?)?;
        ensure!(run.thread == required(args, "thread")?, "The chat changed.");
        run.context(&db, &app.root)?
            .with_excerpts(&excerpts)
            .prepare_note_excerpts(cmd == "memory.undo")?;
    }
    sources::read_excerpts(excerpts, &CancellationToken::new()).await
}

/// Old versions stored the complete conflicting note in a receipt that
/// outlived the chat. Only memory.edit returned this exact pair of fields.
/// Keep the request ID and digest so a retry still cannot apply the edit.
pub fn forget_legacy_conflicts(db: &Connection) -> Result<()> {
    db.execute(
        r#"UPDATE receipts SET response='{"conflict":true}'
           WHERE response GLOB '{"conflict":"*","revision":[0-9]*}'
             AND length(command)=64 AND command NOT GLOB '*[^0-9a-f]*'
             AND CASE WHEN json_valid(response) THEN
               json_type(response,'$.conflict')='text'
               AND json_type(response,'$.revision')='integer'
               AND (SELECT count(*) FROM json_each(receipts.response))=2 END"#,
        [],
    )?;
    Ok(())
}

fn owner(app: &Service, db: &Connection, args: &Value) -> Result<Run> {
    let thread = required(args, "thread")?;
    ensure!(
        !app.rewinding.lock().contains(thread),
        "This chat is being rewound. Try again in a moment."
    );
    let latest = find(
        db,
        "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
        [thread],
    )?;
    let id = required(args, "run")?;
    ensure!(
        latest.as_deref() == Some(id),
        "The chat has changed. Reopen the notes and try again."
    );
    Run::get(db, id)
}

/// The text that the editor needs can change while a reply is in flight.
/// Never run the write again, even when the original base matches again.
pub fn replay_conflict(app: &Service, db: &Connection, args: &Value) -> Result<Value> {
    let run = owner(app, db, args)?;
    let memory = run.context(db, &app.root)?;
    let revision = memory.revision()?;
    let note = if revision == 0 {
        String::new()
    } else {
        memory.note(revision)?.0
    };
    Ok(json!({"conflict":note, "revision":revision}))
}

pub fn command(
    app: &App,
    db: &Connection,
    cmd: &str,
    args: &Value,
    excerpts: &helix_memory::Excerpts,
) -> Result<Value> {
    let run = owner(app, db, args)?;
    let memory = run.context(db, &app.root)?.with_excerpts(excerpts);
    if cmd == "memory.undo" {
        let base = args["base"].as_i64().context("Missing notes version.")?;
        return memory.undo_note(base);
    }
    let text = |key: &str| args[key].as_str().context("Write the notes as text.");
    memory.write_note(text("base")?, text("note")?)
}

/// The owner can edit the notes while a request or a tool call runs. Refuse a
/// change that would replace them before the model has read them.
pub fn seen(app: &Service, db: &Connection, r: &Run) -> Result<()> {
    // Later requests do not change what a background script was written from.
    // The same goes for the jobs that it starts, so look for the first one.
    let read: Option<i64> = db.query_row(
        "WITH RECURSIVE origin(id) AS (
           SELECT ?2 UNION
           SELECT substr(c.turn,6) FROM calls c JOIN origin USING(id) WHERE c.turn GLOB 'code:*')
         SELECT max(started_ms)/1000 FROM requests WHERE run=?1 AND kind='model'
           AND started_ms/1000<=coalesce(
             (SELECT min(started) FROM jobs JOIN origin USING(id)),started_ms/1000)",
        params![r.id, r.job],
        |row| row.get(0),
    )?;
    if let Some(read) = read {
        ensure!(
            !r.history(db, &app.root).edited_since(read)?,
            "The user has just edited the working note, so nothing was changed. Your next request shows the new text. Then make the change again if it still applies. If you have read it already, pass its revision as base."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn notes_by_hand_reach_the_next_request_and_undo() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let call = |cmd: &'static str, args: Value| {
            let (app, mut args) = (app.clone(), args);
            args["thread"] = json!(run.thread);
            args["run"] = json!(run.id);
            async move { commands::handle(&app, cmd, &args, &uuid()).await }
        };
        let save = |base: &str, note: &str| call("memory.edit", json!({"base":base,"note":note}));
        let input = || -> Result<String> {
            let db = app.db.lock();
            Ok(json!(run.context(&db, &app.root)?.input()?).to_string())
        };
        assert_eq!(save("", "Ship on Friday").await?["revision"], 1);
        assert!(input()?.contains("Ship on Friday"));

        // The model writes while the user still has version 1 open.
        app.transaction(|db| {
            run.context(db, &app.root)?
                .command(json!({"op":"edit","note":"Ship on Monday"}))
        })?;
        let refused = save("Ship on Friday", "Ship on Sunday").await?;
        assert_eq!(refused, json!({"conflict":"Ship on Monday","revision":2}));
        assert!(input()?.contains("Ship on Monday"));
        // Only an edit made by hand can be undone here.
        assert!(call("memory.undo", json!({"base":2})).await.is_err());

        assert_eq!(
            save("Ship on Monday", "Ship on Sunday").await?["revision"],
            3
        );
        // The reply was lost and the interface sends the same text again.
        assert_eq!(
            save("Ship on Monday", "Ship on Sunday").await?["changed"],
            false
        );
        assert!(call("memory.undo", json!({"base":2})).await.is_err());
        assert_eq!(call("memory.undo", json!({"base":3})).await?["revision"], 4);
        assert!(input()?.contains("Ship on Monday"));

        let other = json!({"thread":run.thread,"run":uuid(),"base":"","note":"x"});
        assert!(
            commands::handle(&app, "memory.edit", &other, &uuid())
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_conflict_receipt_cannot_keep_or_rewrite_the_notes() -> Result<()> {
        let (tmp, app, run) = crate::tests::setup().await?;
        app.transaction(|db| finish(db, &run.id, "completed", None))?;
        let edit = |base: &str, note: &str| json!({"thread":run.thread,"run":run.id,"base":base,"note":note});
        let save = edit("", "Private note");
        commands::handle(&app, "memory.edit", &save, &uuid()).await?;
        let stale = edit("", "Old draft");
        let key = uuid();
        let retry = async |app: &App| commands::handle(app, "memory.edit", &stale, &key).await;
        let conflict = retry(&app).await?;
        assert_eq!(conflict["conflict"], "Private note");
        let receipt = |app: &App, id: &str| {
            one(
                &app.db.lock(),
                "SELECT response FROM receipts WHERE id=?",
                [id],
            )
        };
        assert!(receipt(&app, &key)?["conflict"].is_boolean());

        // Upgrade an old receipt without losing its ID or touching a
        // similar response from a different command.
        let other = json!({"conflict":"Unrelated","revision":1,"extra":true});
        app.db.lock().execute(
            "UPDATE receipts SET response=? WHERE id=?",
            params![conflict.to_string(), key],
        )?;
        app.db.lock().execute(
            "INSERT INTO receipts VALUES('other',?,?)",
            params![digest("other"), other.to_string()],
        )?;
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        assert!(receipt(&app, &key)?["conflict"].is_boolean());
        assert_eq!(receipt(&app, "other")?, other);
        assert_eq!(retry(&app).await?, conflict);

        // The original base is current again. A duplicate must remain a
        // read-only conflict and must never reapply the draft.
        commands::handle(&app, "memory.edit", &edit("Private note", ""), &uuid()).await?;
        assert_eq!(retry(&app).await?, json!({"conflict":"","revision":2}));
        let remove = json!({"thread":run.thread});
        commands::handle(&app, "thread.delete", &remove, &uuid()).await?;
        assert!(retry(&app).await.is_err());
        let db = app.db.lock();
        assert_eq!(find(&db, "PRAGMA quick_check", [])?.as_deref(), Some("ok"));
        assert!(find(&db, "SELECT 'bad' FROM pragma_foreign_key_check", [])?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn the_model_cannot_replace_an_edit_it_has_not_read() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let token = CancellationToken::new();
        let memory = |args: Value| {
            let id = uuid();
            let (app, run, token) = (&app, &run, &token);
            async move { tools::execute(app, run, &id, "memory", args, token).await }
        };
        let owner = |cmd: &'static str, mut args: Value| {
            args["thread"] = json!(run.thread);
            args["run"] = json!(run.id);
            let app = &app;
            async move { commands::handle(app, cmd, &args, &uuid()).await }
        };
        let request = |started: i64| -> Result<()> {
            app.db.lock().execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status)
                 VALUES(?,?,1,'model',?,'completed')",
                params![uuid(), run.id, started],
            )?;
            Ok(())
        };
        let note = || -> Result<String> {
            let db = app.db.lock();
            let memory = run.context(&db, &app.root)?;
            Ok(memory
                .note(
                    memory.command(json!({"op":"index"}))?["revision"]
                        .as_i64()
                        .unwrap(),
                )?
                .0)
        };
        let later = |seconds: i64| (now() + seconds) * 1000;

        request(later(0))?;
        memory(json!({"op":"edit","note":"model"})).await?;
        owner("memory.edit", json!({"base":"model","note":"owner"})).await?;
        for args in [
            json!({"op":"edit","note":"late"}),
            json!({"op":"compact","note":"late"}),
            json!({"op":"restore","revision":0}),
            json!({"op":"undo"}),
        ] {
            let error = memory(args.clone()).await.unwrap_err().to_string();
            assert!(error.contains("edited"), "{args}: {error}");
        }
        // A command starts from the new text, but its author has not seen it.
        let write = r#"printf late > "$HELIX_CONTEXT_DIR/memory.md""#;
        let shell = async |command: &str| {
            let args = json!({"op":"bash","command":command});
            tools::execute(&app, &run, &uuid(), "workspace", args, &token).await
        };
        let result = shell(write).await?;
        assert!(s(&result["memory_error"]).contains("edited"), "{result}");
        assert!(shell("true").await?["memory_error"].is_null());
        // Nothing here touches the note.
        memory(json!({"op":"edit","hide":[]})).await?;
        assert_eq!(note()?, "owner");

        // The next request shows the edit.
        request(later(5))?;
        // A background script from before the edit still has not read it.
        let mut script = run.clone();
        script.job = Some(uuid());
        app.db.lock().execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{}','running',?)",
            params![script.job, run.id, now()],
        )?;
        let late = json!({"op":"edit","note":"late"});
        let result = tools::execute(&app, &script, &uuid(), "memory", late, &token).await;
        assert!(result.unwrap_err().to_string().contains("edited"));
        assert_eq!(note()?, "owner");
        shell(r#"grep -q owner "$HELIX_CONTEXT_DIR/memory.md" && printf written > "$HELIX_CONTEXT_DIR/memory.md""#).await?;
        assert_eq!(note()?, "written");
        memory(json!({"op":"edit","note":"informed"})).await?;
        assert_eq!(note()?, "informed");
        Ok(())
    }

    #[tokio::test]
    async fn the_model_cannot_replace_notes_that_the_owner_took_back() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let args = json!({"thread":run.thread,"run":run.id,"base":"","note":"owner"});
        commands::handle(&app, "memory.edit", &args, &uuid()).await?;
        app.db.lock().execute(
            "UPDATE memory_revisions SET changed=changed-10 WHERE operation='user'",
            [],
        )?;
        app.db.lock().execute(
            "INSERT INTO requests(id,run,revision,kind,started_ms,status)
             VALUES(?,?,1,'model',?,'completed')",
            params![uuid(), run.id, (now() - 5) * 1000],
        )?;
        let args = json!({"thread":run.thread,"run":run.id,"base":1});
        commands::handle(&app, "memory.undo", &args, &uuid()).await?;
        let late = json!({"op":"edit","note":"based on the owner's text"});
        let token = CancellationToken::new();
        let result = tools::execute(&app, &run, &uuid(), "memory", late, &token).await;
        assert!(result.unwrap_err().to_string().contains("edited"));
        Ok(())
    }

    #[tokio::test]
    async fn a_job_that_a_background_script_starts_has_not_read_a_later_edit() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let token = CancellationToken::new();
        let request = |started: i64| -> Result<()> {
            app.db.lock().execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status)
                 VALUES(?,?,1,'model',?,'completed')",
                params![uuid(), run.id, started * 1000],
            )?;
            Ok(())
        };
        request(now() - 60)?;
        // One job starts the next directly, the other through a script of its own.
        let late = "return tool('memory',{op:'edit',note:'late'})";
        let nested = format!(
            "return tool('workspace',{{op:'code',background:true,script:{}}})",
            json!(late)
        );
        let deeper = format!(
            "return tool('workspace',{{op:'code',script:{}}})",
            json!(nested)
        );
        for (index, script) in [nested, deeper].into_iter().enumerate() {
            let script = format!(
                "while(!tool('workspace',{{op:'bash',command:'test -e go{index} && echo yes || sleep 0.05'}}).preview?.includes('yes')){{}} {script}"
            );
            let args = json!({"op":"code","background":true,"script":script});
            let job = uuid();
            tools::execute(&app, &run, &job, "workspace", args, &token).await?;
            app.db
                .lock()
                .execute("UPDATE jobs SET started=started-30 WHERE id=?", [&job])?;
            if index == 0 {
                let args = json!({"thread":run.thread,"run":run.id,"base":"","note":"owner"});
                commands::handle(&app, "memory.edit", &args, &uuid()).await?;
                app.db
                    .lock()
                    .execute("UPDATE memory_revisions SET changed=changed-20", [])?;
                request(now() - 10)?;
            }
            std::fs::write(run.cwd.join(format!("go{index}")), "")?;
            let jobs = 2 * (index + 1);
            let results = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let done = rows(
                        &app.db.lock(),
                        "SELECT result FROM jobs WHERE status IN ('completed','failed')",
                        [],
                    )?;
                    if done.len() == jobs {
                        return Ok::<_, anyhow::Error>(json!(done).to_string());
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await??;
            let memory = run.history(&app.db.lock(), &app.root).input()?;
            assert!(json!(memory).to_string().contains("owner"), "{results}");
            let refused = results.matches("has just edited").count();
            assert_eq!(refused, index + 1, "{results}");
        }
        Ok(())
    }
}
