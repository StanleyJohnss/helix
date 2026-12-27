//! Search a full page of archived tools and estimate a scattered context edit.
use crate::{Memory, init};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::hint::black_box;

#[path = "harness.rs"]
mod harness;

#[test]
#[ignore = "run with scripts/bench.sh"]
fn history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let memory = Memory::new(&db, dir.path(), "project", "chat", "run");
    memory.user("goal", "Summarize the builds.")?;
    let mut chosen = Vec::new();
    let mut target = String::new();
    for step in 0..480 {
        let id = format!("build-{step}");
        let preview = format!("build={step:04}\n{}", "sample log line\n".repeat(256));
        let result = json!({"ok":true, "exit_code":0, "preview":preview}).to_string();
        let block = memory.exchange(
            &id,
            &[json!({"type":"function_call","name":"workspace","call_id":id,"arguments":"{}"})],
            &[json!({"type":"function_call_output","call_id":id,"output":result})],
        )?;
        if step == 17 {
            target = block;
        }
        if step % 30 == 0 {
            let plan = memory.command(json!({"op":"plan"}))?;
            chosen.push(plan["outputs"][0]["id"].clone());
        }
    }

    let query = json!({"op":"search","query":"build=0017"});
    let search = || memory.command(black_box(query.clone()));
    let results = search()?;
    assert_eq!(results["searched_blocks"], 480);
    assert_eq!(results["matches"].as_array().unwrap().len(), 1);
    assert_eq!(results["matches"][0]["id"], target);
    harness::measure("memory.search.480_exchanges", 1, search)?;

    let selection = json!({"hide":chosen});
    let plan = || memory.plan(black_box(&selection), &Value::Null, None);
    assert_eq!(plan()?["preview"]["count"], 16);
    harness::measure("memory.selection.16_of_480", 4, plan)
}
