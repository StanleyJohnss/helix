use crate::*;
use helix_memory::PreparedFile;
use rusqlite::OptionalExtension;

pub async fn dispatch(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    loop {
        if app.shutdown.is_cancelled() {
            break;
        }
        if let Err(e) = claim(&app) {
            app.diagnostics.error("run.claim", &e);
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = app.dispatch.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(30)) => {},
        }
    }
}

const MAX_RUNNING: usize = 8;

/// Store the end of finished work. A full disk or another storage error can
/// pass, and without this row nothing would pick the work up again before a
/// restart. Other errors repeat every time, so they are returned.
pub async fn settle<T>(
    app: &Service,
    mut change: impl FnMut(&Connection) -> Result<T>,
) -> Result<T> {
    let mut delay = Duration::from_millis(100);
    loop {
        match app.transaction(&mut change) {
            Err(error) if storage_failure(&error) && !app.shutdown.is_cancelled() => {
                app.diagnostics.error("run.settle", &error);
                #[cfg(test)]
                app.retrying_storage.notify_one();
                tokio::select! {
                    _ = app.shutdown.cancelled() => {},
                    _ = tokio::time::sleep(delay) => {},
                }
                delay = (delay * 2).min(Duration::from_secs(30));
            }
            result => return result,
        }
    }
}

fn storage_failure(error: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::*;
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<rusqlite::Error>()?.sqlite_error_code())
        .any(|code| {
            matches!(
                code,
                DiskFull
                    | SystemIoFailure
                    | DatabaseBusy
                    | DatabaseLocked
                    | ReadOnly
                    | CannotOpen
                    | OutOfMemory
            )
        })
}

