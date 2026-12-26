//! Counterbalanced replay of a growing working note. See docs/context-benchmark.md.
use std::{env, path::PathBuf, time::Instant};

use anyhow::{Context, Result, ensure};
use helix_memory::{Memory, init};
use helix_provider::{Attempts, Provider};
use rusqlite::Connection;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const MODEL: &str = "gpt-6.3-astra";

fn reading(station: u32) -> u32 {
    (station * 4177 + 8321) % 90001
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (stations, args) = match args.split_first() {
        Some((flag, rest)) if flag == "--large" => (1024, rest),
        _ => (256, args.as_slice()),
    };
    let live = match args {
        [] => None,
        [flag, path] if flag == "--live" => {
            let root = PathBuf::from(path);
            ensure!(
                root.join("helix-eval").is_file(),
                "Use the signed-in eval folder."
            );
            let provider = Provider::new(&root.join("data"))?;
            let status = provider.status();
            let account = status["account"]
                .as_str()
                .context("Sign in with eval.py first.")?;
            Some((provider, account.to_owned()))
        }
        _ => anyhow::bail!("Usage: note_benchmark [--large] [--live EVAL_FOLDER]"),
    };
    let mut passed = true;
    for (arm, anchored) in [false, true, true, false].into_iter().enumerate() {
        let dir = tempfile::tempdir()?;
        let db = Connection::open_in_memory()?;
        init(&db)?;
        let memory = Memory::new(&db, dir.path(), "synthetic", "chat", "run");
        // Separate the four prefixes while keeping the task and data identical.
        let label = if stations == 256 {
            format!("Trial {arm}")
        } else {
            format!("Trial {arm} of {stations} stations")
        };
        memory.user(
            "case",
            &format!("{label}. Use the working note as the measurement sheet. Reply to each question with one bare integer."),
        )?;
        let mut note: String = (1..=stations)
            .map(|n| format!("station {n:03} measured {} units\n", reading(n)))
            .collect();
        memory.command(json!({"op":"edit","note":note}))?;
        let mut previous = vec![];
        for (step, station) in [75, 203, 75, 12].into_iter().enumerate() {
            if step == 2 {
                note.push_str("Correction: replace station 075 with 42991 units.");
                memory.command(json!({"op":"edit","note":note}))?;
            }
            let expected = if step == 2 { 42991 } else { reading(station) };
            memory.user(
                &format!("q{step}"),
                &format!("Latest reading for station {station:03}?"),
            )?;
            let input = memory.input_with_anchors(anchored)?;
            let encoded = serde_json::to_vec(&input)?;
            let common = encoded
                .iter()
                .zip(&previous)
                .take_while(|(a, b)| a == b)
                .count();
            if anchored && step > 0 {
                ensure!(common + 1 == previous.len(), "Lost anchored prefix");
            }
            let mut row = json!({"stations":stations,"arm":arm,"anchored":anchored,"step":step,"input_bytes":encoded.len(),
                "common_bytes":common,"prior_bytes":previous.len(),"live":live.is_some()});
            previous = encoded;
            let output = if let Some((provider, account)) = &live {
                let request = json!({"model":MODEL,"reasoning":{"effort":"medium"},"input":input,
                    "instructions":"Read the synthetic station measurements. A later correction takes precedence."});
                let attempts = Attempts::default();
                let (tx, mut rx) = mpsc::channel(8);
                let start = Instant::now();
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
                row["usage"] = attempts.snapshot();
                row["elapsed_ms"] = json!(start.elapsed().as_millis());
                let response = response.inspect_err(|_| println!("{row}"))?;
                let out = response["output"]
                    .as_array()
                    .context("Missing model output")?;
                let text: String = out
                    .iter()
                    .filter(|i| i["type"] == "message" && i["phase"] != "commentary")
                    .flat_map(|i| i["content"].as_array().into_iter().flatten())
                    .filter_map(|part| part["text"].as_str())
                    .collect();
                let correct = text.trim().parse::<u32>() == Ok(expected);
                passed &= correct;
                row["correct"] = json!(correct);
                out.clone()
            } else {
                vec![json!({"role":"assistant","content":expected.to_string()})]
            };
            memory.exchange(&format!("answer{step}"), &output, &[])?;
            println!("{row}");
        }
    }
    ensure!(passed, "At least one reading was incorrect");
    Ok(())
}
