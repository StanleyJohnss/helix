use crate::*;
use std::fs;
use std::time::Instant;

fn tool(name: &str, description: &str) -> Value {
    json!({"type":"function","name":name,"description":description,"strict":false,
        "parameters":{"type":"object","properties":{},"additionalProperties":true}})
}

pub fn definitions(r: &Run) -> Vec<Value> {
    let mut list = vec![
        tool("help", "Pass {name} for one tool's fields and constraints."),
        tool(
            "ask",
            "Nonblocking. {questions:[{id,title,options?:[string]}]}. First option recommended. Do not treat a receipt as permission.",
        ),
        tool(
            "memory",
            "Read sources or revise context. {op:index|search|read|edit|undo|restore|compact|history|stats}. See help.",
        ),
        tool(
            "artifact",
            "Place an interactive chart, diagram, simulation or mockup inline. See help for manifest.",
        ),
        tool(
            "wait",
            "Sleep until an outstanding event or deadline. {for?:any|job|child|answer|job:ID|child:ID,seconds?:integer}.",
        ),
        tool(
            "jobs",
            "List owned work, send stdin or a signal. {job?:ID,stdin?,eof?,signal?:INT|TERM|KILL}.",
        ),
    ];
    if r.parent.is_none() {
        list.push(tool("agent", "Delegate a parallel scoped subtask to Astra. {task,files?:[relative paths],budget?:integer}. Isolated workspace."));
    }
    if r.parent.is_none() && !r.scheduled && !r.standalone() {
        list.push(tool("schedule", "Propose a scheduled task only on request. See help. After approval submit {approval:question_id}."));
    }
    if r.has("search") {
        list.push(tool("research", "Use web search for the user's public topic. {focus?:overview|primary|latest|cross_check}. Only the authorized topic goes out, never this chat."));
    }
    if r.has("workspace") {
        list.push(tool("workspace", "Sandboxed project commands. {op:bash|code|patch|image|wait_file,command?,script?,patch?,path?,background?:bool}."));
    }
    if r.has("extensions") {
        list.push(tool(
            "extensions",
            "Configured local MCP and Skills. Start with {op:catalog}.",
        ));
    }
    if r.has("gmail") {
        list.push(tool("gmail", "Use the assigned Gmail account. See help. Submit mutations once. After approval invoke {approval:question_id}."));
    }
    if ["mac", "browser", "personal"].iter().any(|v| r.has(v)) {
        list.push(tool("screen", "Visible browser, attached tab or Mac app. See help. Repeat a requested step only after target approval."));
    }
    list
}

pub fn title(name: &str, a: &Value) -> &'static str {
    match name {
        "workspace" => match s(&a["op"]) {
            "bash" => "Running a command",
            "code" => "Executing Code Mode",
            "patch" => "Applying a patch",
            "image" => "Inspecting an image",
            "wait_file" => "Watching for a file",
            _ => "Workspace",
        },
        "gmail" => "Gmail",
        "research" => "Searching the web",
        "schedule" => "Scheduling a task",
        "memory" => "Working with saved context",
        "agent" => "Starting an agent",
        "ask" => "Asking a question",
        "screen" => {
            if a["surface"] == "mac" {
                "Mac app"
            } else {
                "Browser"
            }
        }
        "artifact" => "Creating an interactive view",
        "extensions" => "Loading an extension",
        "jobs" => "Checking background work",
        "wait" => "Waiting for an event",
        _ => "Loading tool details",
    }
}