fn claim(app: &App) -> Result<()> {
    let ready = app.transaction(|db| {
        let mut selected = vec![];
        if app.updates.draining() {
            return Ok(selected);
        }
        // At most 8 runs are active at once, however many are ready.
        let running: usize = db
            .prepare_cached("SELECT count(*) FROM runs WHERE status='running'")?
            .query_row([], |row| row.get(0))?;
        let available = MAX_RUNNING.saturating_sub(running);
        if available == 0 {
            return Ok(selected);
        }
        {
            // An interrupt may still be unwinding. Fetch enough rows to skip
            // every active run without materializing the entire ready backlog.
            let active = app.active.lock();
            let mut query = db.prepare_cached(
                "SELECT id,fork_pending FROM (
                    SELECT id,0 AS fork_pending,started,rowid AS seq FROM runs WHERE status='ready'
                    UNION ALL
                    SELECT id,1,started,rowid FROM runs WHERE fork_pending
                ) ORDER BY started,seq LIMIT ?",
            )?;
            let jobs = app.jobs.lock();
            let mut ready = query.query([available + active.len() + jobs.len()])?;
            while let Some(row) = ready.next()? {
                let id = row.get_ref(0)?.as_str()?;
                let publishing: bool = row.get(1)?;
                if active.contains_key(id) {
                    continue;
                }
                // A terminal agent can still be reaping its last process.
                if publishing {
                    let prefix = format!("{id}:");
                    if jobs.keys().any(|key| key.starts_with(&prefix)) {
                        continue;
                    }
                }
                selected.push((id.to_owned(), publishing));
                if selected.len() == available {
                    break;
                }
            }
        }
        for (id, publishing) in &selected {
            if *publishing {
                continue;
            }
            db.execute("UPDATE runs SET status='running' WHERE id=?", [id])?;
        }
        Ok(selected)
    })?;
    for (id, publishing) in ready {
        let token = app.shutdown.child_token();
        app.active.lock().insert(id.clone(), token.clone());
        let app = app.clone();
        tokio::spawn(async move {
            let result = if publishing {
                workspace::publish(&app, &id).await
            } else {
                drive(&app, &id, &token).await
            };
            if let Err(error) = result
                && !token.is_cancelled()
            {
                app.diagnostics.error("run.failed", &error);
                let message = clip(&error.to_string(), 2048);
                let _ = settle(&app, |db| {
                    let run = Run::get(db, &id)?;
                    if run.status == "running" {
                        finish(db, &id, "failed", Some(&message))?;
                        // Stop the failed owner's workers as well, before a
                        // late receipt can race the cancellation transaction.
                        let mut cancel = vec![id.clone()];
                        commands::cancel_tree(db, &id, &mut cancel)?;
                        for owner in cancel {
                            app.cancel_tasks(&owner);
                        }
                    }
                    Ok(())
                })
                .await;
            }
            let terminal = {
                let db = app.db.lock();
                db.query_row(
                    "SELECT status, parent, account FROM runs WHERE id=?",
                    [&id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .ok()
            };
            if let Some((status, parent, account)) = terminal
                && matches!(status.as_str(), "failed" | "completed" | "cancelled")
            {
                // A completed lead run can leave long-lived background jobs
                // (such as `caffeinate` or a dev server) running and stoppable.
                if status == "completed" && parent.is_none() {
                    app.release_run(&id);
                } else {
                    app.cancel_tasks(&id);
                }
                if let Some(provider) = &app.provider
                    && !account.is_empty()
                {
                    provider.finish_run(&account, &id);
                }
            }
            // Keep deletion from removing the run before its sessions are released.
            app.active.lock().remove(&id);
            app.dispatch.notify_one();
            app.schedule.notify_one();
        });
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn receive(app: &Service, db: &Connection, r: &Run) -> Result<()> {
    let mut intake = uploads::Intake::default();
    while !receive_ready(app, db, r, &mut intake)? {
        intake = intake.read(&app.root, &CancellationToken::new())?;
    }
    Ok(())
}

/// Returning false requests an attachment read before any inbox mutation.
pub(super) fn receive_ready(
    app: &Service,
    db: &Connection,
    r: &Run,
    intake: &mut uploads::Intake,
) -> Result<bool> {
    let history = r.history(db, &app.root);
    let wake = pending_signal(db, &r.id)?;
    followups::release_on_wake(db, &r.id)?;
    let incoming = rows(
        db,
        "SELECT json_object('id',seq,'kind',kind,'source',source,'data',json(payload)) FROM inbox WHERE run=? AND consumed=0
         AND (kind!='followup' OR json_extract(payload,'$.delivery') IS NOT 'after_turn')
         ORDER BY CASE WHEN kind='followup' AND json_extract(payload,'$.status')='accepted' THEN 0 ELSE 1 END,seq",
        [&r.id],
    )?;
    if incoming
        .iter()
        .any(|row| matches!(s(&row["kind"]), "steer" | "followup"))
        && !intake.ready(db, &r.id)?
    {
        return Ok(false);
    }
    for row in incoming {
        let key = format!("signal:{}", s(&row["source"]));
        match s(&row["kind"]) {
            "followup" => {
                followups::include(app, db, r, &row, intake)?;
                continue;
            }
            "answer" | "approval" => {
                history.user(&key, &format!("Answer to Ask: {}", row["data"]))?;
            }
            "steer" => {
                let data = &row["data"];
                let selected = data["context"].as_array().map(Vec::as_slice);
                uploads::include(
                    intake,
                    app,
                    db,
                    r,
                    s(&row["source"]),
                    s(&data["text"]),
                    selected.unwrap_or_default(),
                )?;
            }
            _ => {
                history.signal(&key, &row)?;
            }
        }
        db.execute(
            "UPDATE inbox SET consumed=1 WHERE seq=?",
            [row["id"].as_i64()],
        )?;
    }
    if let Some(signal) = wake {
        waits::resume(db, r, &app.root, &signal)?;
    }
    db.execute(
        "UPDATE runs SET wait_for=NULL,wake_at=NULL WHERE id=? AND (wait_for IS NOT NULL OR wake_at IS NOT NULL)",
        [&r.id],
    )?;
    Ok(true)
}

/// Consecutive turns that made the same calls and got the same results. Kept
/// in memory only: a wait, a pause or a restart starts over.
#[derive(Default)]
struct Repeats {
    last: Vec<[u8; 32]>,
    count: u32,
    noted: bool,
    polling: bool,
}

enum Repeated {
    No,
    Note,
    Stop,
}

impl Repeats {
    fn observe(&mut self, calls: &[Observation], polling: bool) -> Repeated {
        let key: Vec<_> = calls.iter().map(|call| call.digest).collect();
        if key != self.last {
            *self = Self {
                last: key,
                ..Self::default()
            };
        }
        self.count += 1;
        // Checking work that is still running, or a slow command that waits
        // for something, may legitimately repeat for longer.
        // One such turn keeps the higher limits for the whole series.
        self.polling |= polling;
        let (note, stop) = if self.polling { (10, 60) } else { (3, 8) };
        if !self.noted {
            self.noted = self.count >= note;
            if self.noted {
                return Repeated::Note;
            }
        } else if self.count >= stop {
            return Repeated::Stop;
        }
        Repeated::No
    }
}

/// Keep the normalized call identity for the loop check without retaining
/// tool payloads (including images) a second time for the whole turn.
#[derive(Debug, PartialEq)]
struct Observation {
    digest: [u8; 32],
    posted: bool,
    step: &'static str,
}

fn observation(name: &str, args: &str, result: &Value) -> Result<Observation> {
    let mut args: Value = serde_json::from_str(args).unwrap_or_else(|_| Value::String(args.into()));
    if let Some(fields) = args.as_object_mut() {
        fields.remove("status");
    }
    let mut hash = Sha256::new();
    if let Some(fields) = result.as_object() {
        let mut stable = fields
            .iter()
            .map(|(key, value)| (key.as_str(), value))
            .collect::<std::collections::BTreeMap<_, _>>();
        for key in [
            "operation_id",
            "source_id",
            "duration_ms",
            "now",
            "turns_left",
        ] {
            stable.remove(key);
        }
        serde_json::to_writer(&mut hash, &(name, &args, stable))?;
    } else {
        serde_json::to_writer(&mut hash, &(name, &args, result))?;
    }
    Ok(Observation {
        digest: hash.finalize().into(),
        posted: result["posted"] == true,
        step: tools::title(name, &args),
    })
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

/// A run survives a lost connection. Its agents and commands keep working
/// while it tries again, less and less often.
#[derive(Default)]
struct Outage {
    failures: u32,
    midway: u32,
    since: Option<std::time::Instant>,
    next: Option<std::time::Instant>,
}

impl Outage {
    const LONGEST: Duration = Duration::from_secs(12 * 3600);

    /// Schedules another attempt, or returns false when the run should fail.
    /// Time asleep does not count. A response that stops partway uses plan
    /// limits, so only a few of those in a row are repeated.
    fn record(&mut self, kind: helix_provider::Interruption, fixture: bool) -> bool {
        let now = std::time::Instant::now();
        if kind == helix_provider::Interruption::Midway {
            self.midway += 1;
        }
        self.failures += 1;
        let since = *self.since.get_or_insert(now);
        if self.midway > 4 || now.duration_since(since) > Self::LONGEST {
            return false;
        }
        let seconds = [5, 15, 30, 60, 120, 300][(self.failures as usize - 1).min(5)];
        let delay = if fixture {
            Duration::from_millis(20)
        } else {
            Duration::from_secs(seconds)
        };
        self.next = Some(now + delay);
        true
    }
}

async fn drive(app: &App, id: &str, cancel: &CancellationToken) -> Result<()> {
    uploads::prepare_legacy(app, id, cancel).await?;
    let mut repeats = Repeats::default();
    let mut outage = Outage::default();
    let mut prepared = false;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let r = Run::get(&app.db.lock(), id)?;
        if r.status != "running" {
            return Ok(());
        }
        if app.updates.draining() {
            // No in-flight call here. A queued turn retains its original call IDs across the swap.
            app.transaction(|db| {
                db.execute(
                    "UPDATE runs SET status='ready' WHERE id=? AND status='running'",
                    [id],
                )?;
                Ok(())
            })?;
            return Ok(());
        }
        let turn = find(&app.db.lock(), "SELECT id FROM turns WHERE run=?", [id])?;
        if let Some(turn) = turn {
            if !execute_turn(app, &r, &turn, &mut repeats, cancel).await? {
                return Ok(());
            }
            continue;
        }
        if r.deadline.is_some_and(|t| t <= now()) {
            bail!(
                "The native Persistent deadline has expired. Start a new run with your preferred mode."
            );
        }
        // Short steps keep Stop, Pause, messages and updates responsive.
        if let Some(left) = outage
            .next
            .and_then(|at| at.checked_duration_since(std::time::Instant::now()))
        {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(left.min(Duration::from_secs(2))) => {}
            }
            continue;
        }
        ensure!(
            r.turns < r.budget,
            "The run reached its request budget. Review the activity before continuing."
        );
        if r.turns == 0 && !std::mem::replace(&mut prepared, true) {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                result = guidance::capture_nested(app, &r) => result?,
            }
            continue;
        }
        let turn = uuid();
        let response = inference::respond(app, &r, &turn, None, cancel).await;
        if outage.failures > 0 {
            app.diagnostics.turns.retried_after_outage(&turn);
        }
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                if let Some(kind) = helix_provider::rejected_media(&error)
                    && sources::edit(app, &r, cancel, |db, memory| {
                        let input = memory.replay_items()?;
                        media::Attachments::from_input(&input).refused(db, &r, memory, &turn, kind)
                    })
                    .await?
                {
                    continue;
                }
                if fit::make_room(app, &r, &turn, &error)? {
                    continue;
                }
                if helix_provider::rejected_working_note(&error)
                    && app.transaction(|db| fit::recover_note(app, db, &r, &turn))?
                {
                    continue;
                }
                let Some(kind) = helix_provider::interruption(&error) else {
                    return Err(error);
                };
                let first = outage.failures == 0;
                if !outage.record(kind, app.fixture) {
                    return Err(error);
                }
                if first {
                    let detail = clip(&error.to_string(), 2048);
                    app.transaction(|db| {
                        event(
                            db,
                            id,
                            "status",
                            if kind == helix_provider::Interruption::Midway {
                                "ChatGPT stopped partway. Helix tries again."
                            } else {
                                "Connection to ChatGPT lost. Helix keeps trying."
                            },
                            json!({"phase":"offline","error":detail}),
                        )
                    })?;
                }
                continue;
            }
        };
        if cancel.is_cancelled() {
            return Ok(());
        }
        if outage.failures > 0 {
            outage = Outage::default();
            app.transaction(|db| {
                event(
                    db,
                    id,
                    "status",
                    "Connection to ChatGPT restored",
                    json!({"phase":"online"}),
                )
            })?;
        }
        let answer = prepare_answer(app, &r, &turn, &response).await?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        app.transaction(|db| {
            let state = Run::get(db, &r.id)?;
            // The owner may have paused, or paused and resumed, meanwhile.
            if state.revision != r.revision
                || !matches!(state.status.as_str(), "running" | "paused" | "ready")
            {
                return Ok(());
            }
            let output = response["output"]
                .as_array()
                .context("Provider response has no output")?;
            ensure!(
                output.len() <= 1024 && !output.is_empty(),
                "No usable output from ChatGPT"
            );
            inference::record(db, &r, &turn, &response, false)?;
            if let Some((key, file)) = answer {
                file.finish(&r.history(db, &app.root), &key, "answer", false)?;
            }
            db.execute(
                "INSERT INTO turns VALUES(?,?,?,?)",
                params![turn, id, r.revision, response["output"].to_string()],
            )?;
            db.execute("UPDATE runs SET turns=turns+1 WHERE id=?", [id])?;
            enqueue_calls(db, &r, &turn, output)?;
            Ok(())
        })?;
        titles::after_response(app, &r, &response);
    }
}

