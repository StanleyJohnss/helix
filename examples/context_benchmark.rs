//! Compare previews on a generated transcript. See docs/context-benchmark.md.
use std::{env, fs, path::PathBuf, time::Instant};

use anyhow::{Context, Result, ensure};
use helix_memory::{Memory, init};
use helix_provider::{Attempts, Provider};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const COMMAND: &str = "cat measurements.log";
const MODEL: &str = "gpt-6.3-astra";
const MIDDLE: &str = "Give latency_ms for coldStartup, settleQueue and finalFlush in that order.";
const EDGES: &str = "Give latency_ms for coldStartup and finalFlush in that order.";
const FORMAT: &str = "Reply with only a JSON array of numbers. Use null for unavailable values.";

fn transcript() -> String {
    (0..500)
        .map(|i| {
            let (step, ms) = match i {
                0 => ("coldStartup", 5701),
                248 => ("settleQueue", 8462),
                499 => ("finalFlush", 3279),
                _ => ("settleQueueLegacy", (i * 113 + 71) % 1000),
            };
            format!("sample={i:04} step={step} latency_ms={ms} status=ok\n")
        })
        .collect()
}

fn recall(memory: &Memory<'_>, source: &str, query: &str) -> Result<Value> {
    memory.command(json!({"op":"recall","id":source,"query":query,"limit":512}))
}

async fn answer(
    provider: &Provider,
    account: &str,
    memory: &Memory<'_>,
    source: &str,
    prompt: &str,
    preview: &str,
    attempts: &Attempts,
) -> Result<(Value, usize)> {
    let mut input = vec![
        json!({"role":"user","content":format!("{prompt} {FORMAT}")}),
        json!({"type":"function_call","namespace":"helix","name":"workspace","call_id":"log",
            "arguments":json!({"op":"bash","command":COMMAND}).to_string()}),
        json!({"type":"function_call_output","call_id":"log",
            "output":json!({"ok":true,"source_id":source,"preview":preview}).to_string()}),
    ];
    let mut recalls = 0;
    loop {
        let request = json!({
            "input":input,
            "model":MODEL,"reasoning":{"effort":"medium"},
            "instructions":"Read the synthetic measurements. The original transcript is available through memory.",
            "tools":[{"type":"function","name":"memory",
                "description":"One round available. Recall an excerpt around the first exact substring in the full transcript. For a step, search for 'step=NAME ' including the trailing space.",
                "parameters":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}}]
        });
        let (tx, mut rx) = mpsc::channel(8);
        let (response, ()) = tokio::join!(
            provider.respond_tracked(
                account,
                request,
                tx,
                CancellationToken::new(),
                attempts.clone()
            ),
            async { while rx.recv().await.is_some() {} }
        );
        let response = response?;
        let output = response["output"].as_array().context("No response items")?;
        let calls: Vec<_> = output
            .iter()
            .filter(|item| item["type"] == "function_call")
            .collect();
        if calls.is_empty() {
            let text: String = output
                .iter()
                .filter(|m| m["type"] == "message" && m["phase"] != "commentary")
                .flat_map(|m| m["content"].as_array().into_iter().flatten())
                .filter_map(|part| part["text"].as_str())
                .collect();
            return Ok((serde_json::from_str(&text).unwrap_or(Value::Null), recalls));
        }
        // One retrieval round in either arm. Keep the complete provider turn in order.
        if recalls > 0 {
            return Ok((Value::Null, recalls));
        }
        recalls = calls.len();
        input.extend_from_slice(output);
        for call in calls {
            ensure!(call["name"] == "memory", "Unexpected function");
            let args: Value =
                serde_json::from_str(call["arguments"].as_str().context("Missing arguments")?)?;
            let hit = recall(
                memory,
                source,
                args["query"].as_str().context("Missing query")?,
            )?;
            input.push(json!({"type":"function_call_output","call_id":call["call_id"],"output":hit.to_string()}));
        }
    }
}

