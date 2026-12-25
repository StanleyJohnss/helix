//! The working notes edited by hand. Each save adds a version, and a save
//! written from notes that have changed since is refused rather than merged.
use crate::*;

pub fn command(app: &App, db: &Connection, cmd: &str, args: &Value) -> Result<Value> {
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
    let run = Run::get(db, id)?;
    let memory = run.context(db, &app.root)?;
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
    let read: Option<i64> = db.query_row(
        "SELECT max(started_ms)/1000 FROM requests WHERE run=?1 AND kind='model'
         AND started_ms/1000<=coalesce((SELECT started FROM jobs WHERE id=?2),started_ms/1000)",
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
}
