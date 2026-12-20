//! In-chat waits belong to a run and never register a device wake or a new task.
use crate::*;

const MAX_WAIT: i64 = 365 * 86_400;

fn wake_time(args: &Value, at: i64) -> Result<Option<i64>> {
    let due = match (args.get("seconds"), args.get("until")) {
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
                helix_calendar::next_local(text, at)?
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
    Ok(db.query_row(
        "WITH work(kind,source) AS (
            SELECT 'job','job:'||id FROM jobs WHERE run=?1 AND revision=?2 AND status IN ('queued','running')
            UNION ALL SELECT 'child','child:'||id FROM runs WHERE parent=?1 AND status IN ('ready','running','paused','waiting')
            UNION ALL SELECT 'answer','question:'||id FROM questions WHERE run=?1 AND revision=?2 AND status='open'
            UNION ALL SELECT kind,source FROM inbox WHERE run=?1 AND NOT consumed
         ) SELECT EXISTS(SELECT 1 FROM work WHERE ?3='any' OR ?3=source OR ?3=kind
                        OR (?3='answer' AND kind='approval'))",
        params![r.id, r.revision, condition],
        |row| row.get(0),
    )?)
}

pub fn register(db: &Connection, r: &Run, args: &Value) -> Result<Value> {
    r.check(db)?;
    let at = now();
    let due = wake_time(args, at)?;
    ensure!(
        r.deadline.is_none_or(|end| due.unwrap_or(at) < end),
        "This wait would exceed the Persistent deadline. Choose an earlier time or explain the limit to the user."
    );
    let condition = match args.get("for") {
        Some(_) => required(args, "for")?,
        None if args.get("until").is_some() => "timer",
        None => "any",
    };
    if condition == "timer" {
        ensure!(due.is_some(), "Specify seconds or until for a timer.");
    } else if due.is_none() || !matches!(condition, "any" | "job" | "child" | "answer") {
        ensure!(
            outstanding(db, r, condition)?,
            "No matching outstanding work. Use jobs to inspect completed work."
        );
    }
    db.execute(
        "UPDATE runs SET wait_for=?,wake_at=? WHERE id=?",
        params![condition, due, r.id],
    )?;
    let note = args["note"].as_str().and_then(|text| {
        let visible = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!visible.is_empty()).then(|| clip(&visible, 512))
    });
    Ok(json!({"waiting_for":condition,"until":due,"wait_note":note}))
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

/// Record the wake at intake. A queued message withdrawn before intake can
/// restore a wait and must never leave a spurious wake in the history.
pub fn resume(db: &Connection, run: &str, signal: &str) -> Result<()> {
    let phase = find(
        db,
        "SELECT json_extract(data,'$.phase') FROM events WHERE run=? AND kind='status'
         AND json_extract(data,'$.phase') IN ('waiting','resume','timer') ORDER BY id DESC LIMIT 1",
        [run],
    )?;
    if phase.as_deref() != Some("waiting") {
        return Ok(());
    }
    let (reason, text) = match signal {
        "job" => ("job", "Resumed after a command finished"),
        "child" => ("child", "Resumed after an agent finished"),
        "followup" | "steer" => ("message", "Resumed after your message"),
        "answer" => ("answer", "Resumed after your answer"),
        "approval" => ("approval", "Resumed after your decision"),
        "interface" => ("interface", "Resumed when Helix reconnected"),
        _ => return Ok(()),
    };
    event(
        db,
        run,
        "status",
        text,
        json!({"phase":"resume","reason":reason,"actual":now()}),
    )
}