pub async fn execute(
    app: &App,
    r: &Run,
    id: &str,
    name: &str,
    a: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    r.check(&app.db.lock())?;
    ensure!(a.is_object(), "Tool arguments must be a JSON object");
    ensure!(
        definitions(r).iter().any(|t| t["name"] == name),
        "Tool unavailable in this task"
    );
    match name {
        "help" => Ok(match required(&a, "name")? {
            "workspace" => helix_worker::help(),
            "memory" => helix_memory::help(),
            "gmail" => helix_gmail::help(),
            "schedule" => json!({"fields":"{title,prompt,date:YYYY-MM-DD,time:HH:MM,zone:IANA,repeat:once|daily|weekdays|weekly,grants?:string[],wake?:bool,topic?:public string}. Your account, mode and project are fixed. Never include private data in the public topic. On approval invoke schedule with only the approval question ID."}),
            "artifact" => artifact::help(),
            "screen" => serde_json::from_str(include_str!("../macos/Browser/help.json"))?,
            "extensions" => helix_extensions::help(),
            "agent" => json!({"task":"explicit assignment for a child run","files":"optional list of up to 32 ordinary project files for an isolated copy, up to 16 MiB total","budget":"1 to 100 model decisions, default 24","results":"Use wait for the child event. Child work never modifies the original workspace."}),
            _ => json!(definitions(r)),
        }),
        "research" => research::search(app, r, cancel, s(&a["focus"])).await,
        "ask" => app.transaction(|db| Ok(json!({"accepted":true,"question":ask(db,r,&a["questions"],None)?}))),
        "memory" => app.transaction(|db| {
            r.check(db)?;
            if a["op"] == "stats" {
                return inference::context_state(db, r, &app.root);
            }
            r.history(db, &app.root).command(a)
        }),
        "artifact" => app.transaction(|db| {
            r.check(db)?;
            let manifest = artifact::manifest(&a)?;
            db.execute("INSERT INTO artifacts(id,run,revision,manifest) VALUES(?,?,1,?)", params![id, r.id, manifest.to_string()])?;
            event(db, &r.id, "artifact", s(&a["title"]), json!({"artifact_id":id,"revision":1}))?;
            Ok(json!({"artifact_id":id,"revision":1}))
        }),
        "wait" => app.transaction(|db| {
            r.check(db)?;
            let condition = a["for"].as_str().unwrap_or("any");
            let deadline = a.get("seconds").map(|v| v.as_i64().filter(|n| (1..=31_536_000).contains(n)).context("Set seconds between 1 and 31536000")).transpose()?.map(|seconds| now() + seconds);
            let possible = rows(
                db,
                "SELECT json_quote('job:'||id) FROM jobs WHERE run=?1 AND status IN ('queued','running')
                UNION ALL SELECT json_quote('child:'||id) FROM runs WHERE parent=?1 AND status IN ('ready','running','paused','waiting')
                UNION ALL SELECT json_quote('question:'||id) FROM questions WHERE run=?1 AND status='open'
                UNION ALL SELECT json_quote(source) FROM inbox WHERE run=?1 AND NOT consumed",
                [&r.id],
            )?;
            let available = possible.iter().any(|v| condition == "any" || condition == s(v) || s(v).split(':').next() == Some(if condition == "answer" { "question" } else { condition }));
            ensure!(deadline.is_some() || available, "No matching outstanding work. Use jobs to inspect completed work.");
            db.execute("UPDATE runs SET wait_for=?,wake_at=? WHERE id=?", params![condition, deadline, r.id])?;
            Ok(json!({"waiting_for":condition,"until":deadline}))
        }),
        "jobs" => {
            if let Some(job) = a["job"].as_str() {
                ensure!(app.jobs.lock().contains_key(&format!("{}:{job}", r.id)), "Job not running or not owned");
                return app.worker.control(job, a.clone()).await;
            }
            let db = app.db.lock();
            Ok(json!({
                "jobs":rows(&db,"SELECT json_object('id',id,'status',status,'result',json(result)) FROM jobs WHERE run=? ORDER BY rowid DESC LIMIT 30",[&r.id])?,
                "agents":rows(&db,"SELECT json_object('id',id,'status',status,'turns',turns,'budget',budget) FROM runs WHERE parent=?",[&r.id])?,
                "open_questions":rows(&db,"SELECT json_quote(id) FROM questions WHERE run=? AND status='open'",[&r.id])?,
                "turns_left":r.budget-r.turns,"deadline":r.deadline,"now":now()
            }))
        }
        "agent" => spawn_child(app, r, id, &a),
        "workspace" => {
            if a["background"] == true || a["op"] == "wait_file" || a["interactive"] == true {
                ensure!(a["op"] != "image", "View images in the foreground");
                start_job(app, r, id, a)
            } else {
                work(app, r, id, a, cancel, false).await
            }
        }
        "extensions" => {
            let _permit = app.processes.acquire().await?;
            r.check(&app.db.lock())?;
            helix_extensions::execute(&app.root, &r.cwd, a, cancel.clone()).await
        }
        "schedule" => schedule(app, r, id, a),
        "gmail" => mail(app, r, id, a, cancel).await,
        "screen" => screen(app, r, id, a, cancel).await,
        _ => bail!("Unknown tool"),
    }
}

