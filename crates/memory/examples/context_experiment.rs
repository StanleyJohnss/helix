//! Scripted local replay. Measures the final Responses input array in JSON bytes.
//! No live model, provider cache, token counts or billing estimates are involved.

use anyhow::{Context, Result, ensure};
use helix_memory::{Memory, collect, init};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::tempdir;

const TURNS: usize = 2_000;
const HIDDEN: usize = 1_750;
const BATCHES: usize = 4;
const PROBES: usize = 100;

fn sample(turn: usize, sensor: usize) -> String {
    let mv = (turn * 37 + sensor) % 4096;
    format!("station={turn:04} sensor={sensor:02} voltage={mv} mV\n")
}

fn populate(memory: &Memory<'_>) -> Result<()> {
    for turn in 0..TURNS {
        let command = format!("cat station-{turn}.log");
        let text = format!("Check station {turn}. Leave the logs unchanged.");
        memory.user(&format!("question:{turn}"), &text)?;
        let log: String = (0..40).map(|sensor| sample(turn, sensor)).collect();
        let source = memory.archive_bytes(&format!("log:{turn}"), log.as_bytes(), "bash", false)?;
        let args = json!({"op":"bash","command":command});
        let call = json!({"type":"function_call","name":"workspace",
            "arguments":args.to_string(),"call_id":format!("call-{turn}")});
        let data = json!({"source_id":source,"ok":true,"exit_code":0,"preview":log});
        let result = json!({"type":"function_call_output","call_id":call["call_id"],
            "output":data.to_string()});
        memory.exchange(&format!("turn:{turn}"), &[call], &[result])?;
    }
    Ok(())
}

fn outputs(memory: &Memory<'_>) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    let mut before = Value::Null;
    loop {
        let mut page = memory.command(json!({"op":"plan","before":before}))?;
        rows.append(page["outputs"].as_array_mut().context("Missing outputs")?);
        before = page["next"].take();
        if before.is_null() {
            break;
        }
        ensure!(rows.len() < TURNS, "Unexpected extra page");
    }
    ensure!(rows.len() == TURNS, "Incomplete output index");
    rows.reverse();
    Ok(rows)
}

fn main() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("service.sqlite");
    let mut db = Connection::open(&path)?;
    let tx = db.transaction()?;
    init(&tx)?;
    let memory = Memory::new(&tx, dir.path(), "project", "chat", "before");
    populate(&memory)?;
    let original = memory.input()?;
    let rows = outputs(&memory)?;
    let hidden: Vec<_> = rows[..HIDDEN].iter().map(|row| &row["id"]).collect();
    for (base, batch) in hidden.chunks(HIDDEN.div_ceil(BATCHES)).enumerate() {
        memory.command(json!({"op":"edit","base":base,"hide":batch}))?;
    }
    tx.commit()?;
    drop(db);

    let db = Connection::open(path)?;
    init(&db)?;
    collect(&db, dir.path())?;
    let memory = Memory::new(&db, dir.path(), "project", "chat", "after");
    let masked = memory.input()?;
    ensure!(original.len() == TURNS * 3 && masked.len() == original.len());
    for (turn, (raw, now)) in original.chunks(3).zip(masked.chunks(3)).enumerate() {
        ensure!(now[0]["role"] == "user" && now[..2] == raw[..2]);
        ensure!(now[1]["type"] == "function_call" && now[2]["type"] == "function_call_output");
        ensure!(
            now[1]["call_id"] == format!("call-{turn}") && now[2]["call_id"] == now[1]["call_id"]
        );
        let data: Value =
            serde_json::from_str(raw[2]["output"].as_str().context("Missing result")?)?;
        ensure!(data["source_id"] == rows[turn]["source_id"]);
        ensure!(
            data["preview"]
                .as_str()
                .context("Missing preview")?
                .contains(&sample(turn, 20))
        );
        if turn < HIDDEN {
            let marker = now[2]["output"].as_str().context("Missing marker")?;
            ensure!(!marker.is_empty() && !marker.contains("voltage="));
        } else {
            ensure!(now[2] == raw[2]);
        }
    }

    for probe in 0..PROBES {
        let turn = probe * HIDDEN / PROBES;
        let hit = memory.command(json!({"op":"recall","id":rows[turn]["source_id"],
            "query":"sensor=20","limit":128}))?;
        ensure!(
            hit["text"]
                .as_str()
                .context("Missing excerpt")?
                .contains(&sample(turn, 20))
        );
    }
    memory.command(json!({"op":"edit","base":BATCHES,"show":hidden}))?;
    ensure!(memory.input()? == original, "Restored input differs");
    let full_bytes = serde_json::to_vec(&original)?.len();
    let masked_bytes = serde_json::to_vec(&masked)?.len();
    ensure!(masked_bytes < full_bytes);
    println!(
        "{}",
        json!({
            "scripted_turns":TURNS,"hidden_outputs":HIDDEN,"batches":BATCHES,
            "archive_recalls":PROBES,"exact_restore":true,
            "original_input_bytes":full_bytes,"masked_input_bytes":masked_bytes
        })
    );
    Ok(())
}
