//! Compiled only for tests. Responses enter exactly the same coordinator as server SSE.
use crate::*;
use tokio::sync::mpsc;

pub fn profiles() -> Value {
    let account = json!({"id":"fixture","label":"Local test account","connected":true,"plan_enabled":true,"usage_limited":false});
    let capabilities =
        json!({"chat":"Not tested","web_search":"Not tested","persistent":"Not tested"});
    let levels = ["low", "medium", "high", "xhigh", "max"];
    json!({"provider":{"account":"fixture","label":"Local test account","connected":true,"plan_enabled":true,
        "limits":{"account":"fixture","observed_at":now(),"windows":[
            {"period":"fiveHours","remaining":73,"used":27,"resets_at":now()+11340,"observed_at":now()},
            {"period":"weekly","remaining":84,"used":16,"resets_at":now()+190800,"observed_at":now()}]},
        "effort_levels":levels,"default_effort":"high","persistent_available":true,
        "usage_limited":false,"accounts":[account],"model":"gpt-6.3-astra","models":[
            {"slug":"gpt-6.3-astra","display_name":"GPT-6.3 Astra","effort_levels":levels,
             "default_effort":"high","persistent_available":true,
             "speed_tiers":[{"id":"priority","name":"Fast","note":""}],"capabilities":capabilities},
            {"slug":"fixture-mini","display_name":"Fixture Mini","effort_levels":["minimal","low","high"],
             "default_effort":"low","persistent_available":false,"speed_tiers":[],"context_window":128000,"capabilities":capabilities},
            {"slug":"gpt-6.2-astra","display_name":"GPT-6.2 Astra","effort_levels":levels,
             "default_effort":"high","persistent_available":true,
             "speed_tiers":[{"id":"priority","name":"Fast","note":"1.5x speed, more usage"},
                 {"id":"ultrafast","name":"Ultrafast","note":""}],"capabilities":capabilities}],
        "capabilities":capabilities},
        "gmail":{"configured":true,"connected":true,"account":"test@example.invalid","access":"modify"}})
}

/// Sign-ins to loopback servers only. They stay in memory, and the page is
/// fetched and followed here instead of in a browser.
pub fn sign_ins(root: &Path) -> Arc<helix_extensions::SignIns> {
    helix_extensions::SignIns::with(
        root,
        Arc::new(helix_extensions::oauth::Memory::default()),
        |page| {
            let page = page.to_string();
            ensure!(
                page.starts_with("http://127.0.0.1:"),
                "The isolated test build signs in to local servers only."
            );
            tokio::spawn(async move {
                let reply = fetch(&page).await?;
                let next = reply
                    .lines()
                    .find_map(|line| line.strip_prefix("Location: http://127.0.0.1:"))
                    .context("Missing redirect")?;
                fetch(&format!("http://127.0.0.1:{next}")).await
            });
            Ok(())
        },
    )
}

async fn fetch(url: &str) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (host, path) = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .context("Invalid fixture address")?;
    let mut stream = tokio::net::TcpStream::connect(host).await?;
    let request = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await?;
    Ok(reply)
}

pub fn mail(
    account: &str,
    id: &str,
    request: &Value,
    begin_write: impl Fn() -> Result<()>,
) -> Result<Value> {
    ensure!(
        account == "test@example.invalid",
        "Test mailbox unavailable"
    );
    match s(&request["action"]) {
        "search" => Ok(
            json!({"messages":[{"id":"message-1","subject":"Morning count","snippet":"17 new items"}]}),
        ),
        "send" => {
            ensure!(
                request["to"]
                    .as_array()
                    .is_some_and(|recipients| !recipients.is_empty()),
                "Missing recipient."
            );
            begin_write()?;
            Err(helix_gmail::unknown_write(anyhow::anyhow!(
                "Fixture lost the reply after accepting {id}"
            )))
        }
        "modify" | "draft_create" | "trash" => {
            begin_write()?;
            Ok(json!({"id":id, "ok":true}))
        }
        "reconcile" => Ok(json!({"state":"sent","retry_allowed":false})),
        _ => bail!("Unsupported fixture action"),
    }
}