// An eval build must never fall back to the desktop registration.
fn live_root(args: &[String]) -> Result<PathBuf> {
    let home = env::home_dir().context("No login home")?.canonicalize()?;
    match args {
        [] if !cfg!(feature = "eval") => {
            Ok(home.join("Library/Application Support/org.helix.desktop"))
        }
        [flag, folder] if flag == "--state" && cfg!(feature = "eval") => {
            let state = PathBuf::from(folder).canonicalize()?;
            ensure!(
                state.join("helix-eval").is_file(),
                "Expected an evaluation sign-in folder."
            );
            let root = state.join("data").canonicalize()?;
            ensure!(
                root.parent() == Some(state.as_path())
                    && !root.starts_with(home.join("Library"))
                    && !root.starts_with(home.join(".helix")),
                "Keep evaluation data apart from Helix."
            );
            Ok(root)
        }
        _ if cfg!(feature = "eval") => {
            anyhow::bail!("Use --live --state FOLDER with the eval build.")
        }
        _ => anyhow::bail!("Build with --features eval to use --state."),
    }
}

#[cfg(all(test, feature = "eval"))]
#[test]
fn eval_live_requires_a_separate_registration() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let args = ["--state".into(), folder.path().display().to_string()];
    let data = folder.path().join("data");
    fs::create_dir(&data)?;
    assert!(live_root(&[]).is_err());
    assert!(live_root(&args).is_err());
    fs::write(folder.path().join("helix-eval"), "")?;
    assert_eq!(live_root(&args)?, data.canonicalize()?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let provider = match args.as_slice() {
        [] => None,
        [mode, options @ ..] if mode == "--live" => {
            let root = live_root(options)?;
            ensure!(
                root.join("chatgpt/registrations.json").is_file(),
                "Connect ChatGPT in Helix first."
            );
            let provider = Provider::new(&root)?;
            let account = provider.status()["account"]
                .as_str()
                .context("Select a Helix account first.")?
                .to_owned();
            Some((provider, account))
        }
        _ => anyhow::bail!("Usage: context_benchmark [--live [--state FOLDER]]"),
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("measurements.log");
    fs::write(&path, transcript())?;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let memory = Memory::new(&db, dir.path(), "synthetic", "test", "benchmark");
    let mut passed = true;
    for (case, prompt, expected) in [
        ("middle", MIDDLE, json!([5701, 8462, 3279])),
        ("edges", EDGES, json!([5701, 3279])),
    ] {
        let selection = format!("{prompt} {FORMAT}\n{COMMAND}");
        let (file, selected) = memory.reserve_file()?.copy_command(&path, &selection)?;
        let baseline = file.preview()?;
        let adaptive = selected.as_deref().unwrap_or(&baseline);
        let source = file.finish(&memory, case, "bash", false)?;
        let found = recall(&memory, &source, "step=settleQueue ")?;
        ensure!(
            found["text"]
                .as_str()
                .unwrap_or_default()
                .contains("step=settleQueue latency_ms=8462")
        );
        for preview in [baseline.as_str(), adaptive] {
            ensure!(
                preview.contains("coldStartup latency_ms=5701")
                    && preview.contains("finalFlush latency_ms=3279")
            );
        }
        ensure!(!baseline.contains("settleQueue latency_ms=8462"));
        if case == "middle" {
            ensure!(adaptive.contains("settleQueue latency_ms=8462"));
        }
        let mut arms = [("head-tail", baseline.as_str()), ("adaptive", adaptive)];
        if case == "edges" {
            arms.reverse();
        }
        for (arm, preview) in arms {
            let mut row = json!({"case":case,"arm":arm,"preview_bytes":preview.len(),
                "middle_visible":preview.contains("settleQueue latency_ms=8462"),"live":provider.is_some()});
            if let Some((provider, account)) = &provider {
                let attempts = Attempts::default();
                let start = Instant::now();
                let answer = answer(
                    provider, account, &memory, &source, prompt, preview, &attempts,
                )
                .await;
                row["elapsed_ms"] = json!(start.elapsed().as_millis());
                row["usage"] = attempts.snapshot();
                row["model"] = json!(MODEL);
                row["effort"] = json!("medium");
                if let Ok((value, calls)) = &answer {
                    row["correct"] = json!(value == &expected);
                    row["recall_calls"] = json!(calls);
                }
                println!("{row}");
                passed &= answer?.0 == expected;
            } else {
                println!("{row}");
            }
        }
    }
    ensure!(
        passed,
        "At least one live answer did not match the exact JSON result."
    );
    Ok(())
}
