//! Deliberately narrower than IPC. Phone clients read the same history and
//! issue the same durable commands, but cannot edit settings or pass files.
use super::*;

fn keep(value: &mut Value, keys: &[&str]) {
    if let Some(object) = value.as_object_mut() {
        object.retain(|key, _| keys.contains(&key.as_str()));
    }
}

fn keep_rows(data: &mut Value, name: &str, fields: &[&str]) {
    if let Some(rows) = data.get_mut(name).and_then(Value::as_array_mut) {
        for row in rows {
            keep(row, fields);
        }
    }
}

/// Project the current native snapshot onto the phone's display fields.
/// Never include profile credentials, MCP settings, attachment bodies or
/// raw tool arguments. Keep event IDs intact for paging and streaming.
fn display(mut data: Value) -> Value {
    keep(
        &mut data,
        &[
            "cursor",
            "unchanged",
            "thread",
            "events_after",
            "page_events",
            "kept",
            "has_earlier",
            "lists_after",
            "threads_removed",
            "projects_removed",
            "runs_after",
            "projects",
            "threads",
            "runs",
            "events",
            "questions",
            "approvals",
            "followups",
            "provider",
        ],
    );
    if data["unchanged"] == true {
        return data;
    }
    if let Some(provider) = data.get_mut("provider") {
        keep(provider, &["account", "model", "label", "connected"]);
    }
    keep_rows(
        &mut data,
        "projects",
        &[
            "id", "seq", "name", "path", "created", "folders", "copy", "trusted",
        ],
    );
    keep_rows(
        &mut data,
        "threads",
        &[
            "id", "seq", "project", "title", "updated", "status", "last_run", "pinned", "worktree",
        ],
    );
    keep_rows(
        &mut data,
        "runs",
        &[
            "id",
            "thread",
            "parent",
            "root_run",
            "revision",
            "status",
            "stage",
            "started",
            "ended",
            "mode",
            "effort",
            "speed",
            "model",
            "account",
            "wait_for",
            "wait_id",
            "wait_note",
            "wake_at",
            "error",
        ],
    );
    keep_rows(
        &mut data,
        "followups",
        &["id", "run", "text", "status", "delivery"],
    );
    keep_rows(
        &mut data,
        "approvals",
        &[
            "id", "run", "thread", "status", "class", "title", "detail", "scopes", "expires",
        ],
    );
    if let Some(rows) = data.get_mut("questions").and_then(Value::as_array_mut) {
        rows.retain(|q| q["status"] == "open");
        for row in rows {
            keep(row, &["id", "run", "thread", "status", "items"]);
            keep_rows(row, "items", &["id", "title", "options", "recommended"]);
        }
    }
    for field in ["events", "kept"] {
        let Some(rows) = data.get_mut(field).and_then(Value::as_array_mut) else {
            continue;
        };
        for event in rows {
            keep(event, &["id", "run", "at", "kind", "text", "data"]);
            keep(
                &mut event["data"],
                &["title", "status", "question", "phase", "tool", "sent_at"],
            );
        }
    }
    data
}

pub(super) async fn read(app: &App, path: &str, query: &str) -> Result<Value> {
    let mut args = json!({});
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "thread" | "project" | "folder" => args[&*key] = json!(value),
            "run_deltas" => args["run_deltas"] = json!(value == "true"),
            "cursor" | "after_event" | "before" | "lists_after" => {
                args[&*key] = json!(value.parse::<i64>()?)
            }
            _ => bail!("Unknown request parameter."),
        }
    }
    let command = match path {
        "/api/snapshot" => {
            // Missing or removed selection means lists only. Never substitute
            // the most recent chat for the one displayed on the phone.
            args["draft"] = json!(true);
            args["windowed"] = json!(true);
            "snapshot"
        }
        "/api/history" => "history.before",
        "/api/changes" => {
            let thread = required(&args, "thread")?;
            let project = required(&args, "project")?;
            ensure!(
                find(
                    &app.db.lock(),
                    "SELECT id FROM threads WHERE id=? AND project=?",
                    params![thread, project]
                )?
                .is_some(),
                "The project changed. Reopen the chat."
            );
            "project.changes"
        }
        _ => bail!("Unknown request."),
    };
    let data = commands::dispatch(app, command, args, &uuid()).await?;
    Ok(if command == "project.changes" {
        data
    } else {
        display(data)
    })
}

