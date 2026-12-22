use crate::*;
use helix_gmail::WriteOutcome;
use policy::{Authorized, Decision};
use std::fs;
use std::time::Instant;

mod code;

fn tool(name: &str, description: &str) -> Value {
    json!({"type":"function","name":name,"description":description,"strict":false,
        "parameters":{"type":"object","properties":{
            "status":{"type":"string","description":"Optional short progress phrase for the user, e.g. Checking the chat layout. Describe the action, without private details."}
        },"additionalProperties":true}})
}

pub fn definitions(r: &Run) -> Vec<Value> {
    let mut list = vec![
        tool("help", "Pass {name} for one tool's fields and constraints."),
        tool(
            "ask",
            "Nonblocking. {questions:[{id,title,options?:[string],recommended?:string}]}. Mark a recommendation only when useful. A receipt or a skipped item (null) conveys no choice or permission.",
        ),
        tool(
            "memory",
            "Read sources or revise context. {op:index|search|read|bytes|image|edit|undo|restore|compact|history|stats}. Search project chats, research, parent sources and agent files with {query,regex?:true}. Read by id. Stats include token usage, cache share and ongoing work. See help.",
        ),
        tool(
            "artifact",
            "Create an interactive reply. {type:html,title,description,data:{html,css?,js?}} runs self-contained HTML/CSS/JS/SVG inline. See help for saved state and native chart, diagram, simulation and mockup options.",
        ),
        tool(
            "wait",
            "Resume this chat without polling. {for?:any|job|child|answer|job:ID|child:ID|timer,seconds?:integer,until?:local HH:MM or RFC3339,note?:short user-visible next step}. Use seconds or until, never both.",
        ),
        tool(
            "jobs",
            "List the status of owned work. {job:ID} returns that job's full result. Send input or a signal with {job:ID,stdin?,eof?,signal?:INT|TERM|KILL}.",
        ),
    ];
    // Agents cannot start other agents.
    if r.parent.is_none() {
        list.push(tool("agent", "Delegate parallel work to the same model in the same working directory, with the same tools. {task,files?:[path],budget?:integer}. Coordinate edits to shared files."));
    }
    list.push(
        tool("workspace", &format!("{} {{op:bash|code|patch|image|wait_file|fetch,command?,tool?:cargo,script?,patch?,path?,stdin?:string,interactive?:bool,background?:bool,timeout_secs?:integer}}. In code scripts, use bash(command), patch(diff), tool(name,args) for Helix tools, and print(value) or return. A patch is a unified diff that edits one existing UTF-8 file, with --- a/path, +++ b/path and @@ headers. Line numbers and context must match the current file exactly. Create, rename or delete files with bash. For downloads and long jobs use background:true, then wait for job:ID.", if r.protected {
            "Run commands in a sandbox: the project folder, a private HOME and TMPDIR, no network and no access to the owner's other files. fetch needs the owner's approval and returns a job to wait for."
        } else {
            "Run commands with the owner's normal environment, files and network."
        })),
    );
    // Protected mode keeps tools that reach the web, mail, other apps or future
    // runs out of the request until permissions exist for them.
    if r.protected {
        return list;
    }
    list.extend([
        tool("research", "Search the web. Write a query for the task. {query,focus?:overview|primary|latest|cross_check}."),
        tool("extensions", "User and project skills (.helix/skills) and MCP servers (stdio or HTTP). Start with {op:catalog}. Each server keeps its session in this run."),
        tool("screen", "Work in the Helix browser (including key and async js), the selected Chrome tab or a Mac app (focus or activate by bundle, scroll at x and y). See help for controls."),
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

pub fn status(args: &Value) -> Option<String> {
    args["status"]
        .as_str()?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| clip(line, 240))
}

pub fn title(name: &str, a: &Value) -> &'static str {
    match name {
        "workspace" => match s(&a["op"]) {
            "bash" => "Running a command",
            "code" => "Executing Code Mode",
            "patch" => "Applying a patch",
            "image" => "Inspecting an image",
            "wait_file" => "Watching for a file",
            "fetch" => "Downloading dependencies",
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
    mut a: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let fresh;
    let r = {
        let db = app.db.lock();
        r.check(&db)?;
        // The owner may enable protected mode while a turn is running. Use
        // the current setting so the remaining calls of that turn obey it.
        if !r.protected && protected_mode(&db)? {
            fresh = Run {
                protected: true,
                ..r.clone()
            };
            &fresh
        } else {
            r
        }
    };
    // The timeline consumes this optional metadata. Never forward it to
    // strict argument decoders, MCP servers or external actions.
    let progress = status(&a);
    a.as_object_mut()
        .context("Tool arguments must be a JSON object")?
        .remove("status");
    let mut prepared = policy::prepare(r, name, a);
    let mut plan = None;
    if prepared.class == policy::Class::Fetch {
        ensure!(
            prepared.args["tool"] == "cargo",
            "Only cargo dependencies can be fetched"
        );
        // Read the manifests before asking, so the card lists packages and
        // the decision holds only for exactly this state.
        let (root, update) = (r.cwd.clone(), prepared.args["update"] == true);
        let found =
            tokio::task::spawn_blocking(move || helix_worker::fetch_plan(&root, update)).await??;
        prepared.args["graph"] = json!(found.digest);
        plan = Some(found);
    }
    let auth = match app.transaction(|db| policy::authorize(db, r, id, prepared))? {
        Decision::Allow(auth) => auth,
        Decision::Ask(prepared) => {
            let plan = plan.context("This action cannot be approved")?;
            return approvals::request(app, r, id, prepared, &plan);
        }
        Decision::Deny(reason) => bail!(reason),
    };
    ensure!(
        definitions(r).iter().any(|t| t["name"] == name),
        "Tool unavailable in this task"
    );
    let a = auth.args().clone();
    match name {
        "help" => Ok(match required(&a, "name")? {
            "workspace" => {
                let mut help = helix_worker::help();
                if r.protected {
                    help["approval"] = json!(
                        "fetch needs the owner's approval in Helix. The call returns a job at once; continue, then wait for job:ID. Commands cannot leave the sandbox. If one needs the network or the owner's other files, show the owner the exact command to run themselves."
                    );
                }
                help
            }
            "jobs" => json!({
                "list":"Pass {} to see recent jobs with their status, source IDs and a short failure summary, plus subagents, open questions and this task's remaining budget.",
                "result":"Pass {job:ID} for one job's full result. Read its complete output with memory read and the source_id.",
                "input":"Send {job,stdin} to an interactive job. Include a newline when needed. Use {job,eof:true} to close stdin.",
                "signal":"Use {job,signal} with INT, TERM or KILL to interrupt or stop one of your running jobs.",
                "wait":"Pass {for:'job:ID'} or {for:'child:ID'} to wait for completion without polling."
            }),
            "ask" => json!({
                "questions":"Send 1 to 12 items with unique id and a clear title in the user's language. Free text is always available.",
                "options":"Optionally provide up to 16 strings. Set recommended to one exact option only if you recommend it. Nothing is selected automatically.",
                "example":{"questions":[{"id":"scope","title":"Which period should I cover?","options":["Last week","Last month"],"recommended":"Last week"}]},
                "reply":"The receipt identifies the pending question. Continue independent work or use wait with {for:'answer'}. A null reply means the user skipped that item."
            }),
            "research" => json!({
                "query":"Write a specific web search query using the task and conversation. The separate research request includes this query and the owner's standing instructions. It does not replay chat history.",
                "focus":"Use overview (default), primary for first-party sources, latest for recent changes or cross_check to compare conflicting evidence.",
                "result":"Inspect output for sources, citations and the answer. Check cited_search before treating the result as verified. Cite supporting links next to the claims."
            }),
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
                json!({"fields":"{title,prompt,date:YYYY-MM-DD,time:HH:MM,zone:IANA,repeat:once|daily|weekdays|weekly,wake?:bool}. Uses the current account, model and effort. Each run starts in a new chat. Set wake only if the owner wants the Mac to wake up.",
                       "local_time":chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                       "local_zone":helix_calendar::local_zone(),
                       "workspace":if r.standalone() { "A separate task folder shared by this schedule's runs. Include all instructions needed for a fresh start." } else { "The current project folder." }})
            }
            "artifact" => artifact::help(),
            "screen" => serde_json::from_str(include_str!("../macos/Browser/help.json"))?,
            "extensions" => helix_extensions::help(),
            "agent" => {
                json!({"task":"Give the subagent a concrete assignment, including the user’s constraints.","files":"Optional array of relevant file paths. They guide the subagent in the shared workspace.","budget":"Optional positive number of model decisions, taken from your remaining budget. Defaults to half of what you can share; you keep one request to read results. Unused requests return to you when the agent ends.","results":"Use wait with child:ID. Commands and changes affect the same project immediately."})
            }
            _ => json!(definitions(r)),
        }),
        "research" => research::search(app, r, cancel, &a).await,
        "ask" => {
            app.transaction(|db| Ok(json!({"accepted":true,"question":ask(db,r,&a["questions"])?})))
        }
        "memory" if matches!(s(&a["op"]), "read" | "bytes" | "image" | "search") => {
            sources::tool(app, r, &a, cancel).await
        }
        "memory" => app.transaction(|db| {
            r.check(db)?;
            if a["op"] == "stats" {
                return inference::context_state(db, r, &app.root);
            }
            r.context(db, &app.root)?.command(a)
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
            let job = a["job"].as_str();
            let control = !a["signal"].is_null() || a["eof"] == true || !s(&a["stdin"]).is_empty();
            if let Some(job) = job.filter(|_| control) {
                return control_job(app, &r.id, job, &a).await;
            }
            let db = app.db.lock();
            if let Some(job) = job {
                return Ok(
                    json!({"jobs":[one(&db,"SELECT json_object('id',id,'status',status,'result',json(result)) FROM jobs WHERE run=? AND id=?",[r.id.as_str(),job])?]}),
                );
            }
            // Other calls of this turn may have changed the budget.
            let r = Run::get(&db, &r.id)?;
            let jobs = rows(
                &db,
                "SELECT json_object('id',id,'status',status,'result',json(result)) FROM jobs WHERE run=? ORDER BY rowid DESC LIMIT 30",
                [&r.id],
            )?;
            Ok(json!({
                "jobs":jobs.iter().map(job_summary).collect::<Vec<_>>(),
                "agents":rows(&db,"SELECT json_object('id',id,'status',status,'turns',turns,'budget',budget) FROM runs WHERE parent=?",[&r.id])?,
                "open_questions":rows(&db,"SELECT json_quote(id) FROM questions WHERE run=? AND status='open'",[&r.id])?,
                "turns_left":r.budget-r.turns,"deadline":r.deadline,"now":now()
            }))
        }
        "agent" => spawn_child(app, r, id, &a, progress),
        "workspace" => {
            if a["background"] == true || a["op"] == "wait_file" || a["interactive"] == true {
                ensure!(a["op"] != "image", "View images in the foreground");
                start_job(app, r, id, auth)
            } else {
                work(app, r, id, auth, cancel, false).await
            }
        }
        "extensions" => {
            let sessions = {
                let db = app.db.lock();
                r.check_effect(&db)?;
                app.extensions.lock().for_run(&r.id, &app.root, &r.cwd)
            };
            let spool = app.root.join("spool");
            fs::create_dir_all(&spool)?;
            let path = spool.join(id);
            let slots = if r.job.is_some() {
                &app.background_processes
            } else {
                &app.processes
            };
            let result = sessions
                .execute(auth.into_args(), cancel.clone(), &path, slots)
                .await;
            if !path.exists() {
                return result;
            }
            let mut data = result
                .unwrap_or_else(|e| json!({"error":clip(&e.to_string(),2048),"operation_id":id}));
            if path.metadata()?.len() > 0 {
                let slot = r.history(&app.db.lock(), &app.root).reserve_file()?;
                let stderr = path.clone();
                let copy = tokio::task::spawn_blocking(move || slot.copy(&stderr)).await??;
                let source = app.transaction(|db| {
                    copy.finish(
                        &Run::get(db, &r.id)?.history(db, &app.root),
                        id,
                        "MCP stderr",
                        false,
                    )
                })?;
                data["source_id"] = json!(source);
            }
            let _ = fs::remove_file(path);
            Ok(data)
        }
        "schedule" => schedule(app, r, id, auth),
        "gmail" => mail(app, r, id, auth, cancel).await,
        "screen" => screen(app, r, id, auth, cancel).await,
        _ => bail!("Unknown tool"),
    }
}

/// Enough to decide what to do next. The full result was already delivered
/// once and stays available by job ID.
fn job_summary(job: &Value) -> Value {
    const FAILURE: usize = 300;
    let result = &job["result"];
    let mut summary = json!({"id":job["id"],"status":job["status"]});
    for key in ["exit_code", "stop_reason", "source_id"] {
        if !result[key].is_null() {
            summary[key] = result[key].clone();
        }
    }
    if matches!(s(&job["status"]), "failed" | "interrupted") {
        let failure =
            if let Some(error) = result["error"].as_str().or(result["diagnostics"].as_str()) {
                clip(error, FAILURE)
            } else {
                let output = s(&result["preview"]).trim_end();
                output[output.ceil_char_boundary(output.len().saturating_sub(FAILURE))..].to_owned()
            };
        summary["failure"] = json!(failure);
    }
    summary
}

fn spawn_child(
    app: &App,
    parent: &Run,
    id: &str,
    args: &Value,
    progress: Option<String>,
) -> Result<Value> {
    let task = required(args, "task")?;
    ensure!(task.len() <= 65536, "Subtask is too large");
    // The tree is one lead and its direct children. A child cannot delegate.
    ensure!(
        parent.parent.is_none(),
        "Subagents cannot start other agents"
    );
    let requested = match args.get("budget").filter(|v| !v.is_null()) {
        Some(value) => Some(
            value
                .as_i64()
                .filter(|n| *n > 0)
                .context("Use a positive budget")?,
        ),
        None => None,
    };
    let files = args["files"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let result = app.transaction(|db| {
        parent.check(db)?;
        // Earlier calls of this turn may have reserved or returned requests.
        let current = Run::get(db, &parent.id)?;
        // The lead keeps at least one request to read its children's results.
        let remaining = current.budget - current.turns - 1;
        ensure!(
            remaining > 0,
            "No request budget left to share with an agent"
        );
        let budget = requested.map_or((remaining / 2).max(1), |n| n.min(remaining));
        // Reserve the child's share so the lead and all children together
        // never exceed the lead's original budget.
        let reserved = db.execute(
            "UPDATE runs SET budget=budget-?1 WHERE id=?2 AND budget-turns-?1>=1",
            params![budget, parent.id],
        )?;
        ensure!(
            reserved == 1,
            "Not enough request budget left to start an agent"
        );
        db.execute(
            "INSERT INTO runs(id,thread,parent,root_run,cwd,account,gmail,mode,effort,model,context_window,grants,status,started,budget,instructions,scheduled)
             SELECT ?1,thread,id,root_run,cwd,account,gmail,mode,effort,model,context_window,'[]','ready',?2,?3,instructions,scheduled FROM runs WHERE id=?4",
            params![id, now(), budget, parent.id],
        )?;
        let child = Run::get(db, id)?;
        child.history(db, &app.root).assignment(&parent.id, task, files)?;
        event(db, id, "activity", task, json!({"tool":"agent","parent":parent.id,"title":progress}))?;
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

fn start_job(app: &App, r: &Run, id: &str, auth: Authorized) -> Result<Value> {
    app.transaction(|db| {
        r.check(db)?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started) VALUES(?,?,?,?,'queued',?)",
            params![id, r.id, r.revision, auth.args().to_string(), now()],
        )?;
        event(
            db,
            &r.id,
            "job",
            "Background job queued",
            json!({"job":id,"tool":auth.args()["op"],"status":"running"}),
        )?;
        Ok(())
    })?;
    spawn_job(app, r, id, auth);
    Ok(json!({"job":id,"status":"queued"}))
}

/// Run an owner-approved request as its already recorded job.
pub fn start_approved(app: &App, id: &str) -> Result<()> {
    let (run, auth) = match app.transaction(|db| policy::approved(db, id)) {
        Ok(found) => found,
        Err(e) => {
            // Never leave the job queued without a runner.
            app.transaction(|db| approvals::abandon(db, id, &e.to_string()))?;
            return Err(e);
        }
    };
    app.transaction(|db| {
        event(
            db,
            &run.id,
            "job",
            "Approved job started",
            json!({"job":id,"tool":auth.args()["op"],"status":"running"}),
        )
    })?;
    spawn_job(app, &run, id, auth);
    Ok(())
}

fn spawn_job(app: &App, r: &Run, id: &str, auth: Authorized) {
    let token = app.shutdown.child_token();
    let key = format!("{}:{id}", r.id);
    app.jobs.lock().insert(key.clone(), token.clone());
    let (app, run, job) = (app.clone(), r.clone(), id.to_owned());
    tokio::spawn(async move {
        let start = Instant::now();
        let mut data = work(&app, &run, &job, auth, &token, true)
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
}

async fn work(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
    background: bool,
) -> Result<Value> {
    let args = auth.into_args();
    let mut job = code::Job::start(app, r, id, background, args["op"] == "code", cancel).await?;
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
        if !background && r.job.is_none() && matches!(args["op"].as_str(), Some("bash" | "code")) {
            Ok(Some(r.context(db, &app.root)?.checkout()?))
        } else {
            Ok(None)
        }
    })?;
    let worker = if let Some(notes) = &notes {
        app.worker.with_context_dir(notes.path())?
    } else {
        app.worker.clone()
    };
    let worker = if helix_worker::needs_scratch(&args) {
        scratch::worker(app, &r.id, &worker)?
    } else {
        worker
    };
    // Register before reading the setting: enabling protected mode commits
    // first and then cancels every registered call, so an unconfined call
    // either sees the new setting or is stopped.
    struct Unregister<'a>(&'a App, &'a str);
    impl Drop for Unregister<'_> {
        fn drop(&mut self) {
            self.0.unconfined.lock().remove(self.1);
        }
    }
    let call_cancel = cancel.child_token();
    app.unconfined
        .lock()
        .insert(id.to_owned(), call_cancel.clone());
    let _unregister = Unregister(app, id);
    let protected = r.protected || protected_mode(&app.db.lock())?;
    if protected {
        app.unconfined.lock().remove(id);
    }
    let cancel = &call_cancel;
    // Protected mode confines every job. Turning it off restores the owner's
    // full file, network and environment access.
    let worker = if protected {
        worker.with_sandbox(Some(helix_worker::Sandbox::default()))
    } else {
        worker.with_sandbox(None)
    };
    let spool = app.root.join("spool");
    fs::create_dir_all(&spool)?;
    let path = spool.join(id);
    let result = worker
        .execute_with_tools(
            id,
            &r.cwd,
            &path,
            args.clone(),
            cancel.clone(),
            Some(&mut job),
        )
        .await;
    app.unconfined.lock().remove(id);
    let mut data = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
    job.finish(&mut data);
    let image = args["op"] == "image" && data["ok"] == true;
    let output = if path.is_file() {
        Some(sources::spool(app, r, &path, image, &mut data).await?)
    } else {
        None
    };
    let saved = app.transaction(|db| {
        let state = Run::get(db, &r.id)?;
        let history = state.context(db, &app.root)?;
        if let Some(file) = output {
            let label = if image { "Image" } else { s(&args["op"]) };
            data["source_id"] = json!(file.finish(&history, id, label, !image && !r.scheduled)?);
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

pub(super) fn intent(
    db: &Connection,
    r: &Run,
    id: &str,
    account: &str,
    request: &Value,
) -> Result<()> {
    r.check_effect(db)?;
    db.execute(
        "INSERT INTO effects(id,run,revision,account,request,status) VALUES(?,?,?,?,?,'executing')",
        params![id, r.id, r.revision, account, request.to_string()],
    )?;
    Ok(())
}

fn confirmed(
    app: &App,
    r: &Run,
    id: &str,
    outcome: WriteOutcome,
    result: Result<Value>,
) -> Result<Value> {
    let status = match outcome {
        WriteOutcome::NotStarted => return result,
        WriteOutcome::Confirmed => "confirmed",
        WriteOutcome::Rejected => "rejected",
        WriteOutcome::Partial => "partial",
        WriteOutcome::Unknown => "unknown",
    };
    let uncertain = app.transaction(|db| {
        let confirmation = result.as_ref().ok().map(|v| {
            json!({"id":v["id"],"thread_id":v["thread_id"],"ok":v["ok"],"partial":v["partial"]})
                .to_string()
        });
        let changed = db.execute(
            "UPDATE effects SET status=?,confirmation=? WHERE id=? AND run=? AND revision=?
             AND status IN ('executing','unknown')",
            params![status, confirmation, id, r.id, r.revision],
        )?;
        // An interrupted input may still have been queued locally. Without
        // dispatch there is no external action to investigate.
        if changed == 0 || outcome != WriteOutcome::Unknown {
            return Ok(false);
        }
        event_once(
            db,
            &r.id,
            "error",
            "Outcome unknown. Check the external result before retrying.",
            json!({"operation_id":id}),
            Some(&format!("unknown:{id}")),
        )?;
        Ok(true)
    })?;
    if uncertain {
        return result
            .with_context(|| {
                format!("Outcome unknown for {id}. Verify the result before retrying.")
            })
            .map_err(|e| anyhow::anyhow!("{e:#}"));
    }
    result
}

fn delivery_key(account: &str, mut args: Value) -> String {
    args["account"] = json!(account);
    helix_gmail::delivery_key(&args)
}

// Block duplicate deliveries across recovery, including display-name changes.
// A label, draft or message can change again in another mail client. Its old
// outcome stays in history without locking future edits to that mailbox.
fn blocked_mail(db: &Connection, r: &Run, account: &str, args: &Value) -> Result<Option<Value>> {
    let action = s(&args["action"]);
    let delivery = matches!(action, "send" | "reply" | "forward" | "draft_send");
    let key = delivery.then(|| delivery_key(account, args.clone()));
    let mut statement = db.prepare_cached(
        "SELECT id,status,run,request FROM effects WHERE account=?1 COLLATE NOCASE
           AND (status='executing' OR (?2 AND (status='unknown' OR (run=?3 AND status='confirmed'))))
           AND json_extract(request,'$.action')=?4 ORDER BY rowid DESC"
    )?;
    let mut rows = statement.query(params![account, delivery, r.id, action])?;
    while let Some(row) = rows.next()? {
        let previous: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        let same = match &key {
            Some(key) => delivery_key(account, previous) == *key,
            None => previous == *args,
        };
        if same {
            let same_owner = row.get::<_, String>(2)? == r.id;
            let operation = same_owner.then(|| row.get::<_, String>(0)).transpose()?;
            let state: String = row.get(1)?;
            return Ok(Some(
                json!({"operation_id":operation,"state":state,"retry_allowed":false,
                "note":"An earlier action already has a recorded intent. Verify the original outcome before repeating it."}),
            ));
        }
    }
    Ok(None)
}

async fn mail(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
) -> Result<Value> {
    let a = auth.into_args();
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
            bound
                .as_deref()
                .is_none_or(|expected| expected.eq_ignore_ascii_case(current)),
            "Reconnect the Gmail account for this chat or start a new chat."
        );
        db.execute(
            "UPDATE runs SET gmail=? WHERE root_run=? AND gmail IS NULL",
            params![current, r.root_run],
        )?;
        Ok(current.to_owned())
    })?;
    let account = account.as_str();
    let request = a;
    let mutation = helix_gmail::is_mutation(&request);
    if mutation && let Some(previous) = blocked_mail(&app.db.lock(), r, account, &request)? {
        return Ok(previous);
    }
    let begin_write = || {
        app.transaction(|db| {
            ensure!(!cancel.is_cancelled(), "Gmail operation cancelled.");
            // Validate again after the connector's preflight reads and writer lock.
            let profiles = app.profiles.lock();
            ensure!(
                profiles["gmail"]["connected"] == true
                    && s(&profiles["gmail"]["account"]).eq_ignore_ascii_case(account),
                "The connected Gmail account changed."
            );
            ensure!(
                blocked_mail(db, r, account, &request)?.is_none(),
                "A matching Gmail operation was already submitted. Verify its result before retrying."
            );
            intent(db, r, id, account, &request)
        })
    };
    let result = if let Some(g) = &app.gmail {
        g.execute_with_intent(account, id, request.clone(), cancel.clone(), begin_write)
            .await
    } else {
        #[cfg(any(feature = "fixture", test))]
        {
            fixture::mail(account, id, &request, begin_write)
        }
        #[cfg(not(any(feature = "fixture", test)))]
        bail!("Gmail unavailable")
    };
    if mutation {
        return confirmed(app, r, id, helix_gmail::write_outcome(&result), result);
    }
    if request["action"] == "reconcile" && result.as_ref().is_ok_and(|v| v["state"] == "sent") {
        app.transaction(|db| {
            db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE account=? COLLATE NOCASE AND id=? AND status='unknown' AND json_extract(request,'$.action') IN ('send','reply','forward','draft_send')", params![json!({"reconciled":true}).to_string(), account, required(&request, "operation_id")?])?;
            Ok(())
        })?;
    }
    result
}

async fn screen(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
) -> Result<Value> {
    let a = auth.into_args();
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
            if r.job.is_some() {
                // Share the reconnect signal without replacing the chat's wait.
                db.execute(
                    "INSERT OR IGNORE INTO interface_waits VALUES(?,?,?)",
                    params![r.id, r.revision, id],
                )?;
                return Ok(true);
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
        "type"
            | "click"
            | "upload"
            | "close"
            | "open"
            | "key"
            | "scroll"
            | "activate"
            | "focus"
            | "js"
    );
    let result = app
        .broker
        .execute(r, a, mutating.then_some(id), cancel, app)
        .await;
    let mut data = if mutating {
        let outcome = match &result {
            Ok(data) if data["outcome_unknown"] == true => WriteOutcome::Unknown,
            Ok(data) if data["ok"] == true => WriteOutcome::Confirmed,
            Ok(data) if data["ok"] == false => WriteOutcome::Rejected,
            _ => WriteOutcome::Unknown,
        };
        confirmed(app, r, id, outcome, result)?
    } else {
        result?
    };
    sources::screen(app, r, id, &mut data).await?;
    Ok(data)
}

// The calendar change, operation ID and receipt commit together.
fn schedule(app: &App, r: &Run, id: &str, auth: Authorized) -> Result<Value> {
    let args = auth.into_args();
    let result = app.transaction(|db| {
        r.check_effect(db)?;
        let request = json!({
            "title":required(&args,"title")?,"prompt":required(&args,"prompt")?,"zone":required(&args,"zone")?,
            "time":required(&args,"time")?,"date":required(&args,"date")?,"repeat":required(&args,"repeat")?,
            "wake":args["wake"]==true,"mode":r.mode,"model":r.model,"effort":r.effort,
            "project":if r.standalone() { calendar::TASK_FOLDER } else { &r.project },
            "account":r.account,"gmail":r.gmail
        });
        calendar::check_mode(app, db, "create", &request)?;
        intent(db, r, id, &r.account, &request)?;
        let task = helix_calendar::command(db, "create", request, now())?;
        db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE id=?", params![json!({"schedule":task["id"]}).to_string(), id])?;
        Ok(json!({"schedule":task["id"],"next_due":task["next_due"],"zone":task["zone"]}))
    })?;
    app.schedule.notify_one();
    Ok(result)
}
