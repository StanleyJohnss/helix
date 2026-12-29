//! Live evaluation only. One isolated Helix service, managed sign-in and
//! conversation at a time. Stdin is a sequence of JSON commands, not a shell.
use crate::*;
use helix_provider::app_server::{Capabilities, MODEL, Server, Thread, media_parts};
use std::{fs, io::Write};
use tokio::io::{AsyncBufReadExt, BufReader};

const DRAFT: &str = "You can see attached images and hear attached audio directly. Video arrives as sampled, timestamped frames with optional audio. Don't report gaps or missing audio as observed.";
const GENERATE: &str = "Built-in image generation is available for illustrations and photos. Use code or artifacts for data charts and exact diagrams. Only describe or verify a generated image if you can see it.";

struct Chat {
    run: Run,
    thread: Thread,
}

fn start_run(app: &App, cwd: &Path) -> Result<Run> {
    app.transaction(|db| {
        let thread = chats::create(db, &Value::Null, "App-server evaluation")?;
        let id = uuid();
        db.execute(
            "INSERT INTO runs(id,thread,root_run,cwd,account,model,mode,effort,grants,status,started,budget,instructions)
            VALUES(?,?,?,?,?,?,'local','low','[]','running',?,2048,'')",
            params![id, thread["id"].as_str(), id, cwd.to_str(), "app-server-eval", MODEL, now()],
        )?;
        Run::get(db, &id)
    })
}

async fn start(
    app: &App,
    server: &mut Server,
    caps: &Capabilities,
    cwd: &Path,
    args: &Value,
) -> Result<Chat> {
    let r = start_run(app, cwd)?;
    let body = inference::request(&r, &app.db.lock(), app)?;
    let mut instructions = format!(
        "You are OpenAI GPT-6.3 Astra (model ID {MODEL}), running in Helix, an independent macOS app connected through the user's ChatGPT plan.\n\nFollow the user's instructions.\n\n{}",
        required(&body["input"][0], "content")?
    );
    if args["replace_base"] == true {
        instructions.push_str(
            "\nUse helix.workspace for project commands and file changes so Helix can track and undo them. Its Bash calls run in the working folder with the owner's normal access.",
        );
    }
    if args["draft"] == true {
        instructions.push_str("\n\n");
        ensure!(
            caps.audio && caps.image,
            "The media draft requires both audio and image input"
        );
        instructions.push_str(DRAFT);
        if caps.generation {
            instructions.push(' ');
            instructions.push_str(GENERATE);
        }
    }
    let functions: Vec<_> = body["tools"]
        .as_array()
        .context("Missing tools")?
        .iter()
        .filter(|v| v["type"] == "function")
        .map(|v| {
            json!({
                "type":"function", "name":v["name"], "description":v["description"],
                "inputSchema":v["parameters"]
            })
        })
        .collect();
    let tools = vec![json!({
        "type":"namespace", "name":"helix", "description":"Local tools provided by Helix.",
        "tools":functions
    })];
    let thread = server
        .start(cwd, &instructions, tools, args["replace_base"] == true)
        .await?;
    Ok(Chat { run: r, thread })
}

async fn tool(app: &App, run: &Run, p: Value, cancel: &CancellationToken) -> Result<Value> {
    let call = json!({
        "type":"function_call", "namespace":"helix", "call_id":required(&p,"callId")?,
        "name":required(&p,"tool")?, "arguments":p["arguments"].to_string()
    });
    let result = runtime::dynamic_call(app, run, call, cancel).await?;
    let mut parts = vec![];
    let mut success = true;
    match &result["output"] {
        Value::String(text) => {
            if let Ok(value) = serde_json::from_str::<Value>(text) {
                success = value.get("error").is_none();
            }
            parts.push(json!({"type":"inputText","text":text}));
        }
        Value::Array(items) => {
            for item in items {
                parts.push(match s(&item["type"]) {
                    "input_text" => json!({"type":"inputText","text":item["text"]}),
                    "input_image" => json!({"type":"inputImage","imageUrl":item["image_url"]}),
                    _ => bail!("Unsupported dynamic tool content"),
                });
            }
        }
        _ => bail!("Invalid tool output"),
    }
    Ok(json!({"success":success,"contentItems":parts}))
}

