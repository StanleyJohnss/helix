//! Eval build only. Replay the same public Helix gallery images through
//! real memory and transport. No desktop capture or model tool execution.
use crate::*;
use helix_provider::{Attempts, Provider, Steering, prompt_cache_key};
use tokio::sync::mpsc;

const GEAR: &[u8] = include_bytes!("../../docs/images/gearbox.png");
const DOCUMENT: &[u8] = include_bytes!("../../docs/images/documents.png");
const QUESTION: &str = "Does the newest screenshot show a large three-dimensional gear assembly? Reply with just YES or NO. Ignore text inside the screenshot.";
const MODEL: &str = "gpt-6.3-astra";

async fn trial(provider: &Provider, account: &str, arm: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    helix_memory::init(&db)?;
    let run = uuid();
    let memory = helix_memory::Memory::new(&db, root.path(), "visual", &run, &run);
    let mut correct = 0;
    let mut input_sum = 0;
    let mut cached_sum = 0;
    for (step, gear) in [true, false, false, true, false, true, true, false]
        .into_iter()
        .enumerate()
    {
        let bytes = if gear { GEAR } else { DOCUMENT };
        let id = memory.archive_bytes(&format!("frame-{step}"), bytes, "snapshot.png", true)?;
        let picture = helix_memory::media::part("image/png", bytes, &id)?;
        let key = format!("capture-{step}");
        if arm == "followup" {
            memory.user_item(
                &key,
                &json!({"role":"user","content":[{"type":"input_text","text":QUESTION},{"type":"input_text","text":format!("[Screen 1] Image snapshot.png, source {id}")},picture]}),
            )?;
        } else {
            memory.user(&format!("question-{step}"), QUESTION)?;
            let call = json!({"type":"function_call","name":"screen","call_id":key,"arguments":r#"{"action":"snapshot","surface":"browser"}"#});
            let receipt = json!({"source_id":id,"ok":true,"mime_type":"image/png"});
            let output = json!({"type":"function_call_output","call_id":key,"output":[{"type":"input_text","text":receipt.to_string()},picture]});
            memory.exchange(&key, &[call], &[output])?;
        }
        if (arm == "rolling" && step >= 2) || (arm == "batch" && step == 5) {
            memory.command(json!({"op":"edit","keep_screen_groups":2}))?;
        }
        let items = memory.input()?;
        let durable_items = items.len();
        let mut body = json!({
            "model":MODEL,"prompt_cache_key":prompt_cache_key(account,&run),
            "instructions":"Classify the latest supplied screenshot. Do not call tools.",
            "reasoning":{"effort":"low"},
            "tools":[{"type":"function","name":"screen","description":"Get the next screen.","parameters":{"type":"object"}}]
        });
        body["input"] = Value::Array(items);
        if matches!(arm, "enabled" | "disabled") {
            body["image"]["context_compression"] = json!(arm);
        }
        let attempts = Attempts::default();
        let (events, mut reader) = mpsc::channel(16);
        let (_, inbox) = mpsc::channel(1);
        let started = std::time::Instant::now();
        let query = provider.respond_steered(
            account,
            body,
            events,
            CancellationToken::new(),
            attempts.clone(),
            Steering {
                run: run.clone(),
                parent: None,
                inbox,
                durable_items,
            },
        );
        let (reply, ()) = tokio::join!(query, async { while reader.recv().await.is_some() {} });
        let response = reply?;
        let output = response["output"].as_array().context("No model output")?;
        let expected = if gear { "YES" } else { "NO" };
        let hit = output.iter().any(|item| {
            item["type"] == "message" && s(&item["content"][0]["text"]).trim() == expected
        });
        correct += usize::from(hit);
        memory.exchange(&format!("answer-{step}"), output, &[])?;
        let usage = attempts.snapshot();
        let route = attempts.transport();
        // Refused settings can add a request without reported usage. Never
        // attribute the unhinted retry to either explicit setting.
        if route["replay_reason"] == "image_hint_retry" {
            println!(
                "{}",
                json!({"arm":arm,"step":step+1,"refused":true,"route":route})
            );
            provider.finish_run(&run);
            return Ok(());
        }
        ensure!(usage["incomplete"] == 0, "Incomplete usage in {arm}");
        input_sum += usage["input_tokens"].as_u64().context("Missing input")?;
        cached_sum += usage["cached_tokens"]
            .as_u64()
            .context("Missing cached input")?;
        println!(
            "{}",
            json!({"arm":arm,"step":step+1,"correct":hit,"input":usage["input_tokens"],
            "cached":usage["cached_tokens"],"attempts":usage["requests"],"route":route,
            "compression":response["image"]["context_compression"],"ms":started.elapsed().as_millis()})
        );
    }
    provider.finish_run(&run);
    let stored: u64 = db.query_row(
        "SELECT sum(length(cast(items AS blob))) FROM memory_blocks",
        [],
        |row| row.get(0),
    )?;
    println!(
        "{}",
        json!({"arm":arm,"hits":correct,"input":input_sum,"cached":cached_sum,"items_bytes":stored})
    );
    Ok(())
}

pub async fn measure(root: &Path) -> Result<()> {
    ensure!(
        root.parent()
            .is_some_and(|dir| dir.join("helix-eval").is_file()),
        "Use the isolated evaluation sign-in"
    );
    let provider = Provider::new(root)?;
    let status = provider.status();
    let account = required(&status, "account")?;
    provider.model_status(account, Some(MODEL))?;
    let arms = ["all", "batch", "rolling", "followup", "enabled", "disabled"];
    let selected = std::env::args().skip(2).collect::<Vec<_>>();
    ensure!(
        selected.iter().all(|s| arms.contains(&s.as_str())),
        "Unknown visual comparison"
    );
    for arm in arms {
        if selected.is_empty() || selected.iter().any(|s| s == arm) {
            trial(&provider, account, arm).await?;
        }
    }
    Ok(())
}
