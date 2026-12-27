//! In-chat waits belong to a run and never register a device wake or a new task.
use crate::*;
use rusqlite::OptionalExtension;

const MAX_WAIT: i64 = 365 * 86_400;

/// Share a notification across a run's scripts and network retries. Stream
/// chunks, usage updates and other chats should not wake every waiter.
#[derive(Default)]
pub struct Listeners(Mutex<HashMap<String, std::sync::Weak<Notify>>>);

impl Listeners {
    pub fn subscribe(&self, run: &str) -> Arc<Notify> {
        let mut listeners = self.0.lock();
        if let Some(signal) = listeners.get(run).and_then(std::sync::Weak::upgrade) {
            return signal;
        }
        let signal = Arc::new(Notify::new());
        listeners.insert(run.to_owned(), Arc::downgrade(&signal));
        signal
    }

    // An update needs every driver to reach a safe boundary.
    pub fn wake_for_update(&self) {
        for signal in self.0.lock().values().filter_map(std::sync::Weak::upgrade) {
            signal.notify_waiters();
        }
    }

    // The service holds the writer lock through commit. A new subscriber
    // during a transaction sees the committed inbox on its first read.
    pub fn before(&self, db: &Connection) -> Result<Option<i64>> {
        let mut listeners = self.0.lock();
        listeners.retain(|_, signal| signal.strong_count() > 0);
        if listeners.is_empty() {
            return Ok(None);
        }
        drop(listeners);
        Ok(Some(
            db.prepare_cached("SELECT coalesce(max(seq),0) FROM inbox")?
                .query_row([], |row| row.get(0))?,
        ))
    }

    pub fn changed(&self, db: &Connection, after: i64) -> Result<Vec<Arc<Notify>>> {
        // Pause also invalidates an outstanding background callback. Collect
        // these before the service stamps the changed runs with its cursor.
        let mut query = db.prepare_cached(
            "SELECT run FROM inbox WHERE seq>?1
             UNION ALL SELECT e.run FROM run_edits e JOIN runs r ON r.id=e.run
             WHERE e.cursor=-1 AND r.status='paused'",
        )?;
        let mut rows = query.query([after])?;
        let listeners = self.0.lock();
        let mut signals = vec![];
        while let Some(row) = rows.next()? {
            if let Some(signal) = listeners
                .get(row.get_ref(0)?.as_str()?)
                .and_then(std::sync::Weak::upgrade)
            {
                signals.push(signal);
            }
        }
        Ok(signals)
    }
}

fn wake_time(args: &Value, at: i64) -> Result<Option<i64>> {
    let zone = if args["zone"].is_null() {
        None
    } else {
        ensure!(
            s(&args["until"]).len() == 5,
            "Use zone only with until in HH:MM format."
        );
        Some(required(args, "zone")?)
    };
    let due = match (
        args.get("seconds").filter(|v| !v.is_null()),
        args.get("until").filter(|v| !v.is_null()),
    ) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => bail!("Set either seconds or until."),
        (Some(value), None) => {
            let seconds = value
                .as_i64()
                .filter(|n| (1..=MAX_WAIT).contains(n))
                .context("Set seconds between 1 and 31536000.")?;
            at + seconds
        }
        (None, Some(value)) => {
            let text = s(value);
            if text.len() == 5 {
                helix_calendar::next_local(text, at, zone)?
            } else {
                let time = chrono::DateTime::parse_from_rfc3339(text)
                    .context("Use local HH:MM or a full RFC3339 timestamp with a UTC offset.")?;
                // The service clock has second resolution. Never wake before a fractional deadline.
                time.timestamp() + i64::from(time.timestamp_subsec_nanos() > 0)
            }
        }
    };
    ensure!(
        due > at && due <= at + MAX_WAIT,
        "Choose a future time within 365 days."
    );
    Ok(Some(due))
}

/// The previous revision's jobs can still be shutting down after an interrupt.
/// Their results cannot wake this revision. An early completion in the current
/// inbox, on the other hand, counts even after its job has left the live set.
pub fn outstanding(db: &Connection, r: &Run, condition: &str) -> Result<bool> {
    matching_work(db, r, condition, None)
}