fn spawn_child(app: &App, parent: &Run, id: &str, args: &Value) -> Result<Value> {
    let task = required(args, "task")?;
    ensure!(task.len() <= 65536, "Subtask is too large");
    let budget = args["budget"].as_i64().unwrap_or(24);
    ensure!(
        (1..=100).contains(&budget),
        "Choose a budget between 1 and 100 requests"
    );
    let cwd = app.root.join("children").join(id);
    let files = args["files"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    ensure!(
        files.len() <= 32 && (files.is_empty() || parent.has("workspace")),
        "Choose up to 32 granted project files"
    );
    let mut copy = Vec::new();
    let mut total = 0;
    for file in files {
        let rel = Path::new(s(file));
        ensure!(rel.components().all(|c| matches!(c,std::path::Component::Normal(n) if n.to_str().is_some_and(|s|!s.starts_with('.') && !s.eq_ignore_ascii_case("archive")))), "Choose a relative project file");
        let file = parent.cwd.join(rel);
        ensure!(
            file.canonicalize()? == file && file.is_file(),
            "Not a regular project file"
        );
        let name = rel
            .file_name()
            .context("Missing file name")?
            .to_string_lossy()
            .to_lowercase();
        ensure!(
            !name.starts_with("id_")
                && !["pem", "key", "p12", "pfx", "keychain", "keychain-db"]
                    .contains(&name.rsplit('.').next().unwrap_or_default()),
            "Cannot share private keys"
        );
        let bytes = super::commands::read_local(&file, 16 * 1024 * 1024)?;
        total += bytes.len();
        ensure!(total <= 16 * 1024 * 1024, "Child inputs exceed 16 MiB");
        copy.push((cwd.join(rel), bytes));
    }
    fs::create_dir_all(app.root.join("children"))?;
    fs::create_dir(&cwd)?;
    let grants = if parent.has("workspace") {
        json!(["workspace"])
    } else {
        json!([])
    };
    let result = (|| {
        for (dest, data) in copy {
            fs::create_dir_all(dest.parent().context("Invalid child path")?)?;
            fs::write(dest, data)?;
        }
        app.transaction(|db| {
            parent.check(db)?;
            let count: i64 = db.query_row("SELECT count(*) FROM runs WHERE parent=? AND status IN ('running','ready','waiting','paused')", [&parent.id], |row| row.get(0))?;
            ensure!(count < 20, "Wait for a child agent before starting another");
            db.execute(
                "INSERT INTO runs(id,thread,parent,root_run,cwd,account,mode,effort,grants,status,started,budget,instructions,scheduled) VALUES(?,?,?,?,?,?,?,?,?,'ready',?,?,?,?)",
                params![id, parent.thread, parent.id, parent.id, cwd.to_str(), parent.account, parent.mode, parent.effort, grants.to_string(), now(), budget, parent.instructions, parent.scheduled],
            )?;
            let child = Run::get(db, id)?;
            let task = helix_memory::redact(task);
            child.history(db, &app.root).assignment(&parent.id, &task, files)?;
            event(db, id, "activity", &task, json!({"tool":"agent","parent":parent.id}))?;
            Ok(json!({"child":id,"budget":budget,"workspace":"isolated"}))
        })
    })();
    if result.is_ok() {
        app.dispatch.notify_one();
    } else {
        // This unpublished directory was created exclusively by this call.
        let _ = fs::remove_dir_all(&cwd);
    }
    result
}

fn start_job(app: &App, r: &Run, id: &str, args: Value) -> Result<Value> {
    app.transaction(|db| {
        r.check(db)?;
        let count: i64 = db.query_row(
            "SELECT count(*) FROM jobs WHERE run=? AND status IN ('queued','running')",
            [&r.id],
            |row| row.get(0),
        )?;
        ensure!(count < 32, "Too many pending jobs");
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,?,?,'queued',?)",
            params![id, r.id, r.revision, args.to_string(), now()],
        )?;
        event(
            db,
            &r.id,
            "job",
            "Background job queued",
            json!({"job":id,"tool":args["op"],"status":"running"}),
        )?;
        Ok(())
    })?;
    let token = app.shutdown.child_token();
    let key = format!("{}:{id}", r.id);
    app.jobs.lock().insert(key.clone(), token.clone());
    let (app, run, job) = (app.clone(), r.clone(), id.to_owned());
    tokio::spawn(async move {
        let start = Instant::now();
        let mut data = work(&app, &run, &job, args, &token, true)
            .await
            .unwrap_or_else(|e| json!({"error":helix_memory::redact(&e.to_string())}));
        data["job"] = json!(job);
        data["duration_ms"] = json!(start.elapsed().as_millis());
        let done = app.transaction(|db| {
            let state = Run::get(db, &run.id)?;
            // A service stop interrupts a job, but its owner still needs that event on restart.
            let interrupted = app.shutdown.is_cancelled() && state.status != "cancelled";
            let status = if interrupted {
                data["error"] =
                    json!("Interrupted by service shutdown. Inspect results before retrying.");
                "interrupted"
            } else if token.is_cancelled() {
                "cancelled"
            } else if data["ok"] == true {
                "completed"
            } else {
                "failed"
            };
            data["status"] = json!(match status {
                "completed" => "success",
                "cancelled" => "cancelled",
                _ => "failed",
            });
            // Keep one preview in the inbox. The timeline calls the same field output.
            let mut timeline = data.clone();
            if let Some(preview) = timeline
                .as_object_mut()
                .and_then(|object| object.remove("preview"))
            {
                timeline["output"] = preview;
            }
            db.execute(
                "UPDATE jobs SET result=?,status=?,args='{}' WHERE id=?",
                params![data.to_string(), status, job],
            )?;
            event(
                db,
                &run.id,
                "job",
                &format!("Background job {status}"),
                timeline,
            )?;
            if run.revision == state.revision && (!token.is_cancelled() || interrupted) {
                notify(db, &run.id, &format!("job:{job}"), "job", &data)?;
            }
            Ok(())
        });
        if done.is_err() {
            eprintln!("Unable to record a background result");
        }
        app.jobs.lock().remove(&key);
        app.dispatch.notify_one();
    });
    Ok(json!({"job":id,"status":"queued"}))
}

