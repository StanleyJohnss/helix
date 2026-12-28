//! Detect repeated calls across consecutive turns of a run.
use crate::{
    commands,
    store::{Run, event, finish},
    tools,
};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Two fixed-size fingerprints are enough for both a single repeated turn
/// and an alternating pair. Commit them with the exchange, never on dispatch.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Repeats {
    prior: Option<[u8; 32]>,
    last: Option<[u8; 32]>,
    count: u32,
    polling: bool,
    last_polling: bool,
    noted: bool,
}

pub(super) enum Repeated {
    No,
    Note(u32),
    Stop(u32),
}

pub(crate) fn reset(db: &Connection, run: &str) -> Result<()> {
    db.execute("DELETE FROM run_repetitions WHERE run=?", [run])?;
    Ok(())
}

pub(super) fn observe(
    db: &Connection,
    r: &Run,
    calls: &[Observation],
    polling: bool,
) -> Result<Repeated> {
    let raw = crate::store::find(
        db,
        "SELECT state FROM run_repetitions WHERE run=? AND revision=?",
        rusqlite::params![r.id, r.revision],
    )?;
    let mut series: Repeats = raw
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let mut hash = Sha256::new();
    for call in calls {
        hash.update(call.digest);
    }
    let key = Some(hash.finalize().into());
    if key == series.prior {
        series.count += 1;
    } else {
        // The last two observations can start either pattern, including a
        // switch from AAA to ABAB. Carry over only their polling status.
        series.count = if series.last.is_some() { 2 } else { 1 };
        series.noted = false;
        series.polling = series.last_polling;
    }
    series.prior = series.last;
    series.last = key;
    series.last_polling = polling;
    series.polling |= polling;
    let (note, stop) = if series.polling {
        (10, 60)
    } else if series.last == series.prior {
        (3, 8)
    } else {
        (4, 8)
    };
    if series.count >= stop {
        reset(db, &r.id)?;
        return Ok(Repeated::Stop(series.count));
    }
    let warn = !series.noted && series.count >= note;
    series.noted |= warn;
    db.execute(
        "INSERT OR REPLACE INTO run_repetitions(run,revision,state) VALUES(?,?,?)",
        rusqlite::params![r.id, r.revision, serde_json::to_string(&series)?],
    )?;
    Ok(if warn {
        Repeated::Note(series.count)
    } else {
        Repeated::No
    })
}

/// Keep the normalized call identity for the loop check without retaining
/// tool payloads (including images) a second time for the whole turn.
#[derive(Debug, PartialEq)]
pub(super) struct Observation {
    digest: [u8; 32],
    pub(super) posted: bool,
}

pub(super) fn observation(name: &str, args: &str, result: &Value) -> Result<Observation> {
    let mut args: Value = serde_json::from_str(args).unwrap_or_else(|_| Value::String(args.into()));
    tools::strip_progress(name, &mut args);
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
    })
}

/// Pause a task that keeps repeating itself, so the owner can decide. An agent
/// fails instead: its lead gets the reason and can reassign the work.
pub(super) fn stop_repeating(
    db: &Connection,
    r: &Run,
    root: &Path,
    turn: &str,
    count: u32,
) -> Result<()> {
    if r.parent.is_some() {
        let reason =
            format!("Stopped: the same tool calls and results repeated over {count} turns.");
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
            "Paused: the same tool calls and results repeated over {count} turns. Resume to let Helix try another approach, or stop the task."
        ),
        json!({}),
    )
}