fn matching_work(db: &Connection, r: &Run, condition: &str, after: Option<i64>) -> Result<bool> {
    Ok(db.query_row(
        "WITH work(kind,source) AS (
            SELECT 'job','job:'||id FROM jobs WHERE run=?1 AND revision=?2 AND status IN ('queued','running') AND id IS NOT ?5
            UNION ALL SELECT 'child','child:'||id FROM runs WHERE parent=?1 AND (status IN ('ready','running','paused','waiting') OR fork_pending)
            UNION ALL SELECT 'answer','question:'||id FROM questions WHERE run=?1 AND revision=?2 AND status='open'
            UNION ALL SELECT 'interface','interface:'||operation FROM interface_waits WHERE run=?1 AND revision=?2 AND ?5 IS NOT NULL
            UNION ALL SELECT kind,source FROM inbox WHERE run=?1 AND ?4 IS NULL AND consumed=0
                 AND (kind != 'followup' OR json_extract(payload,'$.delivery') IS NOT 'after_turn')
            UNION ALL SELECT kind,source FROM inbox WHERE run=?1 AND ?4 IS NOT NULL AND seq>?4
                 AND (kind != 'followup' OR json_extract(payload,'$.delivery') IS NOT 'after_turn')
         ) SELECT EXISTS(SELECT 1 FROM work WHERE ?3='any' OR ?3=source OR ?3=kind
                        OR (?3='answer' AND kind='approval'))",
        params![r.id, r.revision, condition, after, r.job],
        |row| row.get(0),
    )?)
}

fn plan(db: &Connection, r: &Run, args: &Value, after: Option<i64>) -> Result<Value> {
    r.check(db)?;
    ensure!(args.is_object(), "Tool arguments must be a JSON object");
    let at = now();
    let due = wake_time(args, at)?;
    ensure!(
        r.deadline.is_none_or(|end| due.unwrap_or(at) < end),
        "This wait would exceed the Persistent deadline. Choose an earlier time or explain the limit to the user."
    );
    let condition = match args.get("for").filter(|v| !v.is_null()) {
        Some(_) => required(args, "for")?,
        None if !args["until"].is_null() => "timer",
        None => "any",
    };
    if condition == "timer" {
        ensure!(due.is_some(), "Specify seconds or until for a timer.");
    } else if due.is_none() || !matches!(condition, "any" | "job" | "child" | "answer") {
        ensure!(
            matching_work(db, r, condition, after)?,
            "No matching outstanding work. Use jobs to inspect completed work."
        );
    }
    let note = args["note"].as_str().and_then(|text| {
        let visible = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!visible.is_empty()).then(|| clip(&visible, 512))
    });
    Ok(json!({"waiting_for":condition,"until":due,"wait_note":note}))
}

pub fn register(db: &Connection, r: &Run, args: &Value) -> Result<Value> {
    let wait = plan(db, r, args, None)?;
    db.execute(
        "UPDATE runs SET wait_for=?,wake_at=? WHERE id=?",
        params![wait["waiting_for"].as_str(), wait["until"].as_i64(), r.id],
    )?;
    Ok(wait)
}