async fn work(
    app: &App,
    r: &Run,
    id: &str,
    args: Value,
    cancel: &CancellationToken,
    background: bool,
) -> Result<Value> {
    let _permit = tokio::select! {
        _ = cancel.cancelled() => bail!("Cancelled"),
        permit = app.processes.acquire() => permit?,
    };
    let _cpu = if args["op"] == "code" {
        Some(app.cpu.acquire().await?)
    } else {
        None
    };
    let notes = app.transaction(|db| {
        if background {
            let state = Run::get(db, &r.id)?;
            ensure!(
                state.revision == r.revision
                    && matches!(state.status.as_str(), "running" | "waiting" | "ready"),
                "Job is no longer current"
            );
            db.execute("UPDATE jobs SET status='running' WHERE id=?", [id])?;
        } else {
            r.check(db)?;
        }
        if args["op"] == "bash" || args["op"] == "code" {
            Ok(Some(r.history(db, &app.root).checkout()?))
        } else {
            Ok(None)
        }
    })?;
    let worker = if let Some(notes) = &notes {
        app.worker.with_context_dir(notes.path())?
    } else {
        app.worker.clone()
    };
    let worker = if matches!(args["op"].as_str(), Some("bash" | "code")) {
        scratch::worker(app, &r.id, &worker)?
    } else {
        worker
    };
    let spool = app.root.join("spool");
    fs::create_dir_all(&spool)?;
    let path = spool.join(id);
    let result = worker
        .execute(id, &r.cwd, &path, args.clone(), cancel.clone())
        .await;
    let saved = app.transaction(|db| {
        let state = Run::get(db, &r.id)?;
        let history = r.history(db, &app.root);
        let mut data =
            result.unwrap_or_else(|e| json!({"error":helix_memory::redact(&e.to_string())}));
        if path.is_file() {
            if args["op"] == "image" && data["ok"] == true {
                let bytes = fs::read(&path)?;
                data["source_id"] = json!(history.archive_bytes(id, &bytes, "Image", true)?);
                data["image_base64"] = json!(STANDARD.encode(bytes));
            } else {
                let owner = Run::get(db, &r.root_run)?;
                let shared = owner.has("workspace")
                    && owner.grants.iter().all(|g| g == "workspace")
                    && !owner.scheduled;
                let source = history.archive_file(id, &path, s(&args["op"]), shared)?;
                data["source_id"] = json!(source);
                data["preview"] = json!(history.preview(&source)?);
            }
        }
        if let Some(notes) = notes
            && !cancel.is_cancelled()
            && state.revision == r.revision
        {
            match history.apply(&notes) {
                Ok(change) => {
                    if change["changed"] == true {
                        data["memory"] = change;
                    }
                }
                Err(e) => data["memory_error"] = json!(e.to_string()),
            }
        }
        Ok(data)
    });
    if saved.is_ok() {
        let _ = fs::remove_file(path);
    }
    saved
}