fn enqueue_calls(db: &Connection, r: &Run, turn: &str, output: &[Value]) -> Result<()> {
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
                for field in ["id", "call_id", "status"] {
                    args.as_object_mut().unwrap().remove(field);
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
async fn execute_turn(
    app: &App,
    r: &Run,
    turn: &str,
    repeats: &mut Repeats,
    cancel: &CancellationToken,
) -> Result<bool> {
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
            return Ok(false);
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
            return Ok(false);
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
        return Ok(false);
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
            context_samples::meter(&service.db.lock(), &run, &turn_id, &settings)?
        };
        let file = slot.prepare_exchange_with_meter(
            output.as_array().context("Invalid output")?,
            &turn_data.results,
            meter.as_deref(),
        )?;
        Ok((file, output, turn_data, meter))
    })
    .await??;
    app.transaction(|db| {
        r.check(db)?;
        let TurnResults { results, observed, wait_note }=turn_data;
        let output = output.as_array().context("Invalid output")?;
        ensure!(db.execute("DELETE FROM turns WHERE id=? AND run=?",params![turn,r.id])? == 1,"Turn changed");
        r.history(db, &app.root).commit_exchange_with_meter(turn,output,&results,Some(prepared),meter.as_deref())?;
        // The versioned archive now owns the payload. Keep only call identity and outcome.
        db.execute("UPDATE calls SET result=NULL,args='{}' WHERE turn=?", [turn])?;
        let waiting = find(db, "SELECT wait_for FROM runs WHERE id=? AND wait_for IS NOT NULL", [&r.id])?.is_some();
        if pending(db, &r.id)? {
            // New input can change what the same call means.
            *repeats = Repeats::default();
            return Ok(true);
        }
        if !waiting && !results.is_empty() {
            let polling = started.elapsed() >= Duration::from_secs(5)
                // Input that was only posted has the same receipt whatever it did.
                || observed.iter().any(|call| call.posted)
                || waits::outstanding(db, r, "any")?;
            return match repeats.observe(&observed, polling) {
                Repeated::No => Ok(true),
                Repeated::Note => {
                    r.history(db, &app.root).signal(&format!("repeated:{turn}"), &json!({
                        "event":"repeated_calls", "count":repeats.count,
                        "note":"The last turns made the same calls and got the same results. Try a different approach. Use wait for running work. If something blocks the task, tell the user what it is."
                    }))?;
                    Ok(true)
                }
                Repeated::Stop => {
                    stop_repeating(db, r, &app.root, turn, &observed[0], repeats.count)?;
                    Ok(false)
                }
            };
        }
        // A running background job alone can outlive an answered lead turn
        // (such as `caffeinate` or a dev server) unless the model asked to wait
        // or has not given a final answer yet. Subagents and open questions
        // still keep the run open.
        let implicit_wait = if r.parent.is_none() && answered(output) {
            waits::outstanding(db, r, "child")? || waits::outstanding(db, r, "answer")?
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
                *repeats = Repeats::default();
                return Ok(true);
            }
            finish(db, &r.id, "completed", None)?;
        }
        Ok(false)
    })
}

async fn prepare_text(app: &App, r: &Run, text: String) -> Result<PreparedFile> {
    let slot = r
        .history(&app.db.lock(), &app.root)
        .reserve_file()?
        .on_discard(crate::store::discard_copy);
    tokio::task::spawn_blocking(move || slot.bytes(text.as_bytes(), false)).await?
}

/// The parent can read the latest answer even if its child stops after this
/// turn. Match last_answer's event order: streamed messages keep their IDs,
/// while any new messages will be inserted in output order.
async fn prepare_answer(
    app: &App,
    r: &Run,
    turn: &str,
    response: &Value,
) -> Result<Option<(String, PreparedFile)>> {
    if r.parent.is_none() {
        return Ok(None);
    }
    let Some(output) = response["output"].as_array() else {
        return Ok(None);
    };
    let mut messages = output
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, item)| item["type"] == "message" && item["phase"] != "commentary")
        .map(|(i, item)| (format!("{turn}:{i}"), item));
    let Some(mut last) = messages.next() else {
        return Ok(None);
    };
    for other in messages {
        let db = app.db.lock();
        let mut statement = db.prepare_cached("SELECT id FROM events WHERE run=? AND source=?")?;
        let mut id = |source: &str| {
            statement
                .query_row(params![r.id, source], |row| row.get::<_, i64>(0))
                .optional()
        };
        let Some(current) = id(&last.0)? else { break };
        if id(&other.0)?.is_none_or(|n| n > current) {
            last = other;
        }
    }
    let text: String = last.1["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(inference::fragment)
        .collect();
    if text.len() <= store::SUMMARY {
        return Ok(None);
    }
    Ok(Some((
        format!("answer:{}", last.0),
        prepare_text(app, r, text).await?,
    )))
}

struct TurnResults {
    results: Vec<Value>,
    observed: Vec<Observation>,
    wait_note: Option<String>,
}

/// Drop the whitespace between JSON tokens. Everything else stays as sent.
fn minified(json: &str) -> String {
    let (mut quoted, mut escaped) = (false, false);
    json.chars()
        .filter(|&c| {
            if quoted {
                quoted = escaped || c != '"';
                escaped = !escaped && c == '\\';
                return true;
            }
            quoted = c == '"';
            !c.is_ascii_whitespace()
        })
        .collect()
}

