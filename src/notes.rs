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
}