async fn message(
    app: &App,
    server: &mut Server,
    chat: &mut Chat,
    caps: &Capabilities,
    args: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let prompt = required(&args, "text")?;
    let mut input = vec![json!({"type":"text","text":prompt,"text_elements":[]})];
    if let Some(files) = args.get("files") {
        let helper = std::env::current_exe()?.with_file_name("helix-video");
        for file in files.as_array().context("Expected files")? {
            let path = PathBuf::from(file.as_str().context("Expected attachment path")?);
            let decoder = helper.clone();
            let parts =
                tokio::task::spawn_blocking(move || media_parts(&decoder, &path, 0., None, 2.))
                    .await??;
            for part in parts {
                ensure!(
                    caps.audio || part["type"] != "audio",
                    "Audio input not available"
                );
                ensure!(
                    caps.image || part["type"] != "image",
                    "Image input not available"
                );
                input.push(part);
            }
        }
    }
    let r = &chat.run;
    let key = uuid();
    app.transaction(|db| r.history(db, &app.root).user(&key, prompt))?;
    let mut calls = vec![];
    let reply = server
        .respond(&mut chat.thread, input, cancel, |params| {
            calls.push(params["tool"].clone());
            tool(app, r, params, cancel)
        })
        .await?;
    let mut images = Vec::new();
    for (n, png) in reply.images.iter().enumerate() {
        let path = r.cwd.join(format!("{key}-{n}.png"));
        let mut file = fs::File::create_new(&path)?;
        file.write_all(png)?;
        images.push(path);
    }
    app.transaction(|db| {
        let answer = json!({
            "type":"message", "role":"assistant",
            "content":[{"type":"output_text","text":reply.text}]
        });
        r.history(db, &app.root).exchange(&uuid(), &[answer], &[])?;
        Ok(())
    })?;
    Ok(json!({
        "text":reply.text,"images":images,"items":reply.items,"calls":calls,
        "usage":reply.usage,"first":reply.first
    }))
}

async fn drive(
    app: &App,
    server: &mut Server,
    exe: &Path,
    profile: &Path,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let caps = server.login().await?;
    println!(
        "{}",
        json!({"plan":caps.plan,"audio":caps.audio,"image":caps.image,"generation":caps.generation})
    );
    let mut chat: Option<Chat> = None;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        let line = tokio::select! {
            _=cancel.cancelled()=>bail!("Evaluation cancelled"),
            line=lines.next_line()=>line?,
        };
        let Some(line) = line else { break };
        let args: Value = serde_json::from_str(&line)?;
        let value = match s(&args["op"]) {
            "start" => {
                if let Some(old) = chat.take() {
                    app.transaction(|db| store::finish(db, &old.run.id, "completed", None))?;
                }
                chat = Some(start(app, server, &caps, cwd, &args).await?);
                json!({"started":true})
            }
            "restart" => {
                let current = chat.as_ref().context("Start a chat first")?;
                server.stop().await?;
                *server = Server::open(exe, profile, cwd).await?;
                let check = server.capabilities().await?;
                ensure!(
                    check.plan == caps.plan
                        && check.generation == caps.generation
                        && check.image == caps.image
                        && check.audio == caps.audio,
                    "Account capabilities changed"
                );
                server.resume(&current.thread).await?;
                json!({"resumed":true})
            }
            "turn" => {
                message(
                    app,
                    server,
                    chat.as_mut().context("Start a chat first")?,
                    &caps,
                    args,
                    cancel,
                )
                .await?
            }
            _ => bail!("Unknown evaluation command"),
        };
        println!("{value}");
    }
    if let Some(chat) = chat {
        app.transaction(|db| store::finish(db, &chat.run.id, "completed", None))?;
    }
    Ok(())
}

pub async fn run(root: &Path) -> Result<()> {
    let exe = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .context("Specify the app-server binary")?,
    )
    .canonicalize()?;
    let work = PathBuf::from(
        std::env::args_os()
            .nth(3)
            .context("Specify the evaluation working folder")?,
    )
    .canonicalize()?;
    ensure!(
        work.is_dir() && !work.starts_with(root),
        "Choose a working folder outside the evaluation service"
    );
    let profile = tempfile::tempdir_in(root)?;
    let app = Service::open(root.to_owned(), false).await?;
    let mut server = Server::open(&exe, profile.path(), &work).await?;
    let cancel = CancellationToken::new();
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let stop = cancel.clone();
    let watcher = tokio::spawn(async move {
        tokio::select! {_=terminate.recv()=>(),_=tokio::signal::ctrl_c()=>()}
        stop.cancel();
    });
    let result = drive(&app, &mut server, &exe, profile.path(), &work, &cancel).await;
    watcher.abort();
    app.shutdown.cancel();
    let logout = server.logout().await;
    server.stop().await?;
    logout.context("Failed to confirm evaluation sign-out")?;
    result
}