/// MCP servers repeat structured content as text for older clients. Replay
/// needs one copy. Keep the text: parsing has already sorted the keys of the
/// other one and rounded its numbers. The timeline and scripts use the result
/// before this.
fn single_copy(result: &mut Value) {
    const SAME: &str = "[Same as text]";
    let data = &result["structuredContent"];
    if data.is_null() || data.to_string().len() <= SAME.len() + 2 {
        return;
    }
    let Some((index, text)) = result["text"].as_array().and_then(|parts| {
        parts.iter().enumerate().find_map(|(index, part)| {
            let copy: Value = serde_json::from_str(part.as_str()?).ok()?;
            (copy == *data).then(|| (index, minified(s(part))))
        })
    }) else {
        return;
    };
    result["text"][index] = text.into();
    result["structuredContent"] = SAME.into();
}

/// Move the pixels out of tool metadata before serializing that metadata as text.
fn take_image(result: &mut Value) -> Option<Value> {
    let fields = result.as_object_mut()?;
    let image = fields.get("image_base64")?.as_str()?;
    let mime = fields
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut url = format!("data:{mime};base64,");
    url.push_str(image);
    fields.remove("image_base64");
    let mut picture = json!({"type":"input_image"});
    picture["image_url"] = Value::String(url);
    Some(picture)
}

fn local_output(name: &str, mut result: Value) -> Value {
    let mut images = Vec::new();
    if name == "workspace"
        && let Some(frames) = result.get_mut("frames").and_then(Value::as_array_mut)
    {
        images.extend(frames.iter_mut().filter_map(take_image));
    } else if let Some(image) = take_image(&mut result) {
        images.push(image);
    }
    let text = result.to_string();
    if images.is_empty() {
        Value::String(text)
    } else {
        images.insert(0, json!({"type":"input_text","text":text}));
        Value::Array(images)
    }
}

fn turn_results(db: &Connection, turn: &str) -> Result<TurnResults> {
    // Read one result directly from SQLite. Wrapping an image in json_array
    // first would reparse and reserialize its entire base64 payload.
    let mut statement = db.prepare_cached(
        "SELECT call_id,result,name,args,id FROM calls WHERE turn=? ORDER BY rowid",
    )?;
    let mut rows = statement.query([turn])?;
    let mut results = Vec::new();
    let mut observed = Vec::new();
    let mut wait_note = None;
    while let Some(row) = rows.next()? {
        let raw = row
            .get_ref(1)?
            .as_str_or_null()?
            .context("Missing tool result")?;
        let mut result: Value = serde_json::from_str(raw)?;
        ensure!(!result.is_null(), "Missing tool result");
        let name = row.get_ref(2)?.as_str()?;
        observed.push(observation(name, row.get_ref(3)?.as_str()?, &result)?);
        if matches!(name, media::READ | media::METADATA) {
            results.push(media::output(name, row.get_ref(0)?.as_str()?, result));
            continue;
        }
        if matches!(name, "wait" | "workspace") && result["waiting_for"].is_string() {
            wait_note = result["wait_note"].as_str().map(str::to_owned);
        }
        let note = hooks::note(db, row.get_ref(4)?.as_str()?)?;
        if let (Some(note), Some(fields)) = (&note, result.as_object_mut()) {
            fields.insert("hook".into(), json!(note));
        }

        if name == "extensions" {
            single_copy(&mut result);
        }
        // Move large strings into their final slots. json! serializes its
        // arguments by reference, which would copy the image at each level.
        let mut item = json!({"type":"function_call_output","call_id":row.get_ref(0)?.as_str()?});
        item["output"] = if name == "memory"
            && let Some(frames) = result.get_mut("frames").and_then(Value::as_array_mut)
        {
            let mut parts = media::frame_parts(frames);
            if let (Some(note), Some(parts)) = (note, parts.as_array_mut()) {
                parts.push(json!({"type":"input_text","text":json!({"hook":note}).to_string()}));
            }
            parts
        } else {
            local_output(name, result)
        };
        results.push(item);
    }
    Ok(TurnResults {
        results,
        observed,
        wait_note,
    })
}

/// Pause a task that keeps repeating itself, so the owner can decide. An agent
/// fails instead: its lead gets the reason and can reassign the work.
fn stop_repeating(
    db: &Connection,
    r: &Run,
    root: &Path,
    turn: &str,
    call: &Observation,
    count: u32,
) -> Result<()> {
    let step = call.step;
    if r.parent.is_some() {
        let reason = format!("Stopped: \"{step}\" gave the same result {count} times in a row.");
        return finish(db, &r.id, "failed", Some(&reason));
    }
    r.history(db, root).signal(&format!("repeated:{turn}"), &json!({
        "event":"paused_for_repetition", "count":count,
        "note":"Helix paused the task because the same calls kept giving the same results. The owner has resumed it. Do not repeat them. Try a different approach or explain what blocks the task."
    }))?;
    commands::pause_tree(db, &r.id)?;
    event(
        db,
        &r.id,
        "error",
        &format!(
            "Paused: \"{step}\" gave the same result {count} times in a row. Resume to let Helix try another approach, or stop the task."
        ),
        json!({}),
    )
}

// Keep the original call for replay. Stop copying at the card budget, counting
// escaped strings, keys and JSON delimiters even in nested arguments.
fn card_details(value: &Value, input: bool) -> Value {
    fn charge(left: &mut usize, bytes: usize) -> Option<()> {
        *left = left.saturating_sub(bytes);
        (*left > 0).then_some(())
    }

    fn copy(value: &Value, left: &mut usize, limit: usize, skip_status: bool) -> Option<Value> {
        match value {
            Value::Object(fields) => {
                charge(left, 3)?; // braces and a separator
                // Keep the operation even when an earlier array fills the card.
                let op = fields.get_key_value("op");
                let entries = fields.iter().filter(|(key, field)| {
                    !(*key == "op"
                        || skip_status && *key == "status"
                        || *key == "base64"
                        || key.ends_with("_base64")
                        || (matches!(key.as_str(), "image_url" | "audio_url" | "video_url")
                            && s(field).starts_with("data:")))
                });
                Some(Value::Object(
                    op.into_iter()
                        .chain(entries)
                        .map_while(|(key, field)| {
                            if key.len() > *left {
                                *left = 0;
                                return None;
                            }
                            charge(left, serde_json::to_string(key).ok()?.len() + 1)?;
                            Some((key.clone(), copy(field, left, limit, false)?))
                        })
                        .collect(),
                ))
            }
            Value::Array(items) => {
                charge(left, 3)?;
                Some(Value::Array(
                    items
                        .iter()
                        .map_while(|item| copy(item, left, limit, false))
                        .collect(),
                ))
            }
            Value::String(text) => {
                // Charge bytes as they appear inside a JSON string. Make room
                // for the closing quote and mark any omission inside the value.
                let mut bytes = 3; // quotes and a separator
                let mut end = 0;
                for c in text.chars() {
                    let escaped = match c {
                        '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0c}' => 2,
                        '\0'..='\u{1f}' => 6,
                        _ => c.len_utf8(),
                    };
                    if end + c.len_utf8() > limit || bytes + escaped + '…'.len_utf8() >= *left {
                        charge(left, bytes + '…'.len_utf8())?;
                        return Some(Value::String(format!("{}…", &text[..end])));
                    }
                    bytes += escaped;
                    end += c.len_utf8();
                }
                charge(left, bytes)?;
                Some(value.clone())
            }
            _ => {
                charge(left, value.to_string().len() + 1)?;
                Some(value.clone())
            }
        }
    }

    // Reserve space for the omission marker in the outer object.
    let mut left = if input { 8192 } else { 16384 } - 16;
    let mut detail =
        copy(value, &mut left, if input { 2048 } else { 16384 }, input).unwrap_or_default();
    if left == 0 && detail.is_object() {
        detail["…"] = json!("…");
    }
    detail
}

