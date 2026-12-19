//! A deterministic check of what evidence reaches a subsequent provider call.
//! No live generation, model grades or provider cache measurements are implied.

use std::fs;

use anyhow::{Context, Result, ensure};
use helix_memory::{Memory, init};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::tempdir;

const GUARD: &str = "Keep the public API unchanged.";
const CORRECTION: &str =
    "Use the corrected multiplier from the original calibration log, not the initial estimate.";
const TARGET: &str = "station Ω calibration multiplier=";
const EXPECTED: i64 = 17;

fn main() -> Result<()> {
    for arm in ["compact", "archive", "archive + working memory"] {
        println!("{}", experiment(arm)?);
    }
    Ok(())
}

fn experiment(arm: &str) -> Result<Value> {
    let dir = tempdir()?;
    let database = dir.path().join("service.sqlite");
    let active = dir.path().join("reading.txt");
    let original = dir.path().join("once.log");
    let db = Connection::open(&database)?;
    init(&db)?;
    let memory = Memory::new(&db, dir.path(), "test-project", "chat", "before");
    fs::write(&active, "3")?;
    memory.user("goal", &format!("Find the scaled reading. {GUARD}"))?;
    let mut log = "ordinary sample\n".repeat(12_000);
    log.push_str(&format!("{TARGET}{EXPECTED}\n"));
    log.push_str(&"ordinary sample\n".repeat(10_000));
    fs::write(&original, &log)?;
    let id = memory.archive_file("source", &original, "calibration", true)?;
    fs::remove_file(&original)?;
    let call = json!({"type":"function_call","call_id":"once","name":"bash","arguments":"{}"});
    let result = json!({"type":"function_call_output","call_id":"once","output":log});
    let block = memory.exchange("calibrate", &[call], &[result])?;
    let selected = arm == "archive + working memory";
    if selected {
        memory.command(
            json!({"op":"edit","hide":[block],"note":"Early hypothesis: multiply by 2."}),
        )?;
        ensure!(!json!(memory.input()?).to_string().contains(TARGET));
    }
    for n in 0..120 {
        if n == 60 {
            memory.user("correction", CORRECTION)?;
            fs::write(&active, "11")?;
            if selected {
                let checkout = memory.checkout()?;
                fs::write(
                    checkout.path().join("memory.md"),
                    "Early estimate disproved. Check the current file again.",
                )?;
                memory.apply(&checkout)?;
                memory.command(
                    json!({"op":"edit","evidence":[{"id":id,"start":12001,"end":12001}]}),
                )?;
                memory.command(json!({"op":"edit","note":"Testing reversibility."}))?;
                memory.command(json!({"op":"undo"}))?;
                ensure!(
                    memory.command(json!({"op":"index"}))?["note"]
                        .as_str()
                        .unwrap()
                        .contains("disproved")
                );
            }
        }
        let call = json!({"type":"function_call","call_id":format!("step{n}"),"name":"bash","arguments":"{}"});
        let output = json!({"type":"function_call_output","call_id":format!("step{n}"),"output":format!("Independent result {n}")});
        memory.exchange(&format!("independent{n}"), &[call], &[output])?;
    }
    memory.command(json!({"op":"compact"}))?;
    drop(db);

    let db = Connection::open(database)?;
    init(&db)?;
    let memory = Memory::new(&db, dir.path(), "test-project", "chat", "after");
    memory.user("decision", "What is the corrected value now?")?;
    let input = json!(memory.input()?).to_string();
    ensure!(
        input.contains(GUARD) && input.contains(CORRECTION) && !input.contains("ordinary sample")
    );
    let mut retrievals = 0;
    if arm == "archive" {
        let search = memory.command(json!({"op":"search","query":TARGET}))?;
        let hit = search["matches"]
            .as_array()
            .context("Search unavailable.")?
            .iter()
            .find(|hit| hit["id"] == id)
            .context("Expected calibration line.")?;
        let exact = memory
            .command(json!({"op":"read","id":hit["id"],"start":hit["line"],"end":hit["line"]}))?;
        memory.signal("evidence", &exact)?;
        retrievals += 2;
    }
    let reading = fs::read_to_string(&active)?.parse::<i64>()?;
    memory.signal("observed", &json!({"new_reading":reading}))?;
    let request = json!(memory.input()?).to_string();
    let factor = request.split_once(TARGET).and_then(|(_, right)| {
        right
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<i64>()
            .ok()
    });
    let calculated = factor.map(|n| n * reading);
    ensure!(reading == 11);
    if arm == "compact" {
        ensure!(calculated.is_none());
    } else {
        ensure!(factor == Some(EXPECTED) && calculated == Some(187));
    }
    Ok(json!({
        "arm":arm,"observed_factor":factor,"computed":calculated,"fresh_reading":reading,
        "retained_user_constraints":true,"recovery_calls":retrievals,"request_bytes":request.len()
    }))
}
