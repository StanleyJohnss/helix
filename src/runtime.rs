//! Drive a run from incoming messages through model responses and durable tool turns.
use crate::{
    App, Service, clip, fit, followups, guidance, inference, media, now, s, sources,
    store::{self, Run, event, find, pending_signal, rows},
    titles, uploads, uuid, waits,
};
use anyhow::{Context, Result, bail, ensure};
use helix_memory::PreparedFile;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

mod queue;
mod repetition;
mod replay;
#[cfg(test)]
mod tests;
mod timeline;
mod turn;

pub use queue::{dispatch, settle};
pub(crate) use repetition::reset as reset_repetitions;
pub(crate) use timeline::{prepare_command, tool_finished, tool_started};
use turn::{enqueue_calls, execute_turn};

/// App-server owns the outer conversation. Journal each dynamic call through
/// the normal service path before returning its committed result over stdio.
#[cfg(all(feature = "eval", not(feature = "fixture")))]
pub(crate) async fn dynamic_call(
    app: &App,
    r: &Run,
    call: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let turn = uuid();
    app.transaction(|db| {
        r.check(db)?;
        let output = std::slice::from_ref(&call);
        db.execute(
            "INSERT INTO turns VALUES(?,?,?,?)",
            params![turn, r.id, r.revision, serde_json::to_string(output)?],
        )?;
        enqueue_calls(db, r, &turn, output)
    })?;
    let (proceed, mut outputs) = turn::execute_with_results(app, r, &turn, cancel).await?;
    ensure!(proceed, "Dynamic tool suspended the evaluation");
    let output = outputs.pop().context("Missing committed tool result")?;
    ensure!(
        outputs.is_empty() && output["call_id"] == call["call_id"],
        "Unexpected dynamic tool result"
    );
    Ok(output)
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
    if !incoming.is_empty() {
        reset_repetitions(db, &r.id)?;
    }
    for row in incoming {
        // Each completion of a continued child uses the same wait channel.
        let key = if row["kind"] == "child" {
            format!("signal:child-result:{}", row["id"])
        } else {
            format!("signal:{}", s(&row["source"]))
        };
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

// A pause or pending update must release this driver even during a long
// outage. A new message wakes it without shortening the provider backoff.
async fn wait_for_retry(
    app: &Service,
    run: &Run,
    retry: std::time::Instant,
    cancel: &CancellationToken,
) -> Result<()> {
    // Recheck after subscribing in case Pause or Install raced the first read.
    let events = app.job_events.subscribe(&run.id);
    let changed = events.notified();
    if app.updates.draining()
        || !app
            .db
            .lock()
            .prepare_cached("SELECT 1 FROM runs WHERE id=? AND status='running'")?
            .exists([&run.id])?
    {
        return Ok(());
    }
    // Retry time excludes sleep. The Persistent deadline follows wall time.
    let mut clock = app.power.subscribe();
    let mut left = retry.saturating_duration_since(std::time::Instant::now());
    if let Some(deadline) = run.deadline {
        let ms = deadline
            .saturating_mul(1000)
            .saturating_sub(chrono::Utc::now().timestamp_millis());
        left = left.min(Duration::from_millis(ms.max(0) as u64));
    }
    tokio::select! {
        _ = cancel.cancelled() => {},
        _ = changed => {},
        _ = clock.changed(), if run.deadline.is_some() => {},
        _ = tokio::time::sleep(left) => {}
    }
    Ok(())
}

/// A paused owner blocks its agents' tools. Keep an interactive lead waiting
/// instead, so their work can finish without retrying a rejected prompt when
/// a result arrives. Wake, new input and Stop retain their normal semantics.
async fn request_failed(app: &App, r: &Run, turn: &str, error: anyhow::Error) -> Result<()> {
    if r.parent.is_some() || r.scheduled {
        return Err(error);
    }
    const NOTE: &str = "Other work can finish. Review the request, then send a message or choose Wake to retry. Stop cancels the remaining work.";
    let preserved = settle(app, |db| {
        r.check(db)?;
        // Only a settled failure can be retried here. A local intake or
        // storage error may not have consumed the incoming message.
        let failed = db
            .prepare_cached("SELECT 1 FROM requests WHERE id=? AND status='failed'")?
            .exists([turn])?;
        if !failed || !(waits::outstanding(db, r, "child")? || waits::outstanding(db, r, "job")?) {
            return Ok(false);
        }
        event(
            db,
            &r.id,
            "error",
            &clip(&error.to_string(), 2048),
            json!({}),
        )?;
        db.execute(
            "UPDATE runs SET wait_for='wake',wake_at=NULL WHERE id=?",
            [&r.id],
        )?;
        // An owner message can arrive between the last intake and this write.
        if store::pending(db, &r.id)? {
            db.execute("UPDATE runs SET status='ready' WHERE id=?", [&r.id])?;
        } else {
            waits::enter(db, &r.id, Some(NOTE))?;
        }
        Ok(true)
    })
    .await?;
    if !preserved {
        return Err(error);
    }
    app.diagnostics.error("run.request", &error);
    Ok(())
}

async fn drive(app: &App, id: &str, cancel: &CancellationToken) -> Result<()> {
    uploads::prepare_legacy(app, id, cancel).await?;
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
            if !execute_turn(app, &r, &turn, cancel).await? {
                return Ok(());
            }
            continue;
        }
        if r.deadline.is_some_and(|t| t <= now()) {
            bail!(
                "The native Persistent deadline has expired. Start a new run with your preferred mode."
            );
        }
        if let Some(retry) = outage.next.filter(|at| *at > std::time::Instant::now()) {
            wait_for_retry(app, &r, retry, cancel).await?;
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
                    return request_failed(app, &r, &turn, error).await;
                };
                let first = outage.failures == 0;
                if !outage.record(kind, app.fixture) {
                    return request_failed(app, &r, &turn, error).await;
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