// Model calls and Code Mode callbacks share the same timeline records.
fn command_text(parsed: &Value) -> Option<&str> {
    parsed["command"]
        .as_str()
        .or(parsed["script"].as_str())
        .or(parsed["patch"].as_str())
}

pub(crate) async fn prepare_command(
    app: &App,
    r: &Run,
    parsed: &Value,
) -> Result<Option<PreparedFile>> {
    match command_text(parsed) {
        Some(text) if text.len() > 16384 => Ok(Some(prepare_text(app, r, text.to_owned()).await?)),
        _ => Ok(None),
    }
}

pub(crate) fn tool_started(
    db: &Connection,
    r: &Run,
    root: &Path,
    id: &str,
    name: &str,
    parsed: &Value,
    prepared: Option<PreparedFile>,
) -> Result<()> {
    let command = command_text(parsed);
    let command_ref = prepared
        .map(|file| {
            file.finish(
                &r.history(db, root),
                &format!("command:{id}"),
                "Command",
                false,
            )
        })
        .transpose()?;
    let summary = command.map(|v| clip(v, 16384));
    let mut data = json!({"tool":name,"command":summary,"command_source":command_ref,"operation_id":id,
        "title":tools::status(parsed),"op":parsed["op"],"activity":activity(name,parsed),"status":"running",
        "surface":parsed["surface"].as_str().filter(|_| name == "screen"),
        "action":parsed["action"].as_str().filter(|_| matches!(name, "screen" | "gmail"))});
    if command.is_none() && parsed.is_object() {
        data["args"] = card_details(parsed, true);
    }
    event(db, &r.id, "tool", tools::title(name, parsed), data)
}

pub(crate) fn tool_finished(
    db: &Connection,
    r: &Run,
    id: &str,
    (name, parsed): (&str, &Value),
    data: &Value,
    elapsed_ms: i64,
    cancelled: bool,
) -> Result<()> {
    let failed = data.get("error").is_some();
    // Only recognized topics are used to title documentation cards.
    let topic = (name == "help").then(|| match s(&parsed["name"]) {
        topic @ ("workspace" | "memory" | "gmail" | "schedule" | "artifact" | "screen"
        | "extensions" | "config" | "agent" | "wait" | "jobs" | "ask" | "research"
        | "document") => topic.to_owned(),
        _ => "tools".to_owned(),
    });
    let label = if failed {
        "Tool error"
    } else if data["ok"] == false {
        "Command failed"
    } else {
        "Result"
    };
    let outcome = if cancelled || data["stop_reason"] == "cancelled" {
        "cancelled"
    } else if failed || data["ok"] == false {
        "failed"
    } else if data["status"] == "queued" {
        "running"
    } else {
        "success"
    };
    let preview = if (topic.is_some() || name == "extensions") && !failed {
        let detail = card_details(data, false);
        let pretty = serde_json::to_string_pretty(&detail)?;
        Some(if pretty.len() <= 16384 {
            pretty
        } else {
            detail.to_string()
        })
    } else if let Some(text) = data["preview"].as_str().or(data["error"].as_str()) {
        Some(clip(text, 16384))
    } else if outcome == "success" {
        Some(card_details(data, false).to_string())
    } else {
        None
    };
    let mut receipt = json!({
        "tool":name, "status":outcome, "error":data["error"],
        "duration_ms":elapsed_ms,
        "source_id":data["source_id"], "job":data["job"], "operation_id":id,
        "output":preview, "exit_code":data["exit_code"]
    });
    if let Some(topic) = topic {
        receipt["topic"] = json!(topic);
    }
    // The interface offers to open the file at this place.
    if name == "document" {
        for key in ["path", "at", "url"] {
            if data[key].is_string() {
                receipt[key] = data[key].clone();
            }
        }
    }
    event(db, &r.id, "result", label, receipt)
}

// Presentation only. Use the first recognizable program in a pipeline or
// chain, ignoring separators in quoted arguments and escaped characters.
fn shell_activity(command: &str) -> &'static str {
    let mut quote = None;
    let mut escaped = false;
    let parts = command.split(|ch| {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() {
            if matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
            } else {
                return matches!(ch, '|' | ';' | '&' | '\n' | '\r');
            }
        }
        false
    });
    let mut fallback = None;
    for part in parts {
        let mut words = part.split_ascii_whitespace();
        let Some(path) = words.find(|word| !word.contains('=')) else {
            continue;
        };
        let program = path.rsplit('/').next().unwrap_or_default();
        let kind = match program {
            "cd" => continue,
            "git" => return "git",
            "cargo" => return "cargo",
            "rg" | "grep" | "egrep" | "fgrep" | "find" | "fd" => return "search",
            // Only describe a single, simple file read as such.
            "cat" | "head" | "tail"
                if fallback.is_none()
                    && !part.contains(['<', '>', '`', '$', '(', ')'])
                    && words.any(|w| !w.starts_with('-')) =>
            {
                "read"
            }
            _ => "command",
        };
        fallback = Some(kind);
        // A heredoc can contain arbitrary data that looks like commands.
        if part.contains("<<") {
            break;
        }
    }
    fallback.unwrap_or("command")
}

