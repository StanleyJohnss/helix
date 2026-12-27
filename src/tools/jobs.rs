//! Workspace execution, background job control and delivery of results.
use super::code;
use crate::{
    App, CancellationToken, Result, Run, Value, clip, ensure, event, json, notes, notify, now, one,
    params, policy::Authorized, rows, runtime, s, scratch, sources, workspace,
};
use std::{fs, time::Instant};

pub(super) async fn execute(app: &App, r: &Run, a: &Value) -> Result<Value> {
    let job = a["job"].as_str();
    let control = !a["signal"].is_null() || a["eof"] == true || !s(&a["stdin"]).is_empty();
    if let Some(job) = job.filter(|_| control) {
        return control_job(app, &r.id, job, a).await;
    }
    let db = app.db.lock();
    if let Some(job) = job {
        return Ok(
            json!({"jobs":[one(&db,"SELECT json_object('id',id,'fork',fork,'status',status,'result',json(result)) FROM jobs WHERE run=? AND id=?",[r.id.as_str(),job])?]}),
        );
    }
    // Other calls of this turn may have changed the budget.
    let r = Run::get(&db, &r.id)?;
    let jobs = rows(
        &db,
        "SELECT json_object('id',id,'fork',fork,'status',status,'result',json(result)) FROM jobs WHERE run=? ORDER BY rowid DESC LIMIT 30",
        [&r.id],
    )?;
    Ok(json!({
        "jobs":jobs.iter().map(job_summary).collect::<Vec<_>>(),
        "agents":rows(&db,"SELECT json_object('id',id,'fork',fork,'status',status,'turns',turns,'budget',budget) FROM runs WHERE parent=?",[&r.id])?,
        "open_questions":rows(&db,"SELECT json_quote(id) FROM questions WHERE run=? AND status='open'",[&r.id])?,
        "turns_left":r.budget-r.turns,"deadline":r.deadline,"now":now()
    }))
}

/// Enough to decide what to do next. The full result was already delivered
/// once and stays available by job ID.
fn job_summary(job: &Value) -> Value {
    const FAILURE: usize = 300;
    let result = &job["result"];
    let mut summary = json!({"id":job["id"],"status":job["status"]});
    if job["fork"].is_string() {
        summary["fork"] = job["fork"].clone();
    }
    for key in ["exit_code", "stop_reason", "source_id"] {
        if !result[key].is_null() {
            summary[key] = result[key].clone();
        }
    }
    if matches!(s(&job["status"]), "failed" | "interrupted") {
        let failure =
            if let Some(error) = result["error"].as_str().or(result["diagnostics"].as_str()) {
                clip(error, FAILURE)
            } else {
                let output = s(&result["preview"]).trim_end();
                output[output.ceil_char_boundary(output.len().saturating_sub(FAILURE))..].to_owned()
            };
        summary["failure"] = json!(failure);
    }
    summary
}

pub async fn control_job(app: &App, run: &str, job: &str, args: &Value) -> Result<Value> {
    ensure!(
        app.jobs.lock().contains_key(&format!("{run}:{job}")),
        "Job is no longer running."
    );
    app.worker.control(job, args.clone()).await
}

pub(super) fn start_job(
    app: &App,
    selection: workspace::Selection,
    id: &str,
    auth: Authorized,
) -> Result<Value> {
    let r = &selection.run;
    app.transaction(|db| {
        r.check(db)?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started,fork) VALUES(?,?,?,?,'queued',?,?)",
            params![id, r.id, r.revision, auth.args().to_string(), now(), r.fork],
        )?;
        event(
            db,
            &r.id,
            "job",
            "Background job queued",
            json!({"job":id,"tool":auth.args()["op"],"status":"running","fork":r.fork}),
        )?;
        Ok(())
    })?;
    let receipt = json!({"job":id,"status":"queued","fork":r.fork});
    spawn_job(app, selection, id, auth);
    Ok(receipt)
}

fn spawn_job(app: &App, selection: workspace::Selection, id: &str, auth: Authorized) {
    let r = &selection.run;
    let token = app.shutdown.child_token();
    let key = format!("{}:{id}", r.id);
    app.jobs.lock().insert(key.clone(), token.clone());
    let (app, job) = (app.clone(), id.to_owned());
    tokio::spawn(async move {
        let run = &selection.run;
        let start = Instant::now();
        let mut selected = String::new();
        let mut data = work(&app, run, &job, auth, &token, true, Some(&mut selected))
            .await
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        data["job"] = json!(job);
        data["fork"] = json!(run.fork);
        data["duration_ms"] = json!(start.elapsed().as_millis());
        // The outcome is what was true when the work ended, not when a full
        // disk finally let it be stored.
        let (stopping, stopped) = (app.shutdown.is_cancelled(), token.is_cancelled());
        let done = runtime::settle(&app, |db| {
            let mut data = data.clone();
            let state = Run::get(db, &run.id)?;
            // A service stop interrupts a job, but its owner still needs that event on restart.
            let interrupted = stopping && state.status != "cancelled";
            let status = if interrupted {
                data["error"] =
                    json!("Interrupted by service shutdown. Inspect results before retrying.");
                "interrupted"
            } else if stopped || state.revision != run.revision || state.status == "cancelled" {
                "cancelled"
            } else if data["ok"] == true {
                "completed"
            } else {
                "failed"
            };
            data["status"] = json!(match status {
                "completed" => "success",
                "cancelled" => "cancelled",
                _ => "failed",
            });
            // Keep one preview in the inbox. The timeline calls the same field output.
            let mut timeline = data.clone();
            if let Some(preview) = timeline
                .as_object_mut()
                .and_then(|object| object.remove("preview"))
            {
                timeline["output"] = preview;
            }
            db.execute(
                "UPDATE jobs SET result=?,status=?,args='{}' WHERE id=?",
                params![data.to_string(), status, job],
            )?;
            event(
                db,
                &run.id,
                "job",
                &format!("Background job {status}"),
                timeline,
            )?;
            if run.revision == state.revision
                && matches!(
                    state.status.as_str(),
                    "running" | "waiting" | "paused" | "ready"
                )
                && (!stopped || interrupted)
            {
                if status == "completed" && !selected.is_empty() {
                    sources::select_preview(&mut data, selected.clone());
                }
                notify(db, &run.id, &format!("job:{job}"), "job", &data)?;
            }
            Ok(())
        })
        .await;
        if done.is_err() {
            eprintln!("Unable to record a background result");
        }
        drop(selection);
        app.jobs.lock().remove(&key);
        app.updates.recheck_deferred();
        app.dispatch.notify_one();
    });
}

