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
            "Nonblocking. {questions:[{id,title,options?:[string]}]}. Put the recommended option first. Wait for the user's answer when a decision is necessary. A receipt or a skipped item (null) conveys no choice or permission.",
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
            "Resume this chat without polling. {for?:any|job|child|answer|job:ID|child:ID|timer,seconds?:integer,until?:local HH:MM or RFC3339,note?:short user-visible next step}. Use seconds or until, never both.",
        ),
        tool(
            "jobs",
            "List owned work, send stdin or a signal. {job?:ID,stdin?,eof?,signal?:INT|TERM|KILL}.",
        ),
    ];
    list.extend([
        tool("agent", "Delegate parallel work to Astra in the same working directory, with the same tools. {task,budget?:integer}. Coordinate edits to shared files."),
        tool("workspace", "Run commands with the owner's normal environment, files and network. {op:bash|code|patch|image|wait_file,command?,script?,patch?,path?,background?:bool,timeout_secs?:integer}. For downloads and long jobs use background:true, then wait for job:ID."),
        tool("research", "Search the web. Write a query for the task. {query,focus?:overview|primary|latest|cross_check}."),
        tool("extensions", "Configured MCP servers (stdio or HTTP) and skills. Start with {op:catalog}."),
        tool("screen", "Work in the Helix browser, the selected Chrome tab or a Mac app. See help for controls."),
        tool("gmail", "Use the connected Gmail account for the task. See help. Perform requested changes directly. Check uncertain outcomes before retrying."),
    ]);
    let destination = if r.standalone() {
        "The task gets its own working folder shared by its runs."
    } else {
        "Runs use this project."
    };
    list.push(tool("schedule", &format!("Create a scheduled task when requested. Include the prompt for each future run. {destination} See help.")));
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
            "wait" => json!({
                "local_time":chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                "persistent_deadline":r.deadline,
                "event":"Use for:job or for:job:ID to resume on command completion or failure, child or child:ID for subagents. No polling needed.",
                "timer":"Use until for the next HH:MM on this Mac or a future RFC3339 timestamp with an offset. Seconds is a relative timeout. Up to one year, before any Persistent deadline.",
                "behavior":"Until alone waits for the timer. Otherwise the default is any event. With both an event and a timer, the first wins. User messages and answers can always wake you earlier. This never wakes the Mac.",
                "note":"Briefly tell the user what you will do next in their language. Omit private details."
            }),
            "memory" => helix_memory::help(),
            "gmail" => helix_gmail::help(),
            "schedule" => {
                json!({"fields":"{title,prompt,date:YYYY-MM-DD,time:HH:MM,zone:IANA,repeat:once|daily|weekdays|weekly,wake?:bool}. Uses the current account and mode. Each run starts in a new chat. Set wake only if the owner wants the Mac to wake up.",
                       "local_time":chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                       "local_zone":helix_calendar::local_zone(),
                       "workspace":if r.standalone() { "A separate task folder shared by this schedule's runs. Include all instructions needed for a fresh start." } else { "The current project folder." }})
            }
            "artifact" => artifact::help(),
            "screen" => serde_json::from_str(include_str!("../macos/Browser/help.json"))?,
            "extensions" => helix_extensions::help(),
            "agent" => {
                json!({"task":"Give the subagent a concrete assignment, including the user’s constraints.","budget":"Optional positive number of model decisions. Defaults to the parent budget.","results":"Use wait with child:ID. Commands and changes affect the same project immediately."})
            }
            _ => json!(definitions(r)),
        }),
        "research" => research::search(app, r, cancel, &a).await,
        "ask" => {
            app.transaction(|db| Ok(json!({"accepted":true,"question":ask(db,r,&a["questions"])?})))
        }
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
            db.execute(
                "INSERT INTO artifacts(id,run,revision,manifest) VALUES(?,?,1,?)",
                params![id, r.id, manifest.to_string()],
            )?;
            event(
                db,
                &r.id,
                "artifact",
                s(&a["title"]),
                json!({"artifact_id":id,"revision":1}),
            )?;
            Ok(json!({"artifact_id":id,"revision":1}))
        }),
        "wait" => app.transaction(|db| waits::register(db, r, &a)),
        "jobs" => {
            if let Some(job) = a["job"].as_str() {
                return control_job(app, &r.id, job, &a).await;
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
            let _permit = tokio::select! {
                _ = cancel.cancelled() => bail!("Cancelled"),
                permit = app.processes.acquire() => permit?,
            };
            r.check_effect(&app.db.lock())?;
            let spool = app.root.join("spool");
            fs::create_dir_all(&spool)?;
            let path = spool.join(id);
            let result =
                helix_extensions::execute_with_stderr(&app.root, &r.cwd, a, cancel.clone(), &path)
                    .await;
            if !path.exists() {
                return result;
            }
            let mut data = result
                .unwrap_or_else(|e| json!({"error":clip(&e.to_string(),2048),"operation_id":id}));
            if path.metadata()?.len() > 0 {
                let source = app.transaction(|db| {
                    r.history(db, &app.root)
                        .archive_file(id, &path, "MCP stderr", false)
                })?;
                data["source_id"] = json!(source);
            }
            let _ = fs::remove_file(path);
            Ok(data)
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
    let budget = match args.get("budget") {
        Some(value) => value
            .as_i64()
            .filter(|n| *n > 0)
            .context("Use a positive budget")?,
        None => parent.budget,
    };
    let files = args["files"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let result = app.transaction(|db| {
        parent.check(db)?;
        db.execute(
            "INSERT INTO runs(id,thread,parent,root_run,cwd,account,gmail,mode,effort,grants,status,started,budget,instructions,scheduled)
             SELECT ?1,thread,id,root_run,cwd,account,gmail,mode,effort,'[]','ready',?2,?3,instructions,scheduled FROM runs WHERE id=?4",
            params![id, now(), budget, parent.id],
        )?;
        let child = Run::get(db, id)?;
        child.history(db, &app.root).assignment(&parent.id, task, files)?;
        event(db, id, "activity", task, json!({"tool":"agent","parent":parent.id}))?;
        Ok(json!({"child":id,"budget":budget,"workspace":"shared"}))
    })?;
    app.dispatch.notify_one();
    Ok(result)
}

pub async fn control_job(app: &App, run: &str, job: &str, args: &Value) -> Result<Value> {
    ensure!(
        app.jobs.lock().contains_key(&format!("{run}:{job}")),
        "Job is no longer running."
    );
    app.worker.control(job, args.clone()).await
}

fn start_job(app: &App, r: &Run, id: &str, args: Value) -> Result<Value> {
    app.transaction(|db| {
        r.check(db)?;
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
    let receipt = json!({"job":id,"status":"queued"});
    let token = app.shutdown.child_token();
    let key = format!("{}:{id}", r.id);
    app.jobs.lock().insert(key.clone(), token.clone());
    let (app, run, job) = (app.clone(), r.clone(), id.to_owned());
    tokio::spawn(async move {
        let start = Instant::now();
        let mut data = work(&app, &run, &job, args, &token, true)
            .await
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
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
            } else if token.is_cancelled()
                || state.revision != run.revision
                || state.status == "cancelled"
            {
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
            if run.revision == state.revision
                && matches!(
                    state.status.as_str(),
                    "running" | "waiting" | "paused" | "ready"
                )
                && (!token.is_cancelled() || interrupted)
            {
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
    Ok(receipt)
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
        let mut data = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
        if path.is_file() {
            if args["op"] == "image" && data["ok"] == true {
                let bytes = fs::read(&path)?;
                data["source_id"] = json!(history.archive_bytes(id, &bytes, "Image", true)?);
                data["image_base64"] = json!(STANDARD.encode(bytes));
            } else {
                let shared = !r.scheduled;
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

// Recovery may expose the same unfinished delivery to a new request.
// Never disclose another chat's private operation ID or recipients.
fn blocked_mail(db: &Connection, r: &Run, account: &str, args: &Value) -> Result<Option<Value>> {
    // Confirmed reversible changes can recur. A label may have been removed
    // between two requests to apply it, including by another mail client.
    let delivery = matches!(
        s(&args["action"]),
        "send" | "reply" | "forward" | "draft_send"
    );
    let prior = rows(
        db,
        "SELECT json_array(id,status,run) FROM effects
        WHERE account=?1 AND request=?2 AND ((?4 AND run=?3) OR status IN ('executing','unknown'))
        ORDER BY rowid DESC LIMIT 1",
        params![account, args.to_string(), r.id, delivery],
    )?;
    Ok(prior.first().map(|row| {
        let same_owner = row[2] == r.id;
        json!({"operation_id":same_owner.then_some(&row[0]),"state":row[1],"retry_allowed":false,
             "note":"An earlier action already has a recorded intent. Verify the original outcome before repeating it."})
    }))
}

async fn mail(app: &App, r: &Run, id: &str, a: Value, cancel: &CancellationToken) -> Result<Value> {
    let account = app.transaction(|db| {
        r.check_effect(db)?;
        let profiles = app.profiles.lock();
        let mailbox = &profiles["gmail"];
        ensure!(mailbox["connected"] == true, "Connect Gmail in Settings.");
        let current = required(mailbox, "account")?;
        let bound = find(
            db,
            "SELECT gmail FROM runs WHERE thread=? AND gmail IS NOT NULL LIMIT 1",
            [&r.thread],
        )?;
        ensure!(
            bound.as_deref().is_none_or(|expected| expected == current),
            "Reconnect the Gmail account for this chat or start a new chat."
        );
        db.execute(
            "UPDATE runs SET gmail=? WHERE root_run=? AND gmail IS NULL",
            params![current, r.root_run],
        )?;
        Ok(current.to_owned())
    })?;
    let account = account.as_str();
    let mutation = helix_gmail::is_mutation(&a);
    if mutation {
        let prior = app.transaction(|db| {
            if let Some(previous) = blocked_mail(db, r, account, &a)? {
                return Ok(Some(previous));
            }
            intent(db, r, id, account, &a)?;
            Ok(None)
        })?;
        if let Some(previous) = prior {
            return Ok(previous);
        }
    }
    let request = a;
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
        matches!(surface, "browser" | "mac" | "personal"),
        "Unknown control surface"
    );
    let action = required(&a, "action")?;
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
    let mutating = matches!(
        action,
        "type" | "click" | "upload" | "close" | "open" | "key" | "scroll"
    );
    app.transaction(|db| {
        if mutating {
            intent(db, r, id, surface, &a)
        } else {
            r.check_effect(db)
        }
    })?;
    let result = app.broker.execute(r, a, cancel, app).await;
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

// The calendar change, operation ID and receipt commit together.
fn schedule(app: &App, r: &Run, id: &str, args: Value) -> Result<Value> {
    let result = app.transaction(|db| {
        r.check_effect(db)?;
        let request = json!({
            "title":required(&args,"title")?,"prompt":required(&args,"prompt")?,"zone":required(&args,"zone")?,
            "time":required(&args,"time")?,"date":required(&args,"date")?,"repeat":required(&args,"repeat")?,
            "wake":args["wake"]==true,"mode":r.mode,
            "project":if r.standalone() { calendar::TASK_FOLDER } else { &r.project },
            "account":r.account,"gmail":r.gmail
        });
        commands::validate_accounts(&app.profiles.lock(), &request)?;
        intent(db, r, id, &r.account, &request)?;
        let task = helix_calendar::command(db, "create", request, now())?;
        db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE id=?", params![json!({"schedule":task["id"]}).to_string(), id])?;
        Ok(json!({"schedule":task["id"],"next_due":task["next_due"],"zone":task["zone"]}))
    })?;
    app.schedule.notify_one();
    Ok(result)
}