/// A background script can wait independently of the model. Its own cursor
/// advances through notifications without touching the chat's inbox state.
pub async fn background(
    app: &App,
    run: &Run,
    args: &Value,
    cursor: &mut i64,
    cancel: &CancellationToken,
) -> Result<Value> {
    let mut wait = plan(&app.db.lock(), run, args, Some(*cursor))?;
    let due = wait["until"].as_i64();
    let timer = wait["waiting_for"] == "timer";
    let events = if timer {
        Arc::new(Notify::new())
    } else {
        app.job_events.subscribe(&run.id)
    };
    let mut clock = app.power.subscribe();
    loop {
        // Subscribe before reading so a commit during the check cannot get lost.
        let changed = events.notified();
        // Inbox timers belong to the foreground chat and can expire earlier.
        let incoming = if timer {
            None
        } else {
            let db = app.db.lock();
            run.check(&db)?;
            db.query_row(
                "SELECT seq,kind,source FROM inbox WHERE run=?1 AND seq>?2
                 AND (kind != 'followup' OR json_extract(payload,'$.delivery') IS NOT 'after_turn')
                 AND (?3='any' OR ?3=kind OR ?3=source OR (?3='answer' AND kind='approval'))
                 ORDER BY seq LIMIT 1",
                params![run.id, *cursor, wait["waiting_for"].as_str()],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        };
        if let Some((seq, kind, source)) = incoming {
            *cursor = seq;
            wait["resumed_by"] = json!(kind);
            wait["source"] = json!(source);
            return Ok(wait);
        }
        let at = now();
        if due.is_some_and(|t| t <= at) {
            run.check(&app.db.lock())?;
            wait["resumed_by"] = json!("timer");
            return Ok(wait);
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("Cancelled"),
            _ = changed, if !timer => {},
            _ = clock.changed() => {},
            _ = tokio::time::sleep(Duration::from_secs(due.unwrap_or(at).abs_diff(at))), if due.is_some() => {},
        }
    }
}

/// Only a committed transition to waiting belongs in the timeline. An event
/// already waiting in the inbox skips this step entirely.
pub fn enter(db: &Connection, run: &str, note: Option<&str>) -> Result<()> {
    let state = one(
        db,
        "UPDATE runs SET status='waiting' WHERE id=?1
         RETURNING json_object('phase','waiting','wait_for',wait_for,'wake_at',wake_at,'wait_note',?2)",
        params![run, note],
    )?;
    let title = match s(&state["wait_for"]).split(':').next() {
        Some("job") => "Waiting for a command",
        Some("child") => "Waiting for an agent",
        Some("timer") => "Waiting for the timer",
        Some("answer") => "Waiting for your answer",
        Some("interface") => "Waiting for the Helix window",
        _ => "Waiting for an event",
    };
    event(db, run, "status", title, state)
}

/// A single run can go to sleep several times in the same revision. Bind the
/// button to the observed wait, so a delayed click cannot end a later one.
pub fn checked_wait(db: &Connection, args: &Value) -> Result<(Run, i64)> {
    let run = Run::get(db, required(args, "run")?)?;
    let wait = args["wait_id"].as_i64().context("Missing wait ID")?;
    ensure!(
        run.parent.is_none()
            && run.status == "waiting"
            && args["revision"] == run.revision
            && args["account"] == run.account
            && (!run.scheduled || helix_calendar::current(db, &run.id, now())?)
            && db.query_row(
                "SELECT coalesce(max(id), 0) = ?3 FROM events WHERE run=?1 AND revision=?2
                 AND kind='status' AND json_extract(data,'$.phase')='waiting'",
                params![run.id, run.revision, wait],
                |row| row.get::<_, bool>(0)
            )?,
        "This task is no longer in the same wait."
    );
    Ok((run, wait))
}

pub fn wake(db: &Connection, args: &Value, request: &str) -> Result<Value> {
    let (run, wait) = checked_wait(db, args)?;
    notify(
        db,
        &run.id,
        &format!("wake:{request}"),
        "wake",
        &json!({"wait_id":wait,"actual":now(),"reason":"The user chose Wake. Continue now. Background work may still be in progress."}),
    )?;
    Ok(json!({}))
}

/// Record the wake at intake. A queued message withdrawn before intake can
/// restore a wait and must never leave a spurious wake in the history.
pub fn resume(db: &Connection, r: &Run, root: &Path, signal: &str) -> Result<()> {
    let last = rows(
        db,
        "SELECT json_array(id,json(data)) FROM events WHERE run=? AND kind='status'
         AND json_extract(data,'$.phase') IN ('waiting','resume','timer') ORDER BY id DESC LIMIT 1",
        [&r.id],
    )?;
    let Some(wait) = last.first().filter(|wait| wait[1]["phase"] == "waiting") else {
        return Ok(());
    };
    let (reason, text) = match signal {
        "job" => ("job", "Resumed after a command finished"),
        "child" => ("child", "Resumed after an agent finished"),
        "wake" => ("wake", "Resumed early"),
        "followup" | "steer" => ("message", "Resumed after your message"),
        "answer" => ("answer", "Resumed after your answer"),
        "approval" => ("approval", "Resumed after your decision"),
        "interface" => ("interface", "Resumed when Helix reconnected"),
        _ => return Ok(()),
    };
    let at = now();
    if let Some(until) = wait[1]["wake_at"].as_i64().filter(|due| *due > at) {
        r.history(db, root).signal(&format!("early:{}", wait[0]), &json!({
            "event":"early_resume", "reason":reason, "actual":at, "previous_deadline":until,
            "timer":"The previous timer ended early. Keep the owner's specified time for external actions unless they changed it. If that time still matters, call wait again with the original deadline."
        }))?;
    }
    event(
        db,
        &r.id,
        "status",
        text,
        json!({"phase":"resume","reason":reason,"actual":at}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_deadlines_honor_the_requested_zone() -> Result<()> {
        let midnight = chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")?.timestamp();
        let due = |zone: &str| wake_time(&json!({"until":"19:00","zone":zone}), midnight);
        assert_eq!(due("Europe/Kyiv")?, Some(midnight + 17 * 3600));
        assert_eq!(due("UTC")?, Some(midnight + 19 * 3600));
        assert!(due("Invalid/Zone").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn background_scripts_wake_only_for_their_committed_inbox() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let owner = app.job_events.subscribe(&run.id);
        let other = app.job_events.subscribe(&uuid());
        let mut owner_signal = std::pin::pin!(owner.notified());
        let mut other_signal = std::pin::pin!(other.notified());
        let mut task = std::task::Context::from_waker(std::task::Waker::noop());
        let send = |db: &Connection| notify(db, &run.id, "job:one", "job", &json!({}));
        let rolled_back: Result<()> = app.transaction(|db| {
            send(db)?;
            bail!("Rollback");
        });
        assert!(rolled_back.is_err());
        app.transaction(|db| event(db, &run.id, "commentary", "Progress", json!({})))?;
        assert!(owner_signal.as_mut().poll(&mut task).is_pending());
        app.transaction(send)?;
        assert!(owner_signal.as_mut().poll(&mut task).is_ready());
        assert!(other_signal.as_mut().poll(&mut task).is_pending());
        Ok(())
    }
}