fn approval(
    db: &Connection,
    r: &Run,
    target: &str,
    description: &str,
    request: &Value,
) -> Result<Value> {
    r.check_effect(db)?;
    let mut existing = rows(
        db,
        "SELECT json_quote(id) FROM questions WHERE run=? AND revision=? AND status='open' AND json_extract(approval,'$.target')=?",
        params![r.id, r.revision, target],
    )?;
    let id = if let Some(id) = existing.pop() {
        s(&id).to_owned()
    } else {
        let data = json!({"target":target,"request":request});
        ask(
            db,
            r,
            &json!([{"id":"decision","title":description,"options":["Decline","Approve"]}]),
            Some(&data),
        )?
    };
    Ok(
        json!({"pending_approval":true,"question":id,"note":"Wait for the user's explicit answer. Continue independent work."}),
    )
}

fn intent(db: &Connection, r: &Run, id: &str, account: &str, request: &Value) -> Result<()> {
    r.check_effect(db)?;
    db.execute(
        "INSERT INTO effects(id,run,revision,account,request,status) VALUES(?,?,?,?,?,'executing')",
        params![id, r.id, r.revision, account, request.to_string()],
    )?;
    Ok(())
}

fn confirmed(app: &App, r: &Run, id: &str, result: Result<Value>) -> Result<Value> {
    app.transaction(|db| {
        let uncertain = result.is_err()
            || result.as_ref().is_ok_and(|v| {
                v["outcome_unknown"] == true
                    || v["outcome_unknown"]
                        .as_array()
                        .is_some_and(|items| !items.is_empty())
            });
        let confirmation = result.as_ref().ok().map(|v| {
            json!({"id":v["id"],"thread_id":v["thread_id"],"ok":v["ok"],"partial":v["partial"]})
                .to_string()
        });
        db.execute(
            "UPDATE effects SET status=?,confirmation=? WHERE id=?",
            params![
                if uncertain { "unknown" } else { "confirmed" },
                confirmation,
                id
            ],
        )?;
        if uncertain {
            event_once(
                db,
                &r.id,
                "error",
                "Outcome unknown. Check the external result before retrying.",
                json!({"operation_id":id}),
                Some(&format!("unknown:{id}")),
            )?;
        }
        Ok(())
    })?;
    result.map_err(|e| {
        anyhow::anyhow!("Outcome unknown for {id}. Verify the result before retrying. {e}")
    })
}

