//! Persist a turn's calls and commit their results together before advancing the run.
use super::{
    repetition::{self, Repeated, stop_repeating},
    replay::{TurnResults, turn_results},
    timeline::{prepare_command, tool_finished, tool_started},
};
use crate::{
    App, clip, config, context_samples, followups, hooks, media, now, required, s, sources,
    store::{Run, find, finish, one, pending, skip_remaining},
    tools, uuid, waits,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

pub(super) fn enqueue_calls(db: &Connection, r: &Run, turn: &str, output: &[Value]) -> Result<()> {
    for item in output {
        let (name, args) = match s(&item["type"]) {
            "function_call" => {
                ensure!(
                    item["namespace"].is_null() || item["namespace"] == "helix",
                    "Unrecognized tool namespace"
                );
                let name = required(item, "name")?;
                ensure!(
                    !matches!(name, media::READ | media::METADATA),
                    "Expected a native video call"
                );
                (name, required(item, "arguments")?.to_owned())
            }
            kind @ (media::READ | media::METADATA) => {
                ensure!(
                    item["execution"] == "client",
                    "Expected a client video read"
                );
                let mut args = item.clone();
                let fields = args
                    .as_object_mut()
                    .context("Expected a video call object")?;
                for field in ["id", "call_id", "status"] {
                    fields.remove(field);
                }
                (kind, args.to_string())
            }
            _ => continue,
        };
        let call = required(item, "call_id")?;
        db.execute("INSERT INTO calls(id,run,turn,call_id,name,args,revision,status) VALUES(?,?,?,?,?,?,?,'pending')", params![uuid(), r.id, turn, call, name, args, r.revision])?;
    }
    Ok(())
}

// A complete output + all its results is the smallest replayable unit of model history.
// The intent is durable before a tool starts. An uncertain operation is never replayed.
pub(super) async fn execute_turn(
    app: &App,
    r: &Run,
    turn: &str,
    cancel: &CancellationToken,
) -> Result<bool> {
    Ok(execute_with_results(app, r, turn, cancel).await?.0)
}

/// Return only this turn's committed outputs. A client driving the outer loop
/// must not reconstruct them by replaying the entire editable conversation.
pub(super) async fn execute_with_results(
    app: &App,
    r: &Run,
    turn: &str,
    cancel: &CancellationToken,
) -> Result<(bool, Vec<Value>)> {
    let started = std::time::Instant::now();
    let calls = {
        let db = app.db.lock();
        db.prepare_cached(
            "SELECT id,name,args,revision FROM calls WHERE turn=? AND status='pending' ORDER BY rowid",
        )?
        .query_map([turn], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, name, args, revision) in calls {
        if cancel.is_cancelled() {
            return Ok((false, vec![]));
        }
        let (id, name) = (id.as_str(), name.as_str());
        let parsed: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        drop(args);
        let command = if revision == r.revision {
            prepare_command(app, r, &parsed).await?
        } else {
            None
        };
        if cancel.is_cancelled() {
            return Ok((false, vec![]));
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let active = app.transaction(|db| {
            r.check(db)?;
            if revision != r.revision {
                db.execute(
                    "UPDATE calls SET status='skipped',result=? WHERE id=?",
                    params![
                        json!({"error":"Superseded by a user correction"}).to_string(),
                        id
                    ],
                )?;
                return Ok(false);
            }
            // The check and the transition to executing share the writer.
            // A later retraction cannot resurrect part of a deferred batch.
            if followups::pending_safe(db, &r.id)? {
                db.execute(
                    "UPDATE calls SET status='skipped',result=? WHERE turn=? AND status='pending'",
                    params![json!({"deferred":true,"reason":"Deferred because the user sent a new message. Read the user message that follows before deciding whether to run this call."}).to_string(),turn],
                )?;
                return Ok(false);
            }
            db.execute(
                "UPDATE calls SET status='executing',started=? WHERE id=?",
                params![now_ms, id],
            )?;
            tool_started(db, r, &app.root, id, name, &parsed, command)?;
            Ok(true)
        })?;
        if !active {
            if revision == r.revision {
                break;
            }
            continue;
        }
        let tool_start = std::time::Instant::now();
        let details = if name == "help" {
            parsed.clone()
        } else {
            Value::Null
        };
        let mut selected = String::new();
        let mut after = hooks::select_after(app, r, id, name)?;
        let hooked = (!after.is_empty()).then(|| parsed.clone());
        let result = match hooks::before(app, r, id, name, &parsed, cancel).await {
            Err(blocked) => {
                // Nothing ran, so nothing comes after it.
                after.clear();
                Err(blocked)
            }
            Ok(()) => match name {
                media::READ | media::METADATA => media::read(app, r, &parsed, cancel).await,
                _ => {
                    tools::execute_with_preview(
                        app,
                        r,
                        id,
                        name,
                        parsed,
                        cancel,
                        Some(&mut selected),
                    )
                    .await
                }
            },
        };
        let mut data = match result {
            Ok(value) => value,
            Err(e) => {
                json!({"error":clip(&e.to_string(),2048),"operation_id":id})
            }
        };
        app.diagnostics
            .turns
            .tool(turn, tool_start.elapsed(), data.get("error").is_some());
        app.transaction(|db| {
            let status = if data.get("error").is_some() {
                "error"
            } else {
                "done"
            };
            // The service stopped this call. The rest may depend on it.
            if app.shutdown.is_cancelled() {
                skip_remaining(db, turn)?;
            }
            let elapsed = (chrono::Utc::now().timestamp_millis() - now_ms).max(0);
            tool_finished(
                db,
                r,
                id,
                (name, &details),
                &data,
                elapsed,
                cancel.is_cancelled(),
            )?;
            // Only the model sees the selection. Persist it once for every replay.
            if status == "done" && !selected.is_empty() {
                sources::select_preview(&mut data, selected);
            }
            db.execute(
                "UPDATE calls SET status=?,result=? WHERE id=?",
                params![status, data.to_string(), id],
            )?;
            hooks::queue_after(db, r, id, &after)
        })?;
        if let Some(args) = hooked {
            hooks::after(app, r, id, (name, &args, &data), &after, cancel).await;
        }
    }
    if cancel.is_cancelled() {
        return Ok((false, vec![]));
    }
    // This run has a single driver. After its last tool has settled, only
    // cancellation or a revision change can invalidate the completed pair.
    let (slot, output, turn_data) = {
        let db = app.db.lock();
        r.check(&db)?;
        let output = one(&db, "SELECT output FROM turns WHERE id=?", [turn])?;
        (
            r.history(&db, &app.root)
                .reserve_file()?
                .on_discard(crate::store::discard_copy),
            output,
            turn_results(&db, turn)?,
        )
    };
    let service = app.clone();
    let run = r.clone();
    let turn_id = turn.to_owned();
    let (prepared, output, turn_data, meter) = tokio::task::spawn_blocking(move || -> Result<_> {
        let meter = if turn_data.results.is_empty() {
            None
        } else {
            let settings = config::load(&service.root);
            context_samples::meter(
                &service.db.lock(),
                &run,
                &turn_id,
                &turn_data.results,
                &settings,
            )?
        };
        let file = slot.prepare_exchange_with_meter(
            output.as_array().context("Invalid output")?,
            &turn_data.results,
            meter.as_deref(),
        )?;
        Ok((file, output, turn_data, meter))
    })
    .await??;
    let changes = if r.parent.is_none() && turn_data.results.is_empty() {
        match crate::workspace::changes::prepare(app, r, cancel).await {
            Ok(changes) => changes,
            Err(error) => {
                // A review failure must not turn an already delivered answer
                // into a failed task or force a replay of its side effects.
                app.diagnostics.error("workspace.changes", &error);
                None
            }
        }
    } else {
        None
    };
    let TurnResults {
        results,
        observed,
        wait_note,
    } = turn_data;
    let proceed = app.transaction(|db| {
        r.check(db)?;
        let output = output.as_array().context("Invalid output")?;
        ensure!(db.execute("DELETE FROM turns WHERE id=? AND run=?",params![turn,r.id])? == 1,"Turn changed");
        r.history(db, &app.root).commit_exchange_with_meter(turn,output,&results,Some(prepared),meter.as_deref())?;
        // The versioned archive now owns the payload. Keep only call identity and outcome.
        db.execute("UPDATE calls SET result=NULL,args='{}' WHERE turn=?", [turn])?;
        let waiting = find(db, "SELECT wait_for FROM runs WHERE id=? AND wait_for IS NOT NULL", [&r.id])?.is_some();
        if pending(db, &r.id)? {
            // New input can change what the same call means.
            repetition::reset(db,&r.id)?;
            return Ok(true);
        }
        if !waiting && !results.is_empty() {
            let polling = started.elapsed() >= Duration::from_secs(5)
                // Input that was only posted has the same receipt whatever it did.
                || observed.iter().any(|call| call.posted)
                || waits::outstanding(db, r, "any")?;
            return match repetition::observe(db,r,&observed, polling)? {
                Repeated::No => Ok(true),
                Repeated::Note(count) => {
                    r.history(db, &app.root).signal(&format!("repeated:{turn}"), &json!({
                        "event":"repeated_calls", "count":count,
                        "note":"The last turns made the same calls and got the same results. Try a different approach. Use wait for running work. If something blocks the task, tell the user what it is."
                    }))?;
                    Ok(true)
                }
                Repeated::Stop(count) => {
                    stop_repeating(db, r, &app.root, turn, count)?;
                    Ok(false)
                }
            };
        }
        repetition::reset(db,&r.id)?;
        // Code Mode can call more tools and needs a live run. Only a shell
        // command can continue independently after an interactive answer.
        let implicit_wait = if r.can_leave_shell_running() && answered(output) {
            waits::outstanding(db, r, "child")? || waits::outstanding(db, r, "answer")?
                || db.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE run=? AND revision=?
                    AND status IN ('queued','running') AND json_extract(args,'$.op') IS NOT 'bash')",
                    params![r.id, r.revision], |row| row.get::<_,bool>(0))?
        } else {
            waits::outstanding(db, r, "any")?
        };
        if waiting || implicit_wait {
            // Providers can omit the message phase or mark a pre-wait update
            // as final. Keep the original output in replay, but present this
            // turn's messages as progress when the run actually goes to sleep.
            db.execute(
                "UPDATE events SET kind='commentary', data=json_set(data,'$.phase','commentary')
                 WHERE run=? AND source LIKE ? AND kind='assistant'",
                params![r.id, format!("{turn}:%")],
            )?;
            waits::enter(db, &r.id, wait_note.as_deref())?;
        } else if !answered(output) && request_answer(db, r, &app.root)? {
            return Ok(true);
        } else {
            if followups::release(db, &r.id)? {
                return Ok(true);
            }
            if let Some(changes) = changes {
                changes.commit(db, &r.id)?;
            }
            finish(db, &r.id, "completed", None)?;
        }
        Ok(false)
    })?;
    Ok((proceed, results))
}

/// Text outside commentary or a refusal ends a task. A message without an
/// explicit phase counts as an answer.
fn answered(output: &[Value]) -> bool {
    output
        .iter()
        .filter(|item| item["type"] == "message")
        .any(|item| {
            item["content"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|part| {
                    part["type"] == "refusal"
                        || item["phase"] != "commentary" && !s(&part["text"]).trim().is_empty()
                })
        })
}

/// Ask for a missing final answer once per task revision. Returns false when
/// it was already requested or no further request is possible.
fn request_answer(db: &Connection, r: &Run, root: &Path) -> Result<bool> {
    let key = format!("no-answer:{}", r.revision);
    if r.turns >= r.budget
        || r.deadline.is_some_and(|t| t <= now())
        || find(
            db,
            "SELECT id FROM memory_blocks WHERE run=? AND event_key=?",
            params![r.id, key],
        )?
        .is_some()
    {
        return Ok(false);
    }
    r.history(db, root).signal(&key, &json!({
        "event":"missing_answer",
        "note":"The last response ended without a final answer or a tool call. Continue if work remains. Otherwise give the final answer now."
    }))?;
    Ok(true)
}