pub(super) async fn action(app: &App, mut request: Value) -> Result<Value> {
    let args = request
        .get_mut("args")
        .map(Value::take)
        .context("Missing request arguments.")?;
    let id = uuid::Uuid::parse_str(required(&request, "id")?)?;
    let cmd = required(&request, "cmd")?;
    // Keep the accepted fields explicit. In particular, do not forward
    // attachment paths, context, instructions, flags or tool parameters.
    let fields: &[&str] = match cmd {
        "chat.start" => &["thread", "project", "account", "model", "text", "mode"],
        "send" => &[
            "thread", "project", "account", "model", "text", "mode", "last_run", "worktree",
        ],
        "followup.queue" => &["thread", "run", "revision", "account", "text"],
        "cancel" => &["thread", "run", "revision", "account"],
        "wake" => &["thread", "run", "revision", "account", "wait_id"],
        "answer" => &["thread", "run", "question", "answers"],
        "approval.decide" => &["thread", "run", "id", "decision"],
        _ => bail!("This action is unavailable on a phone."),
    };
    let optional: &[&str] = match cmd {
        "send" => &["effort", "speed"],
        "followup.queue" => &["wait_id", "delivery"],
        _ => &[],
    };
    ensure!(
        args.as_object()
            .is_some_and(|a| fields.iter().all(|key| a.contains_key(*key))
                && a.keys()
                    .all(|key| fields.contains(&key.as_str()) || optional.contains(&key.as_str()))),
        "Reopen the chat before sending."
    );
    if fields.contains(&"account") {
        required(&args, "account").context("Connect a ChatGPT account in Helix on your Mac.")?;
    }
    if fields.contains(&"text") {
        required(&args, "text")?;
    }
    // Give the remote its own receipt namespace. A lost reply cannot turn
    // into a second send, nor collide with a command from another client.
    commands::dispatch(app, cmd, args, &format!("remote:{id}")).await
}

// A phone can follow an active run on its original account. Starting a new
// turn, including a send racing completion, needs the active profile.
fn check_account(provider: &Value, args: &Value) -> Result<()> {
    ensure!(
        args["account"] == provider["account"] && provider["connected"] == true,
        "The ChatGPT account changed. Check the account on your Mac before sending."
    );
    Ok(())
}

/// Check the observed chat and task in the same transaction as the mutation,
/// after receipt lookup so an already committed send remains replayable.
pub(crate) fn check_target(app: &App, db: &Connection, cmd: &str, args: &Value) -> Result<()> {
    let thread = required(args, "thread")?;
    if matches!(cmd, "chat.start" | "send") {
        let latest = if cmd == "chat.start" {
            None
        } else {
            let latest = find(
                db,
                "SELECT id FROM runs WHERE thread=? AND parent IS NULL ORDER BY rowid DESC LIMIT 1",
                [thread],
            )?;
            ensure!(
                args["last_run"] == json!(latest),
                "The chat changed. Read the latest reply before sending."
            );
            latest
        };
        let profiles = app.profiles.lock();
        let provider = &profiles["provider"];
        check_account(provider, args)?;
        ensure!(
            args["model"].is_string() && (latest.is_some() || args["model"] == provider["model"]),
            "The ChatGPT model changed. Check the model before sending."
        );
        return Ok(());
    }
    let run = required(args, "run")?;
    if cmd == "followup.queue" {
        if find(db, "SELECT status FROM runs WHERE id=?", [run])?.as_deref() == Some("completed") {
            check_account(&app.profiles.lock()["provider"], args)?;
        } else if args.get("wait_id").is_some() {
            waits::checked_wait(db, args)?;
        }
    }
    let matched = match cmd {
        "answer" => find(
            db,
            "SELECT r.thread FROM runs r JOIN questions q ON q.run=r.id WHERE q.id=? AND q.run=?",
            params![required(args, "question")?, run],
        )?,
        _ => find(
            db,
            "SELECT thread FROM runs WHERE id=? AND parent IS NULL AND account=? AND revision=?",
            params![run, required(args, "account")?, args["revision"].as_i64()],
        )?,
    };
    ensure!(
        matched.as_deref() == Some(thread),
        "The task changed. Reopen the chat."
    );
    Ok(())
}