fn activity(tool: &str, args: &Value) -> &'static str {
    if tool != "workspace" {
        return "";
    }
    match s(&args["op"]) {
        "image" => "image",
        "patch" => "edit",
        "wait_file" => "wait",
        "code" => "code",
        "bash" => shell_activity(s(&args["command"])),
        _ => "command",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_labels_compound_commands_by_the_work_they_do() {
        for (command, expected) in [
            ("cd 'a && b' && /usr/bin/git diff | head", "git"),
            ("cd src; cargo fmt && cargo test", "cargo"),
            ("cd src && cat main.rs", "read"),
            ("rg 'a|b' src | sort", "search"),
            ("cat log | grep error", "search"),
            ("pwd\nfind . -name '*.rs'", "search"),
            ("echo 'ok; git status' | head", "command"),
            ("cat <<EOF\ngit status\nEOF", "command"),
        ] {
            let args = json!({"op":"bash","command":command});
            assert_eq!(activity("workspace", &args), expected, "{command}");
        }
        assert_eq!(activity("workspace", &json!({"op":"code"})), "code");
    }

    async fn tool_card(name: &str, args: Value, result: Value) -> Result<(Value, Value)> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let command = prepare_command(&app, &r, &args).await?;
        let db = app.db.lock();
        tool_started(&db, &r, &app.root, "call", name, &args, command)?;
        tool_finished(&db, &r, "call", (name, &args), &result, 6, false)?;
        let read = |kind: &str| {
            one(
                &db,
                "SELECT data FROM events WHERE run=? AND kind=?",
                [r.id.as_str(), kind],
            )
        };
        Ok((read("tool")?, read("result")?))
    }

    #[tokio::test]
    async fn tool_card_shows_config_changes_and_applied_limits() -> Result<()> {
        let args = json!({"op":"set","context_window":400000,"status":"Changing Helix limits"});
        let limits = json!({"context_window":400000,"max_subagents":4});
        let (start, finish) = tool_card("config", args, limits.clone()).await?;
        assert_eq!(start["args"], json!({"op":"set","context_window":400000}));
        assert_eq!(finish["output"], limits.to_string());
        Ok(())
    }

    #[tokio::test]
    async fn tool_card_keeps_one_copy_of_a_command_and_its_preview() -> Result<()> {
        let args = json!({"op":"bash","command":"echo done"});
        let (start, finish) = tool_card("workspace", args, json!({"preview":"done"})).await?;
        assert_eq!(start["command"], "echo done");
        assert!(start.get("args").is_none());
        assert_eq!(finish["output"], "done");
        Ok(())
    }

    #[tokio::test]
    async fn tool_card_bounds_details_and_skips_encoded_media() -> Result<()> {
        let args = json!({"attachments":[{"data_base64":"AQ==","filename":"a.txt"}],
            "body":"🦀".repeat(5000), "items":vec!["a".repeat(1000); 30], "op":"send"});
        let result = json!({"image_base64":"Ag==","source_id":"image","text":"Ж\\\"\n".repeat(5000),
            "frames":[{"video_url":"data:video/mp4;base64,AQ==","timestamp_seconds":0}]});
        let (start, finish) = tool_card("gmail", args, result).await?;
        let args = &start["args"];
        assert_eq!(args["attachments"][0], json!({"filename":"a.txt"}));
        assert!(s(&args["body"]).ends_with('…'));
        assert_eq!(args["op"], "send");
        assert!(args.to_string().len() <= 8192);
        let output = s(&finish["output"]);
        assert!(!output.contains("image_base64") && output.contains("source_id"));
        assert!(!output.contains("video_url") && output.contains("timestamp_seconds"));
        assert!(output.len() <= 16384);
        let preview: Value = serde_json::from_str(output)?;
        assert!(s(&preview["text"]).ends_with('…'));
        Ok(())
    }

    #[test]
    fn browser_actions_read_differently_in_the_timeline() {
        let titles: std::collections::HashSet<_> = ["open", "click", "type", "read", "snapshot"]
            .map(|action| tools::title("screen", &json!({"surface":"browser","action":action})))
            .into();
        assert_eq!(titles.len(), 5);
    }

    #[test]
    fn replay_keeps_image_bytes_while_repetition_tracks_content() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE calls(turn,call_id,result,name,args,id);")?;
        hooks::init(&db)?;
        let capture = |id: &str, bytes: &str| -> Result<TurnResults> {
            let result = json!({"image_base64":bytes,"mime_type":"image/png","source_id":id});
            db.execute(
                "INSERT INTO calls VALUES(?1, 'call', ?2, 'screen', '{}', ?1)",
                params![id, result.to_string()],
            )?;
            turn_results(&db, id)
        };
        let first = capture("one", "AQ==")?;
        let output = &first.results[0]["output"];
        assert_eq!(output[1]["image_url"], "data:image/png;base64,AQ==");
        let meta: Value = serde_json::from_str(s(&output[0]["text"]))?;
        assert_eq!(meta, json!({"source_id":"one","mime_type":"image/png"}));
        assert_eq!(first.observed, capture("two", "AQ==")?.observed);
        assert_ne!(first.observed, capture("three", "Ag==")?.observed);
        Ok(())
    }

    #[tokio::test]
    async fn pending_steer_survives_restart_and_follows_required_tool_results() -> Result<()> {
        let (tmp, app, r) = crate::tests::setup().await?;
        let args = json!({"run":r.id, "account":r.account, "revision":r.revision, "text":"Use those results"});
        let id = uuid();
        commands::handle(&app, "followup.queue", &args, &id).await?;
        let turn = uuid();
        let calls =
            [json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"required"})];
        app.transaction(|db| {
            db.execute(
                "UPDATE inbox SET payload=json_set(payload,'$.status','accepted') WHERE source=?",
                [format!("followup:{id}")],
            )?;
            db.execute(
                "INSERT INTO turns VALUES(?,?,1,?)",
                params![turn, r.id, serde_json::to_string(&calls)?],
            )?;
            enqueue_calls(db, &r, &turn, &calls)
        })?;
        drop(app);
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
            assert_eq!(
                followups::list(db, Some(&r.thread))?[0]["status"],
                "accepted"
            );
            Ok(())
        })?;
        assert!(
            execute_turn(
                &app,
                &r,
                &turn,
                &mut Repeats::default(),
                &CancellationToken::new()
            )
            .await?
        );
        app.transaction(|db| {
            receive(&app, db, &r)?;
            let history = r.history(db, &app.root).replay_items()?;
            let result = history
                .iter()
                .position(|v| v["type"] == "function_call_output")
                .unwrap();
            assert_eq!(history[result]["call_id"], "required");
            assert!(!s(&history[result]["output"]).contains("deferred"));
            assert_eq!(history[result + 1]["content"], "Use those results");
            assert_eq!(
                history
                    .iter()
                    .filter(|v| v["content"] == "Use those results")
                    .count(),
                1
            );
            Ok(())
        })
    }

    #[tokio::test]
    async fn followups_between_calls_keep_live_work_and_pair_every_result() -> Result<()> {
        for delivery in ["next_safe", "after_turn"] {
            let (_tmp, app, r) = crate::tests::setup().await?;
            app.broker.arrived(&app, &uuid())?;
            let cancel = CancellationToken::new();
            let child = uuid();
            if delivery == "next_safe" {
                tools::execute(
                    &app,
                    &r,
                    &child,
                    "agent",
                    json!({"task":"Check a source"}),
                    &cancel,
                )
                .await?;
            }
            let turn = uuid();
            let script = r#"const r = tool("screen",{surface:"browser",action:"snapshot",tab:"fixture"});
                return r._user_message_pending ? "yield" : "continue";"#;
            let calls = [
                json!({"type":"function_call","name":"workspace","arguments":json!({"op":"code","script":script}).to_string(),"call_id":"first"}),
                json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"second"}),
                json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"third"}),
            ];
            let before = app.transaction(|db| {
                db.execute(
                    "INSERT INTO turns VALUES(?,?,1,?)",
                    params![turn, r.id, serde_json::to_string(&calls)?],
                )?;
                enqueue_calls(db, &r, &turn, &calls)?;
                inference::request(&r, db, &app)
            })?;
            let inbound = async {
                let next = app.broker.next(&app, Some(15000)).await;
                assert_eq!(next["request"]["action"], "snapshot");
                let message = json!({"run":r.id,"account":r.account,"revision":r.revision,"text":"Change course","delivery":delivery});
                commands::handle(&app, "followup.queue", &message, &uuid()).await?;
                app.broker
                    .reply(json!({"id":next["id"],"result":{"ok":true}}))?;
                Ok::<_, anyhow::Error>(())
            };
            let mut repeats = Repeats::default();
            let (more, _) = tokio::try_join!(
                execute_turn(&app, &r, &turn, &mut repeats, &cancel),
                inbound
            )?;
            assert!(more && !cancel.is_cancelled());
            let safe = delivery == "next_safe";
            app.transaction(|db| {
                receive(&app, db, &r)?;
                let next = inference::request(&r, db, &app)?;
                assert_eq!(before["instructions"], next["instructions"]);
                let input = next["input"].as_array().unwrap();
                assert!(input.starts_with(before["input"].as_array().unwrap()));
                let results: Vec<_> = input
                    .iter()
                    .filter(|item| item["type"] == "function_call_output")
                    .collect();
                assert_eq!(results.len(), 3);
                for (i, item) in results.iter().enumerate() {
                    assert_eq!(item["call_id"], calls[i]["call_id"]);
                    let result: Value = serde_json::from_str(s(&item["output"]))?;
                    assert_eq!(result["deferred"] == true, safe && i > 0);
                    if i == 0 {
                        assert!(
                            s(&result["preview"]).contains(if safe { "yield" } else { "continue" }),
                            "{result}"
                        );
                    }
                }
                assert_eq!(
                    input
                        .iter()
                        .filter(|item| item["content"] == "Change course")
                        .count(),
                    usize::from(safe)
                );
                if safe {
                    assert_eq!(Run::get(db, &child)?.status, "ready");
                }
                Ok(())
            })?;
            if !safe {
                let final_turn = uuid();
                let output = json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}]);
                app.transaction(|db| {
                    db.execute(
                        "INSERT INTO turns VALUES(?,?,1,?)",
                        params![final_turn, r.id, output.to_string()],
                    )?;
                    Ok(())
                })?;
                assert!(execute_turn(&app, &r, &final_turn, &mut repeats, &cancel).await?);
                app.transaction(|db| {
                    receive(&app, db, &r)?;
                    let next = inference::request(&r, db, &app)?;
                    assert_eq!(
                        next["input"].as_array().unwrap().last().unwrap()["content"],
                        "Change course"
                    );
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn code_mode_returns_printed_snapshots_as_images_in_the_next_request() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        app.broker.arrived(&app, &uuid())?;
        let turn = uuid();
        let script = r#"
            const grab = () => screen({surface:"browser",action:"snapshot",tab:"fixture"});
            const skipped = {frame: grab()};
            skipped.cycle = skipped;
            try { print(skipped) } catch {}
            const frame = grab();
            print("Frame", frame);
            return {view: frame, bytes: frame.image_base64.length};
        "#;
        let args = json!({"op":"code","script":script});
        let calls = [json!({"type":"function_call","name":"workspace",
                            "arguments":args.to_string(),"call_id":"visual"})];
        app.transaction(|db| {
            db.execute(
                "INSERT INTO turns VALUES(?,?,1,?)",
                params![turn, r.id, serde_json::to_string(&calls)?],
            )?;
            enqueue_calls(db, &r, &turn, &calls)
        })?;
        let image = STANDARD.encode(include_bytes!("../docs/images/helix-icon.png"));
        let interface = async {
            for index in 0..2 {
                let next = app.broker.next(&app, Some(15000)).await;
                assert_eq!(next["request"]["action"], "snapshot");
                let result = json!({"ok":true,"mime_type":"image/png","image_base64":image,
                                    "scale_x":2,"rect":{"x":index,"y":0,"width":128,"height":128}});
                app.broker.reply(json!({"id":next["id"],"result":result}))?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let mut repeats = Repeats::default();
        let cancel = CancellationToken::new();
        let script = execute_turn(&app, &r, &turn, &mut repeats, &cancel);
        tokio::try_join!(script, interface)?;
        let db = app.db.lock();
        let request = inference::request(&r, &db, &app)?;
        let result = request["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call_output" && item["call_id"] == "visual")
            .unwrap();
        let parts = result["output"]
            .as_array()
            .context("Code Mode returned only text")?;
        assert_eq!(parts.len(), 2, "Send only the printed capture, once");
        let text: Value = serde_json::from_str(s(&parts[0]["text"]))?;
        let preview = s(&text["preview"]);
        assert!(!preview.contains("image_base64") && !preview.contains("omitted"));
        let returned: Value = serde_json::from_str(preview.lines().last().unwrap())?;
        assert_eq!(returned["bytes"], image.len());
        assert_eq!(returned["view"]["rect"]["x"], 1);
        let source = required(&returned["view"], "source_id")?;
        assert_eq!(text["frames"][0]["source_id"], source);
        assert_eq!(text["frames"][0]["rect"], returned["view"]["rect"]);
        assert_eq!(
            r.history(&db, &app.root).image(source)?.unwrap()["image_base64"],
            image
        );
        assert_eq!(parts[1]["type"], "input_image");
        assert_eq!(
            parts[1]["image_url"],
            format!("data:image/png;base64,{image}")
        );
        Ok(())
    }

    #[test]
    fn replay_sends_structured_mcp_content_once() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE calls(turn,call_id,result,name,args,id);")?;
        hooks::init(&db)?;
        let data = json!({"rows":[{"step":"settleQueue","ms":8462}]});
        // Servers repeat structured content as text for older clients.
        let result = json!({"ok":true,"structuredContent":data,
            "text":["Two notes.", serde_json::to_string_pretty(&data)?]});
        let replay = |name: &str, result: &Value| -> Result<Value> {
            db.execute("DELETE FROM calls", [])?;
            db.execute(
                "INSERT INTO calls VALUES('t','call',?,?,'{}','id')",
                params![result.to_string(), name],
            )?;
            let turn = turn_results(&db, "t")?;
            Ok(serde_json::from_str(s(&turn.results[0]["output"]))?)
        };
        let sent = replay("extensions", &result)?;
        assert_eq!(sent["structuredContent"], "[Same as text]");
        assert_eq!(sent["text"], json!(["Two notes.", data.to_string()]));
        // Only layout goes. Parsing would lose the order, digits or keys here.
        for (text, kept) in [
            (
                "{\"Paris\": 0.91,\n \"Berlin\": 0.72, \"Amsterdam\": 0.40}",
                r#"{"Paris":0.91,"Berlin":0.72,"Amsterdam":0.40}"#,
            ),
            (
                r#"[{"wei": 18446744073709551617}, {"a": 1, "a": 2}]"#,
                r#"[{"wei":18446744073709551617},{"a":1,"a":2}]"#,
            ),
            (
                r#"{"text": "a:  \"b  c\" \\", "name": "\u00e9  x"}"#,
                r#"{"text":"a:  \"b  c\" \\","name":"\u00e9  x"}"#,
            ),
        ] {
            let data: Value = serde_json::from_str(text)?;
            let sent = replay(
                "extensions",
                &json!({"structuredContent":data,"text":[text]}),
            )?;
            assert_eq!(sent["structuredContent"], "[Same as text]", "{text}");
            assert_eq!(sent["text"], json!([kept]));
        }
        // A marker would be longer than this copy.
        let small = json!({"structuredContent":{"b":1},"text":["{\"b\": 1}"]});
        assert_eq!(replay("extensions", &small)?, small);
        // Text that says anything else stays, and so do other tools' results.
        let mut other = result.clone();
        other["text"][1] = json!("{\"rows\":[]}");
        assert_eq!(replay("extensions", &other)?, other);
        assert_eq!(replay("workspace", &result)?, result);
        Ok(())
    }

    #[test]
    fn only_an_unbroken_series_of_identical_turns_counts_as_repetition() {
        let call = |id: usize, preview: &str| {
            let args = json!(
                json!({"op":"bash","command":"make","status":format!("Try {id}")}).to_string()
            );
            let result = json!({"ok":false,"preview":preview,"source_id":id,"operation_id":id});
            [observation("workspace", s(&args), &result).unwrap()]
        };
        let mut repeats = Repeats::default();
        let mut run = |preview: &dyn Fn(usize) -> String, polling: bool| {
            repeats = Repeats::default();
            let turns = (1..=60).map(|i| repeats.observe(&call(i, &preview(i)), polling));
            let (mut note, mut stop) = (0, 0);
            for (i, seen) in turns.enumerate() {
                match seen {
                    Repeated::Note if note == 0 => note = i + 1,
                    Repeated::Stop if stop == 0 => stop = i + 1,
                    _ => {}
                }
            }
            (note, stop)
        };
        assert_eq!(run(&|_| "same".into(), false), (3, 8));
        // Status checks of running work may repeat for longer.
        assert_eq!(run(&|_| "same".into(), true), (10, 60));
        // Another outcome or another step in between starts over.
        assert_eq!(run(&|i| (i / 2).to_string(), false), (0, 0));
        // One faster check does not bring the lower limits back.
        let mut repeats = Repeats::default();
        let same = call(1, "same");
        for _ in 0..10 {
            repeats.observe(&same, true);
        }
        assert!(matches!(repeats.observe(&same, false), Repeated::No));
    }

    #[tokio::test]
    async fn cancelled_model_queue_does_not_consume_a_followup() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let _busy = app
            .models
            .acquire_many(app.models.available_permits() as u32)
            .await?;
        let cancel = CancellationToken::new();
        let args =
            json!({"run":r.id,"revision":r.revision,"account":r.account,"text":"Wait for me."});
        commands::handle(&app, "followup.queue", &args, &uuid()).await?;
        let work = drive(&app, &r.id, &cancel);
        tokio::pin!(work);
        // Poll through to the occupied model semaphore without relying on a timer.
        tokio::select! {
            biased;
            _ = &mut work => panic!("Unexpected dispatch while all models were busy"),
            _ = std::future::ready(()) => cancel.cancel(),
        }
        work.await?;
        assert_eq!(followups::list(&app.db.lock(), Some(&r.thread))?.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn dispatch_never_runs_more_than_eight_tasks_at_once() -> Result<()> {
        let (_tmp, app, _) = crate::tests::setup().await?;
        app.db
            .lock()
            .execute("UPDATE runs SET status='ready'", [])?;
        for _ in 0..11 {
            commands::handle(
                &app,
                "chat.start",
                &json!({"thread":uuid(),"text":"Work."}),
                &uuid(),
            )
            .await?;
        }
        runtime::claim(&app)?;
        let running: i64 = app.db.lock().query_row(
            "SELECT count(*) FROM runs WHERE status='running'",
            [],
            |r| r.get(0),
        )?;
        let ready: i64 =
            app.db
                .lock()
                .query_row("SELECT count(*) FROM runs WHERE status='ready'", [], |r| {
                    r.get(0)
                })?;
        assert!(
            running <= 8 && ready >= 4,
            "running {running}, ready {ready}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_child_stops_its_jobs_and_descendants_but_wakes_the_parent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let start = commands::handle(
            &app,
            "chat.start",
            &json!({"thread":uuid(),"text":"Check the report."}),
            &uuid(),
        )
        .await?;
        let parent = required(&start, "run")?;
        let child = uuid();
        let nested = uuid();
        for (owner, id) in [(parent, &child), (child.as_str(), &nested)] {
            let run = app.transaction(|db| {
                db.execute("UPDATE runs SET status='running' WHERE id=?", [owner])?;
                Run::get(db, owner)
            })?;
            // The tool refuses grandchildren. Build the descendant tree directly.
            let mut run = run;
            run.parent = None;
            tools::execute(
                &app,
                &run,
                id,
                "agent",
                // The child keeps one request after reserving its own child.
                json!({"task":"Inspect", "budget":if owner == parent { 3 } else { 1 }}),
                &app.shutdown,
            )
            .await?;
        }
        // Hold the worker receipts back until the failure transaction is visible.
        // The cancellation tokens are the same ones used by live jobs.
        let job = |owner: &str| -> Result<CancellationToken> {
            let id = uuid();
            let token = app.shutdown.child_token();
            app.db.lock().execute(
                "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,1,'{}','running',?)",
                params![id,owner,now()],
            )?;
            app.jobs
                .lock()
                .insert(format!("{owner}:{id}"), token.clone());
            Ok(token)
        };
        let lead_job = job(parent)?;
        let child_job = job(&child)?;
        let nested_job = job(&nested)?;
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='waiting',wait_for='child' WHERE id=?", [parent])?;
            db.execute("UPDATE runs SET status='waiting',wait_for='job' WHERE id=?", [&nested])?;
            db.execute("UPDATE runs SET status='ready',turns=budget WHERE id=?", [&child])?;
            db.execute(
                "INSERT INTO effects(id,run,revision,account,request,status) VALUES(?,?,1,'fixture','{}','executing')",
                params![uuid(),child],
            )?;
            Ok(())
        })?;

        // Run the actual request-budget failure path without dispatching the woken parent.
        claim(&app)?;
        tokio::time::timeout(Duration::from_secs(5), app.schedule.notified()).await?;
        let db = app.db.lock();
        assert_eq!(Run::get(&db, parent)?.status, "ready");
        assert_eq!(Run::get(&db, &child)?.status, "failed");
        assert_eq!(Run::get(&db, &nested)?.status, "cancelled");
        let signals = rows(
            &db,
            "SELECT payload FROM inbox WHERE run=? AND kind='child'",
            [parent],
        )?;
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0]["child"], child);
        assert!(s(&signals[0]["error"]).contains("request budget"));
        assert!(child_job.is_cancelled() && nested_job.is_cancelled() && !lead_job.is_cancelled());
        let jobs = rows(
            &db,
            "SELECT json_array(run,status) FROM jobs ORDER BY rowid",
            [],
        )?;
        assert_eq!(
            jobs,
            [
                json!([parent, "running"]),
                json!([child, "cancelled"]),
                json!([nested, "cancelled"])
            ]
        );
        assert_eq!(
            find(&db, "SELECT status FROM effects WHERE run=?", [&child])?.as_deref(),
            Some("unknown")
        );
        Ok(())
    }
}