// Approval and dispatch may be separated by a restart or a second chat.
// Never disclose another chat's private operation ID or recipients.
fn blocked_mail(db: &Connection, r: &Run, account: &str, args: &Value) -> Result<Option<Value>> {
    let prior = rows(
        db,
        "SELECT json_array(id,status,run) FROM effects
        WHERE account=?1 AND request=?2 AND (run=?3 OR status IN ('executing','unknown'))
        ORDER BY rowid DESC LIMIT 1",
        params![account, args.to_string(), r.id],
    )?;
    Ok(prior.first().map(|row| {
        let same_owner = row[2] == r.id;
        json!({"operation_id":same_owner.then_some(&row[0]),"state":row[1],"retry_allowed":false,
             "note":"An earlier action already has a recorded intent. Verify the original outcome before repeating it."})
    }))
}

async fn mail(app: &App, r: &Run, id: &str, a: Value, cancel: &CancellationToken) -> Result<Value> {
    let account = r
        .gmail
        .as_deref()
        .context("Gmail not enabled for this run")?;
    let mutation = a.get("approval").is_some() || helix_gmail::is_mutation(&a);
    let request = if let Some(question) = a["approval"].as_str() {
        app.transaction(|db| {
            let grant = one(
                db,
                "SELECT json_extract(q.approval,'$.request') FROM grants g JOIN questions q ON q.id=g.question
                WHERE g.question=? AND g.run=? AND g.revision=? AND g.target LIKE 'gmail:%'",
                params![question, r.id, r.revision],
            )
            .context("Approval is missing, expired or already used.")?;
            ensure!(blocked_mail(db, r, account, &grant)?.is_none(), "Already submitted. Verify the original result in Gmail first.");
            db.execute("DELETE FROM grants WHERE question=?", [question])?;
            intent(db, r, id, account, &grant)?;
            Ok(grant)
        })?
    } else if mutation {
        let target = format!("gmail:{}", digest(format!("{account}:{a}")));
        let description = format!(
            "Allow this Gmail action for {account}?\n{}",
            serde_json::to_string_pretty(&a)?
        );
        ensure!(
            description.len() <= 24000,
            "Use a smaller message or selection so the full request can be reviewed."
        );
        return app.transaction(|db| {
            if let Some(prior) = blocked_mail(db, r, account, &a)? {
                return Ok(prior);
            }
            approval(db, r, &target, &description, &a)
        });
    } else {
        a
    };
    let result = if let Some(g) = &app.gmail {
        g.execute(account, id, request.clone(), cancel.clone())
            .await
    } else {
        #[cfg(any(feature = "fixture", test))]
        {
            fixture::mail(app, account, id, &request)
        }
        #[cfg(not(any(feature = "fixture", test)))]
        bail!("Gmail unavailable")
    };
    if mutation {
        return confirmed(app, r, id, result);
    }
    if request["action"] == "reconcile" && result.as_ref().is_ok_and(|v| v["state"] == "sent") {
        app.transaction(|db| {
            db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE account=? AND id=? AND status='unknown'", params![json!({"reconciled":true}).to_string(), account, required(&request, "operation_id")?])?;
            Ok(())
        })?;
    }
    result
}