/// Save the exact request body when HELIX_PAYLOAD_DUMP names a folder.
/// scripts/payload_audit.py compares consecutive bodies of the same run.
#[cfg(feature = "fixture")]
pub fn dump(run: &str, turn: i64, kind: &str, request: &Value) -> Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let Some(folder) = std::env::var_os("HELIX_PAYLOAD_DUMP") else {
        return Ok(());
    };
    let model = request["model"].as_str().unwrap_or("gpt-6.3-astra");
    let tiers: Vec<Value> = ["priority", "ultrafast"]
        .map(|id| json!({"id":id,"name":id}))
        .into();
    let catalog =
        json!({"slug":model,"display_name":model,"visibility":"list","service_tiers":tiers});
    let body = helix_provider::wire(request.clone(), &catalog)?;
    let name = format!(
        "{:015}-{:04}",
        chrono::Utc::now().timestamp_millis(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let folder = Path::new(&folder);
    std::fs::write(folder.join(format!("{name}.body")), body)?;
    // Written last, so a reader never sees a half-written body.
    std::fs::write(
        folder.join(format!("{name}.json")),
        json!({"run":run,"turn":turn,"kind":kind}).to_string(),
    )?;
    Ok(())
}

fn call(tool: &str, args: Value) -> Value {
    json!({"type":"function_call","namespace":"helix","call_id":uuid(),"name":tool,"arguments":args.to_string()})
}

fn message(text: &str, phase: &str) -> Value {
    json!({"type":"message","role":"assistant","phase":phase,"content":[{"type":"output_text","text":text,"annotations":[]}]})
}

/// A local stand-in for one mailbox check. Tests and the fixture app list
/// messages in `fixture-mail.json`, and `match` stands for the Gmail search.
pub fn new_mail(app: &App, cursor: Option<&Value>, at: i64) -> Result<helix_gmail::NewMail> {
    let raw = std::fs::read(app.root.join("fixture-mail.json")).unwrap_or(b"[]".into());
    if raw == b"\"signed out\"" {
        bail!(helix_gmail::SignInRequired);
    }
    let messages: Vec<Value> = serde_json::from_slice(&raw)?;
    let seen = cursor.map_or(messages.len(), |c| c["at"].as_u64().unwrap_or(0) as usize);
    let items: Vec<Value> = messages[seen.min(messages.len())..]
        .iter()
        .filter(|message| message["match"] != false)
        .map(|m| json!({"id":m["id"],"from":m["from"],"subject":m["subject"],"received":at}))
        .collect();
    Ok(helix_gmail::NewMail {
        cursor: json!({"at":messages.len()}),
        moved: cursor.is_none() || seen != messages.len(),
        count: items.len(),
        items,
    })
}

fn objects() -> Vec<Value> {
    let help = artifact::help();
    ["chart", "diagram", "simulation", "mockup"]
        .iter()
        .zip(["Distance by day", "Source map", "Growth over time", "Trip preview"])
        .map(|(kind, title)| call("artifact", json!({"type":kind,"title":title,"description":format!("Interactive {kind} with sample data."),"data":help[*kind]})))
        .collect()
}

pub async fn response(
    app: &App,
    r: &Run,
    sender: mpsc::Sender<Value>,
    public: bool,
    request: &Value,
) -> Result<Value> {
    #[cfg(feature = "fixture")]
    dump(
        &r.id,
        r.turns,
        if public { "search" } else { "model" },
        request,
    )?;
    const SAMPLE: &str = "Check the five startup times with another agent.";
    const ASSIGNMENT: &str = "Verify the median startup time in the sample.";
    let prompt = find(
        &app.db.lock(),
        "SELECT text FROM events WHERE run=? AND (kind='user' OR
         (kind='activity' AND (text=? OR text LIKE 'fixture:%') AND json_extract(data,'$.tool')='agent')) ORDER BY id LIMIT 1",
        params![r.id, ASSIGNMENT],
    )?
    .unwrap_or_default();
    let mut output = vec![];
    let mut usage =
        json!({"input_tokens":100,"output_tokens":22,"input_tokens_details":{"cached_tokens":40}});
    if public {
        let topic = required(&request["input"][0], "content")?;
        ensure!(
            request["input"] == json!([{"role":"user","content":topic}]),
            "Unexpected private context in web search"
        );
        let mut source = message(
            "The public fixture uses a separate query. Example source",
            "commentary",
        );
        source["content"][0]["annotations"] = json!([{"type":"url_citation","url":"https://example.org/","title":"Example source","start_index":42,"end_index":56}]);
        if prompt == "Web history" {
            let links = [
                (
                    "https://doc.rust-lang.org/book/",
                    "The Rust Programming Language",
                ),
                ("https://doc.rust-lang.org/cargo/", "The Cargo Book"),
                ("https://doc.rust-lang.org/std/", "Standard Library"),
                ("https://docs.rs/tokio/", "Tokio runtime"),
                ("https://docs.rs/rusqlite/", "SQLite in Rust"),
                (
                    "https://developer.apple.com/documentation/appkit",
                    "AppKit reference",
                ),
                (
                    "https://developer.apple.com/documentation/swiftui",
                    "SwiftUI overview",
                ),
                (
                    "https://developer.apple.com/documentation/webkit",
                    "WebKit documentation",
                ),
                (
                    "https://developer.apple.com/documentation/security",
                    "Keychain Services",
                ),
                ("https://doc.rust-lang.org/rustc/", "The rustc book"),
                ("https://docs.rs/serde/", "Serde guide"),
                ("https://tokio.rs/tokio/tutorial/spawning", "Spawning tasks"),
                (
                    "https://developer.apple.com/documentation/xcode",
                    "Build settings",
                ),
                (
                    "https://developer.apple.com/documentation/servicemanagement",
                    "Login items",
                ),
            ]
            .map(|(url, title)| json!({"url":url,"title":title,"type":"url"}));
            output.push(json!({"type":"web_search_call","status":"completed","action":{"type":"search","query":format!("{topic} native desktop frameworks, build tools and project dependencies"),"sources":links}}));
            output.push(json!({"type":"web_search_call","status":"completed","action":{"type":"search","query":"AppKit, SwiftUI and WebKit integration on macOS","sources":&links[5..8]}}));
            source = message(
                "The sample references include AppKit, SwiftUI and WebKit.",
                "commentary",
            );
            source["content"][0]["annotations"] = json!([{"type":"url_citation","url":links[5]["url"],"title":links[5]["title"],"start_index":30,"end_index":36}]);
        } else {
            output.push(json!({"type":"web_search_call","status":"completed","action":{"type":"search","query":topic,"sources":[{"type":"url","url":"https://example.org/"}]}}));
        }
        output.push(source);
    } else if prompt == "Web history" && r.turns == 0 {
        output.push(message(
            "I’ll check the local toolchain and collect the relevant references.",
            "commentary",
        ));
        for command in [
            "uname -m",
            "sw_vers -productVersion",
            "printf 'Rust service and native macOS interface'",
        ] {
            output.push(call("workspace", json!({"op":"bash","command":command})));
        }
        output.push(call(
            "research",
            json!({"query":"Rust and AppKit on macOS"}),
        ));
    } else if prompt == "Web history" {
        output.push(message("The sample references cover the Rust service and the [AppKit interface](https://developer.apple.com/documentation/appkit).", "final_answer"));
    } else if prompt == SAMPLE {
        match r.turns {
            0 => {
                output.push(message("I’ll save the five sample times and have a second agent check the median.", "commentary"));
                output.push(call("workspace", json!({"op":"bash","command":"printf '%s\\n' 638 662 644 691 659 > timings.txt"})));
            }
            1 => {
                output.push(call("agent", json!({"task":ASSIGNMENT,"files":["timings.txt"]})));
                output.push(call("workspace", json!({"op":"bash","command":"wc -l timings.txt","background":true})));
                output.push(call("wait", json!({"for":"child"})));
            }
            _ => output.push(message("## Startup time\n\nThe median for the five sample runs is **659 ms**.\n\n| Metric | Time |\n|:---|---:|\n| Fastest | 638 ms |\n| Median | **659 ms** |\n| Slowest | 691 ms |\n\nThe fastest and slowest runs are 53 ms apart.", "final_answer")),
        }
    } else if prompt == ASSIGNMENT && r.parent.is_some() {
        if r.turns == 0 {
            output.push(message(
                "I’ll sort the numbers in `timings.txt` and check the middle value.",
                "commentary",
            ));
            output.push(call(
                "workspace",
                json!({"op":"bash","command":"sort -n timings.txt | sed -n '3p'"}),
            ));
        } else {
            output.push(message("The middle value is **659 ms**.\n\nSorted values in milliseconds\n\n```text\n638  644  659  662  691\n```", "final_answer"));
        }
    } else if prompt == "Command history" {
        let commands: &[&str] = match r.turns {
            0 => {
                output.push(message("I’ll collect the timings from the last five runs and check the sample before calculating the median.", "commentary"));
                &[
                    "printf '%s\\n' 'trial,elapsed_ms' '1,638' '2,662' '3,644' '4,691' '5,659' | tee timings.csv",
                    "awk -F, 'NR > 1 {print $2}' timings.csv | sort -n > elapsed.txt",
                    "test \"$(wc -l < elapsed.txt)\" -eq 5",
                    "awk 'NR == 3 {print $1 \" ms\"}' elapsed.txt",
                    "awk 'NR == 1 {print \"Fastest: \" $1 \" ms\"} END {print \"Slowest: \" $1 \" ms\"}' elapsed.txt",
                ]
            }
            1 => {
                output.push(message("All five runs finished in less than a second. I’ll check the source rows against the sorted file.", "commentary"));
                &[
                    "cat timings.csv",
                    "rg '659' timings.csv",
                    "rg '659' elapsed.txt",
                    "wc -l timings.csv",
                    "sort -nc elapsed.txt",
                ]
            }
            _ => {
                output.push(message("The median in this sample is **659 ms**. The five measurements range from 638 to 691 ms.", "final_answer"));
                &[]
            }
        };
        for command in commands {
            output.push(call("workspace", json!({"op":"bash","command":command})));
        }
    } else if let Some(script) = prompt.strip_prefix("fixture:") {
        let sequence: Value = serde_json::from_str(script)?;
        for item in sequence[r.turns as usize].as_array().into_iter().flatten() {
            // Lose the connection this many times before the turn succeeds.
            if let Some(times) = item["drop"].as_i64() {
                let failed: i64 = app.db.lock().query_row(
                    "SELECT count(*) FROM requests WHERE run=? AND status='failed'",
                    [&r.id],
                    |row| row.get(0),
                )?;
                if failed < times {
                    if item["midway"] == true {
                        sender
                            .send(json!({"type":"response.output_text.delta","output_index":0,"delta":"Partial"}))
                            .await?;
                    }
                    return Err(helix_provider::lost_connection(item["midway"] == true));
                }
            } else if let Some(reported) = item.get("usage") {
                usage = reported.clone();
            } else if let Some(text) = item.as_str() {
                output.push(message(text, "final_answer"));
            } else if matches!(s(&item["type"]), media::METADATA | media::READ) {
                let mut call = item.clone();
                if call["video_id"].is_null() {
                    let video = request["input"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|i| i["content"].as_array().into_iter().flatten())
                        .find(|part| part["type"] == "input_video_reference")
                        .context("Expected an attached video")?;
                    call["video_id"] = video["video_id"].clone();
                }
                output.push(call);
            } else if matches!(
                s(&item["type"]),
                "message" | "reasoning" | "web_search_call"
            ) {
                // One entry stands for many, so a long turn needs no long prompt.
                let times = item["repeat"].as_u64().unwrap_or(1) as usize;
                output.extend(std::iter::repeat_n(item.clone(), times));
            } else {
                output.push(call(required(item, "name")?, item["args"].clone()));
            }
        }
        if output.is_empty() {
            output.push(message("Fixture complete.", "final_answer"));
        }
    } else if r.turns == 0 && matches!(prompt.as_str(), "Load test" | "Cancel test") {
        let command = if prompt == "Load test" {
            "sleep 0.4; /usr/bin/awk 'BEGIN { for(i=1;i<=5000;i++) print \"Archived diagnostic line\",i }'"
        } else {
            "sleep 60"
        };
        output.push(call(
            "workspace",
            json!({"op":"bash","command":command,"background":true}),
        ));
        output.push(call("wait", json!({"for":"job"})));
    } else if r.turns == 0 && prompt == "Morning briefing" {
        output.push(message(
            "I’ll check the independent sources while you choose a period.",
            "commentary",
        ));
        output.push(call("ask", json!({"questions":[{"id":"range","title":"Which period should I compare?","options":["Last 7 days","Last 30 days"]},{"id":"focus","title":"Anything to highlight?"}]})));
        output.push(call("workspace", json!({"op":"bash","command":"printf 'Source 1: 17\\nSource 2: 11\\n' > observations.txt; cat observations.txt"})));
        output.push(call(
            "gmail",
            json!({"action":"search","q":"subject:Morning"}),
        ));
        output.push(call(
            "research",
            json!({"query":"Recent news from primary sources"}),
        ));
        output.extend(objects());
        output.push(call("wait", json!({"for":"answer"})));
    } else if prompt == "Morning briefing"
        && find(
            &app.db.lock(),
            "SELECT id FROM questions WHERE run=? AND status='open' LIMIT 1",
            [&r.id],
        )?
        .is_some()
    {
        output.push(call("wait", json!({"for":"answer"})));
    } else if r.turns == 0 && (r.parent.is_some() || prompt == "Try the local workspace.") {
        output.push(message(
            "I’ll run a short check in this project.",
            "commentary",
        ));
        output.push(call(
            "workspace",
            json!({"op":"bash","command":"printf 'Hello from Helix\\n'"}),
        ));
    } else {
        let text = if prompt == "Morning briefing" {
            let answer = find(&app.db.lock(), "SELECT text FROM events WHERE run=? AND kind='answer' AND json_extract(data,'$.answers.range') IS NOT NULL ORDER BY id DESC LIMIT 1", [&r.id])?.unwrap_or_default();
            format!(
                "**Morning briefing**\n\n{answer}\n\nThe two sample sources report 17 and 11 items, a difference of 6. No email was sent."
            )
        } else {
            "The local check is complete.\n\n```bash\nprintf 'Hello from Helix\\n'\n```".to_owned()
        };
        output.push(message(&text, "final_answer"));
    }
    if r.mode == "persistent" && r.deadline.is_none() && !public {
        output.push(json!({"type":"reasoning_deadline","deadline":(chrono::Utc::now()+chrono::Duration::hours(24)).to_rfc3339()}));
    }
    for (i, item) in output.iter().enumerate() {
        sender
            .send(json!({"type":"response.output_item.added","output_index":i,"item":item}))
            .await?;
        if item["type"] == "reasoning" {
            for (index, part) in item["summary"].as_array().into_iter().flatten().enumerate() {
                if part["type"] != "summary_text" {
                    continue;
                }
                for word in s(&part["text"]).split_inclusive(' ') {
                    sender
                        .send(json!({"type":"response.reasoning_summary_text.delta",
                        "output_index":i,"summary_index":index,"delta":word}))
                        .await?;
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            }
        } else if let Some(text) = item["content"][0]["text"].as_str() {
            for word in text.split_inclusive(' ') {
                sender
                    .send(
                        json!({"type":"response.output_text.delta","output_index":i,"delta":word}),
                    )
                    .await?;
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
        sender
            .send(json!({"type":"response.output_item.done","output_index":i,"item":item}))
            .await?;
    }
    Ok(json!({"output":output,"usage":usage}))
}
