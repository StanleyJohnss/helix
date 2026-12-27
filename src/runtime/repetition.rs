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

/// Consecutive turns that made the same calls and got the same results. Kept
/// in memory only: a wait, a pause or a restart starts over.
#[derive(Default)]
pub(super) struct Repeats {
    last: Vec<[u8; 32]>,
    pub(super) count: u32,
    noted: bool,
    polling: bool,
}

pub(super) enum Repeated {
    No,
    Note,
    Stop,
}

impl Repeats {
    pub(super) fn observe(&mut self, calls: &[Observation], polling: bool) -> Repeated {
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
pub(super) struct Observation {
    digest: [u8; 32],
    pub(super) posted: bool,
    step: &'static str,
}

pub(super) fn observation(name: &str, args: &str, result: &Value) -> Result<Observation> {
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

/// Pause a task that keeps repeating itself, so the owner can decide. An agent
/// fails instead: its lead gets the reason and can reassign the work.
pub(super) fn stop_repeating(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::s;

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
}