async fn screen(
    app: &App,
    r: &Run,
    id: &str,
    a: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let surface = required(&a, "surface")?;
    ensure!(
        matches!(surface, "browser" | "mac" | "personal") && r.has(surface),
        "This control surface is not enabled"
    );
    let action = required(&a, "action")?;
    let scope = if action == "handoff" || (action == "status" && surface == "mac") {
        String::new()
    } else if surface == "mac" {
        required(&a, "bundle")?.to_owned()
    } else if matches!(action, "handoff" | "tabs" | "disconnect") {
        String::new()
    } else {
        let url = url::Url::parse(required(
            &a,
            if action == "open" { "url" } else { "origin" },
        )?)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none(),
            "Supply a website origin without credentials"
        );
        url.origin().ascii_serialization()
    };
    if !app.broker.available()
        && app.transaction(|db| {
            r.check_effect(db)?;
            if app.broker.available() {
                return Ok(false);
            }
            db.execute(
                "INSERT OR REPLACE INTO interface_waits VALUES(?,?,?)",
                params![r.id, r.revision, id],
            )?;
            db.execute("UPDATE runs SET wait_for='interface' WHERE id=?", [&r.id])?;
            event(
                db,
                &r.id,
                "status",
                "Waiting for the Helix interface",
                json!({"tool":"screen"}),
            )?;
            Ok(true)
        })?
    {
        return Ok(json!({"waiting_for":"interface","executed":false}));
    }
    let target = format!("{surface}:{scope}");
    let mutating = matches!(action, "type" | "click" | "upload" | "close" | "open");
    if !scope.is_empty() {
        let pending = app.transaction(|db| {
            r.check_effect(db)?;
            let authorized = find(db, "SELECT question FROM grants WHERE run=? AND revision=? AND target=?", params![r.id, r.revision, target])?.is_some();
            if !authorized {
                let title = format!("Let Helix view and control {scope} through {surface} for this task? You can take control at any time.");
                return Ok(Some(approval(db, r, &target, &title, &a)?));
            }
            if mutating {
                intent(db, r, id, &target, &a)?;
            }
            Ok(None)
        })?;
        if let Some(pending) = pending {
            return Ok(pending);
        }
    }
    let mut request = a.clone();
    if action == "open" {
        request["origin"] = json!(scope);
    }
    let result = app.broker.execute(r, request, cancel, app).await;
    let mut data = if mutating {
        confirmed(app, r, id, result)?
    } else {
        result?
    };
    if let Some(encoded) = data["image_base64"].as_str() {
        let bytes = STANDARD.decode(encoded)?;
        ensure!(bytes.len() <= 12 * 1024 * 1024, "Image too large");
        let source = app.transaction(|db| {
            r.history(db, &app.root)
                .archive_bytes(id, &bytes, "Screen capture", true)
        })?;
        data["source_id"] = json!(source);
    }
    Ok(data)
}

// The chat proposal cannot pick a new account, inherit unreviewed grants or create a chain
// of scheduled tasks. Registration, approval consumption and the receipt commit together.
fn schedule(app: &App, r: &Run, id: &str, args: Value) -> Result<Value> {
    let result = app.transaction(|db| {
        r.check_effect(db)?;
        if let Some(q) = args["approval"].as_str() {
            let request = one(
                db,
                "SELECT json_extract(q.approval,'$.request') FROM grants g JOIN questions q ON q.id=g.question
                WHERE g.question=? AND g.run=? AND g.revision=? AND g.target LIKE 'schedule:%'",
                params![q, r.id, r.revision],
            )
            .context("Schedule approval expired or already used.")?;
            commands::validate_accounts(&app.profiles.lock(), &request)?;
            intent(db, r, id, &r.account, &request)?;
            let task = helix_calendar::command(db, "create", request, now())?;
            db.execute("DELETE FROM grants WHERE question=?", [q])?;
            db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE id=?", params![json!({"schedule":task["id"]}).to_string(), id])?;
            return Ok(json!({"schedule":task["id"],"next_due":task["next_due"],"zone":task["zone"]}));
        }
        let grants: Vec<String> = serde_json::from_value(args.get("grants").cloned().unwrap_or(json!([])))?;
        ensure!(grants.iter().all(|g| r.has(g)), "Scheduled access must be a subset of this task's access.");
        let gmail = grants.iter().any(|g| g == "gmail").then_some(&r.gmail);
        let topic = if grants.iter().any(|g| g == "search") { Some(required(&args, "topic")?) } else { None };
        let request = json!({
            "title":required(&args,"title")?,"prompt":required(&args,"prompt")?,"zone":required(&args,"zone")?,
            "time":required(&args,"time")?,"date":required(&args,"date")?,"repeat":required(&args,"repeat")?,
            "wake":args["wake"]==true,"mode":r.mode,"project":r.project,"account":r.account,"gmail":gmail,
            "grants":grants,"topic":topic
        });
        let target = format!("schedule:{}", digest(request.to_string()));
        let description = format!("Create this scheduled task on your ChatGPT plan?\n{}", serde_json::to_string_pretty(&request)?);
        approval(db, r, &target, &description, &request)
    })?;
    if result.get("schedule").is_some() {
        app.schedule.notify_one();
    }
    Ok(result)
}
