//! The working notes edited by hand. Each save adds a version, and a save
//! written from notes that have changed since is refused rather than merged.
use crate::*;

pub fn command(app: &App, db: &Connection, cmd: &str, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?;
    let base = args["base"].as_i64().context("Missing notes version.")?;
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
        return memory.undo_note(base);
    }
    let note = args["note"].as_str().context("Write the notes as text.")?;
    memory.write_note(base, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn notes_by_hand_reach_the_next_request_and_undo() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let send = |cmd: &'static str, base: i64, note: &str| {
            let args = json!({"thread":run.thread,"run":run.id,"base":base,"note":note});
            let app = app.clone();
            async move { commands::handle(&app, cmd, &args, &uuid()).await }
        };
        let input = || -> Result<String> {
            let db = app.db.lock();
            Ok(json!(run.context(&db, &app.root)?.input()?).to_string())
        };
        assert_eq!(
            send("memory.edit", 0, "Ship on Friday").await?["revision"],
            1
        );
        assert!(input()?.contains("Ship on Friday"));

        // The model writes while the user still has version 1 open.
        app.transaction(|db| {
            run.context(db, &app.root)?
                .command(json!({"op":"edit","note":"Ship on Monday"}))
        })?;
        let refused = send("memory.edit", 1, "Ship on Sunday").await?;
        assert_eq!(
            (&refused["conflict"], &refused["revision"]),
            (&json!(true), &json!(2))
        );
        assert!(input()?.contains("Ship on Monday"));
        // Only an edit made by hand can be undone here.
        assert!(send("memory.undo", 2, "").await.is_err());

        assert_eq!(
            send("memory.edit", 2, "Ship on Sunday").await?["revision"],
            3
        );
        assert!(send("memory.undo", 2, "").await.is_err());
        assert_eq!(send("memory.undo", 3, "").await?["revision"], 4);
        assert!(input()?.contains("Ship on Monday"));

        let args = json!({"thread":run.thread,"run":uuid(),"base":4,"note":"x"});
        assert!(
            commands::handle(&app, "memory.edit", &args, &uuid())
                .await
                .is_err()
        );
        Ok(())
    }
}
