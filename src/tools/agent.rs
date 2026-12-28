//! Reserve the parent’s budget and publish a child in its chosen workspace.
use crate::{
    App, CancellationToken, Connection, Context, Result, Run, Value, agents, bail, config, ensure,
    event, json, now, params, required, workspace,
};

fn callsign(text: &str) -> Option<String> {
    let words = text.split_whitespace().take(2).collect::<Vec<_>>();
    let name: String = words.join(" ").chars().take(32).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

fn requested_budget(args: &Value) -> Result<Option<i64>> {
    Ok(match args.get("budget").filter(|v| !v.is_null()) {
        Some(value) => Some(
            value
                .as_i64()
                .filter(|n| *n > 0)
                .context("Use a positive budget")?,
        ),
        None => None,
    })
}

// Check before cloning, then check again in the transaction that
// reserves the budget. Concurrent Code Mode calls can fill the last slot.
fn available(db: &Connection, limit: usize, parent: &Run) -> Result<i64> {
    ensure!(
        limit > 0,
        "Subagents are disabled. Continue the task yourself."
    );
    let active: usize = db.query_row(
        "SELECT count(*) FROM runs WHERE parent=? AND status IN ('ready','running','waiting','paused')",
        [&parent.id],
        |row| row.get(0),
    )?;
    ensure!(
        active < limit,
        "This task has {active} unfinished subagents (limit {limit}). Use wait with {{for:'child'}} or continue independently."
    );
    // Earlier calls of this turn may have reserved or returned requests.
    let current = Run::get(db, &parent.id)?;
    // The lead keeps at least one request to read its children's results.
    let remaining = current.budget - current.turns - 1;
    ensure!(
        remaining > 0,
        "No request budget left to share with an agent"
    );
    Ok(remaining)
}

fn reserve(db: &Connection, parent: &Run, remaining: i64, requested: Option<i64>) -> Result<i64> {
    let budget = requested.map_or((remaining / 2).max(1), |n| n.min(remaining));
    // Reserve the child's share so the lead and all children together
    // never exceed the lead's original budget.
    let reserved = db.execute(
        "UPDATE runs SET budget=budget-?1 WHERE id=?2 AND budget-turns-?1>=1",
        params![budget, parent.id],
    )?;
    ensure!(
        reserved == 1,
        "Not enough request budget left to start an agent"
    );
    Ok(budget)
}

pub(super) async fn spawn_child(
    app: &App,
    parent: &Run,
    id: &str,
    args: &Value,
    progress: Option<String>,
    cancel: &CancellationToken,
) -> Result<Value> {
    let task = required(args, "task")?;
    ensure!(task.len() <= 65536, "Subtask is too large");
    // The tree is one lead and its direct children. A child cannot delegate.
    ensure!(
        parent.parent.is_none(),
        "Subagents cannot start other agents"
    );
    let requested = requested_budget(args)?;
    let files = args["files"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let kind = agents::chosen(app, parent, args).await?;
    let role_budget = kind.as_ref().and_then(|k| k.budget);
    let requested = requested.into_iter().chain(role_budget).min();
    let config = &args["workspace"];
    let requires_fork = kind.as_ref().is_some_and(|k| k.fork);
    let limit = config::load(&app.root)?.max_subagents;
    available(&app.db.lock(), limit, parent)?;
    let publish = {
        let (app, parent, id, cancel) =
            (app.clone(), parent.clone(), id.to_owned(), cancel.clone());
        let (task, files) = (task.to_owned(), files.to_vec());
        let name = args["name"].as_str().and_then(callsign);
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .or(progress);
        move |db: &Connection, mut receipt: Value, limit: usize| {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            parent.check(db)?;
            let remaining = available(db, limit, &parent)?;
            let id = id.as_str();
            // A linked folder selected for one Code Mode invocation is not
            // the child's primary workspace or its snapshot baseline.
            let cwd = receipt["path"]
                .as_str()
                .or_else(|| parent.cwd.to_str().filter(|_| parent.folder.is_none()));
            let fork = receipt["fork"].as_str().or(parent.fork.as_deref());
            let budget = reserve(db, &parent, remaining, requested)?;
            db.execute(
            "INSERT INTO runs(id,thread,parent,root_run,cwd,account,gmail,mode,effort,model,context_window,grants,status,started,budget,instructions,scheduled,fork)
             SELECT ?1,thread,id,root_run,coalesce(?5,cwd),account,gmail,mode,effort,model,context_window,'[]','ready',?2,?3,instructions,scheduled,?6 FROM runs WHERE id=?4",
            params![id, now(), budget, parent.id, cwd, fork],
        )?;
            if let Some(kind) = &kind {
                db.execute(
                    "UPDATE runs SET instructions=?1,effort=coalesce(?2,effort),model=coalesce(?3,model),
                     context_window=CASE WHEN ?3 IS NULL THEN context_window ELSE ?4 END WHERE id=?5",
                    params![kind.instructions(&parent.instructions), kind.effort, kind.model, kind.context_window, id],
                )?;
                receipt["type"] = json!(kind.name);
            }
            let child = Run::get(db, id)?;
            child
                .history(db, &app.root)
                .assignment(&parent.id, &task, &files)?;
            let mut data = json!({"tool":"agent","parent":parent.id,"title":title,
                "fork":child.fork,"type":receipt["type"]});
            if let Some(speed) = kind.as_ref().and_then(|k| k.speed.as_ref()) {
                data["speed"] = json!(speed);
            }
            if let Some(budget) = role_budget {
                data["role_budget"] = json!(budget);
            }
            if let Some(name) = name {
                data["name"] = Value::String(name);
            }
            event(db, id, "activity", &task, data)?;
            receipt["child"] = json!(id);
            receipt["budget"] = json!(budget);
            Ok(receipt)
        }
    };
    let shared = config.is_null() || config == "shared";
    let result = if shared && !requires_fork {
        workspace::baseline(app, parent, cancel).await?;
        let (_publication, settings) = config::snapshot(&app.root);
        let limit = settings?.max_subagents;
        app.transaction(|db| publish(db, json!({"workspace":"shared"}), limit))?
    } else if shared || config == "fork" || config["mode"] == "fork" {
        let mut fork = workspace::agent_fork(app, parent, id, config, cancel, publish).await?;
        fork["workspace"] = json!("fork");
        fork
    } else {
        bail!("Use workspace shared, fork or {{mode:'fork',from?:id}}")
    };
    app.dispatch.notify_one();
    Ok(result)
}

/// A continuation keeps the agent's history, original settings and workspace.
/// Reserve a new share only after the previous one has been refunded.
fn reopen(db: &Connection, parent: &Run, child: &Run, args: &Value, limit: usize) -> Result<i64> {
    let remaining = available(db, limit, parent)?;
    let role_budget: Option<i64> = db.query_row(
        "SELECT json_extract(data,'$.role_budget') FROM events WHERE run=? AND kind='activity'
         AND json_extract(data,'$.tool')='agent' ORDER BY id LIMIT 1",
        [&child.id],
        |row| row.get(0),
    )?;
    let requested = requested_budget(args)?.into_iter().chain(role_budget).min();
    let budget = reserve(db, parent, remaining, requested)?;
    ensure!(
        child.deadline.is_none_or(|end| end > now()),
        "The agent's Persistent deadline expired"
    );
    ensure!(
        db.execute(
            "UPDATE runs SET status='ready',ended=NULL,revision=revision+1,budget=budget+?1
         WHERE id=?2 AND status='completed' AND NOT fork_pending AND revision=?3",
            params![budget, child.id, child.revision],
        )? == 1,
        "Wait for the agent's fork result before continuing it"
    );
    // Leave the stable child:ID channel free for the next result and wait.
    // Never remove an unread result or change the payload of an earlier one.
    db.execute(
        "UPDATE inbox SET source=source||':'||?1 WHERE run=?2 AND source=?3 AND kind='child'",
        params![child.revision, parent.id, format!("child:{}", child.id)],
    )?;
    Ok(budget)
}

pub(super) fn control(app: &App, parent: &Run, id: &str, args: &Value) -> Result<Value> {
    let child_id = required(args, "child")?;
    let op = required(args, "op")?;
    let child = Run::get(&app.db.lock(), child_id)?;
    ensure!(
        child.parent.as_deref() == Some(&parent.id),
        "Choose a direct child of this task"
    );
    let continuing = op == "continue";
    // Hold the shared directory lease through the writer transaction, just as
    // for a job start. A concurrent discard must lose or finish first.
    let _lease = continuing
        .then(|| workspace::Selection::new(app, &child, &json!({})))
        .transpose()?;
    let settings = continuing.then(|| config::snapshot(&app.root));
    let mut cancelled = vec![];
    let result = app.transaction(|db| {
        parent.check_effect(db)?;
        let current = Run::get(db, child_id)?;
        ensure!(
            current.revision == child.revision && current.parent == child.parent,
            "The agent changed. Check jobs again."
        );
        if !continuing {
            ensure!(
                matches!(
                    current.status.as_str(),
                    "running" | "waiting" | "ready" | "paused"
                ),
                "Choose an active agent. Use continue for a completed agent."
            );
        }
        if op == "cancel" {
            crate::commands::cancel_tree(db, child_id, &mut cancelled)?;
            return Ok(json!({"child":child_id,"status":"cancelled"}));
        }
        ensure!(
            matches!(op, "steer" | "continue"),
            "Choose cancel, steer or continue"
        );
        let text = required(args, "text")?;
        ensure!(text.len() <= 65536, "Subtask is too large");
        let mut receipt = json!({"child":child_id,"fork":child.fork,"status":"queued"});
        if let Some((_guard, config)) = settings {
            ensure!(
                current.status == "completed",
                "Only a completed agent can continue. Use steer for an active agent."
            );
            receipt["budget"] = json!(reopen(db, parent, &child, args, config?.max_subagents)?);
        }
        let child = Run::get(db, child_id)?;
        crate::followups::from_lead(db, &child, id, text, continuing)?;
        receipt["revision"] = json!(child.revision);
        Ok(receipt)
    })?;
    for run in cancelled {
        app.cancel_tasks(&run);
    }
    app.followup_changed.notify_waiters();
    app.dispatch.notify_one();
    Ok(result)
}