pub(super) async fn work(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
    background: bool,
    mut selected: Option<&mut String>,
) -> Result<Value> {
    let args = auth.into_args();
    // Nested callbacks return their text directly to the calling script.
    // Only model-facing jobs have a separate preview selection.
    let mut job = code::Job::start(
        app,
        r,
        id,
        background,
        args["op"] == "code",
        selected.is_some(),
        cancel,
    )
    .await?;
    let notes = app.transaction(|db| {
        if background {
            let state = Run::get(db, &r.id)?;
            ensure!(
                state.revision == r.revision
                    && (matches!(state.status.as_str(), "running" | "waiting" | "ready")
                        || (state.status == "completed" && state.can_leave_shell_running() && args["op"] == "bash")),
                "Job is no longer current"
            );
            ensure!(db.execute(
                "UPDATE jobs SET status='running' WHERE id=? AND run=? AND revision=? AND status='queued'",
                params![id, r.id, r.revision],
            )? == 1, "Job is no longer queued");
        } else {
            r.check(db)?;
        }
        if !background && r.job.is_none() && matches!(args["op"].as_str(), Some("bash" | "code")) {
            Ok(Some(r.context(db, &app.root)?.plan_checkout()?))
        } else {
            Ok(None)
        }
    })?;
    let (notes, worker) = {
        let (app, run) = (app.clone(), r.id.clone());
        let scratch = helix_worker::needs_scratch(&args);
        tokio::task::spawn_blocking(move || -> Result<_> {
            let notes = notes.map(helix_memory::CheckoutPlan::create).transpose()?;
            let mut worker = app.worker.clone();
            if let Some(checkout) = &notes {
                worker = worker.with_context_dir(checkout.path())?;
            }
            if scratch {
                worker = scratch::worker(&app, &run, &worker)?;
            }
            Ok((notes, worker))
        })
        .await??
    };
    let spool = app.root.join("spool");
    fs::create_dir_all(&spool)?;
    let path = spool.join(id);
    let op = s(&args["op"]).to_owned();
    let reads = crate::context_samples::reads::Command::inspect(r, &args);
    // Keep only a short search key when handing ownership of the call to the worker.
    let command = selected
        .as_ref()
        .and_then(|_| sources::preview_command(&args));
    if matches!(op.as_str(), "bash" | "patch" | "fetch") {
        job.observe(cancel).await?;
    }
    let result = worker
        .execute_with_tools(id, &r.cwd, &path, args, cancel.clone(), Some(&mut job))
        .await;
    let mut data = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
    job.finish(&mut data, cancel).await;
    if r.fork.is_some() {
        data["fork"] = json!(r.fork);
    }
    let image = op == "image" && data["ok"] == true;
    let output = if path.is_file() {
        Some(
            sources::spool(
                app,
                r,
                &path,
                image,
                &mut data,
                command.zip(selected.as_deref_mut()),
            )
            .await?,
        )
    } else {
        None
    };
    let edits = if let Some(notes) = notes {
        let edit = tokio::task::spawn_blocking(move || notes.finish()).await?;
        Some(
            async {
                let edit = edit?;
                let excerpts = helix_memory::Excerpts::default();
                if edit.needs_excerpts() {
                    let db = app.db.lock();
                    r.check(&db)?;
                    r.context(&db, &app.root)?
                        .with_excerpts(&excerpts)
                        .prepare_checkout_excerpts(&edit)?;
                }
                Ok::<_, anyhow::Error>((edit, sources::read_excerpts(excerpts, cancel).await?))
            }
            .await,
        )
    } else {
        None
    };
    let saved = app.transaction(|db| {
        let state = Run::get(db, &r.id)?;
        let history = state.context(db, &app.root)?;
        if let Some(file) = output {
            let label = if image { "Image" } else { &op };
            data["source_id"] = json!(file.finish(&history, id, label, !image && !r.scheduled)?);
        }
        if matches!(op.as_str(), "bash" | "code") {
            reads.record(
                db,
                app,
                r,
                id,
                &data,
                selected.is_some_and(|text| !text.is_empty()),
            )?;
        }
        if let Some(edits) = edits
            && !cancel.is_cancelled()
            && state.revision == r.revision
        {
            match edits.and_then(|(edit, excerpts)| {
                if edit.edits_note() {
                    notes::seen(app, db, r)?;
                }
                history.with_excerpts(&excerpts).apply_checkout(edit)
            }) {
                Ok(change) => {
                    if change["changed"] == true {
                        data["memory"] = change;
                    }
                }
                Err(e) => data["memory_error"] = json!(e.to_string()),
            }
        }
        Ok(data)
    });
    if saved.is_ok() {
        let _ = fs::remove_file(path);
    }
    saved
}
