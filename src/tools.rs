use crate::*;
use helix_gmail::WriteOutcome;
use policy::{Authorized, Decision};
use std::fs;
use std::time::Instant;

mod code;

// Declare common arguments, leaving each operation's other fields open.
// The same dispatcher accepts calls from the model and from Code Mode.
fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({"type":"function","name":name,"description":description,"strict":false,
        "parameters":{"type":"object","properties":properties,"additionalProperties":true}})
}

pub fn definitions(r: &Run) -> Vec<Value> {
    let text = json!({"type":"string"});
    let mut artifact = tool(
        "artifact",
        "Interactive reply. Types: html, chart, diagram, simulation, mockup. For chart use data:{labels,series:[{name,values}]}.",
        json!({"type":text,"title":text,"description":text,"data":{"type":"object"}}),
    );
    artifact["parameters"]["required"] = json!(["type", "title", "description", "data"]);
    let mut list = vec![
        tool(
            "help",
            "Tool name for details. Optional topic: workspace/document op or screen surface.",
            json!({"name":text,"topic":text}),
        ),
        tool(
            "ask",
            "Ask asynchronously. Each question needs id and title, optional options and recommended. Continue independent work. Receipt or skipped answer grants no permission.",
            json!({"questions":{"type":"array","items":{"type":"object"}}}),
        ),
        tool(
            "memory",
            "Project history and context. op: index (note, revision), search (query), recall/read/bytes/image (id=source_id), stats, plan (growth/cache), edit (hide/show IDs or replace note with {op:'edit',base:revision,note}), undo, restore, compact, history.",
            json!({"op":text,"id":text,"query":text,"hide":{"type":"array","items":text},"show":{"type":"array","items":text},"steps":{"type":"integer"}}),
        ),
        tool(
            "config",
            "Read Helix limits with {}. Only on an explicit owner request, the interactive lead may set context_window (tokens) or max_subagents (per task) across all chats with op:'set'.",
            json!({"op":{"enum":["get","set"]},"context_window":{"type":"integer","minimum":1},"max_subagents":{"type":"integer","minimum":0}}),
        ),
        artifact,
        tool(
            "wait",
            "Pause this run after this turn without polling. Set for to job:ID, child:ID, job, child, answer or any (default). Sleep with {for:'timer',seconds:60} or {until:'21:00'} (next HH:MM in an IANA zone or Mac time, or RFC3339 with offset). Include a brief next step in note in the user's language.",
            json!({"for":text,"seconds":{"type":"integer"},"until":text,"zone":text,"note":text}),
        ),
        tool(
            "jobs",
            "List jobs and agents. Pass job ID for result or control with stdin, eof:true or signal (INT/TERM/KILL).",
            json!({"job":text,"stdin":text,"signal":text}),
        ),
    ];
    if r.parent.is_none() {
        list.push(tool(
            "agent",
            "Delegate in the shared folder by default. Set workspace:'fork' for an independent APFS copy. Returns child ID.",
            json!({"task":text,"workspace":{"type":["string","object"]}}),
        ));
    }
    list.push(tool(
        "workspace",
        "op:'bash' takes command. op:'code' takes a QuickJS script. Sync bash(command) returns a string directly, patch(diff) an edit summary, tool(name,args) JSON. Return or print selected output. Long commands and downloads: background:true (no &). Use returned job in wait {for:'job:ID'}. Also patch, image, wait_file, fetch (Cargo), snapshot, fork. See help by topic.",
        json!({"op":text,"command":text,"script":text,"action":text,"fork":text,"folder":text,"background":{"type":"boolean"}}),
    ));
    if r.protected {
        return list;
    }
    list.extend([
        tool("document", "Files: PDF, Office, text, images, 3D models. op: read, search, show, edit, create, image, check, simulate, export, comments, reply, versions, restore. See help.", json!({"op":text,"path":text})),
        tool("research", "Separate web search without chat history. Include context in query.", json!({"query":text})),
        tool("extensions", "Skills and MCP. Start with op:'catalog'.", json!({"op":text})),
        tool(
            "screen",
            "Helix browser: {surface:'browser',action:'open',url} returns tab. Shared Chrome: {surface:'personal',action:'status'} returns tab. Mac: {surface:'mac',action:'status'} returns foreground bundle. Use focus for a running app. Pass surface and tab or bundle to read, then click/type with fresh IDs. Helix js takes script. Also key, snapshot, browser drag with path:[{x,y},{x,y}]. In Code Mode use screen(args) for dependent steps. It throws on failure. Verify changes before retrying.",
            json!({"surface":text,"action":text,"tab":text,"bundle":text}),
        ),
        tool("gmail", "Connected mailbox. Use help for actions and write requirements.", json!({"action":text})),
        tool("schedule", if r.standalone() {
            "Schedule fresh chats sharing a new folder. Use help for triggers."
        } else {
            "Schedule fresh chats in this project. Use help for triggers."
        }, json!({"title":text,"prompt":text})),
    ]);
    list
}

// Keep the full reference for callers without a topic or with an unknown one.
fn focused_help(mut help: Value, topic: &Value, shared: &[&str]) -> Value {
    if let Some(topic) = topic.as_str()
        && let Some(fields) = help.as_object_mut()
        && fields.contains_key(topic)
    {
        fields.retain(|key, _| key == topic || shared.contains(&key.as_str()));
    }
    help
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
            "snapshot" => "Managing snapshots",
            "fork" => "Managing workspace forks",
            "image" => "Inspecting an image",
            "wait_file" => "Watching for a file",
            "fetch" => "Downloading dependencies",
            _ => "Workspace",
        },
        "gmail" => gmail_title(s(&a["action"])),
        "document" => documents::tool::title(a),
        "research" => "Searching the web",
        media::READ => "Reading a video segment",
        media::METADATA => "Checking video details",
        "schedule" => "Scheduling a task",
        "config" if a["op"] == "set" => "Changing Helix limits",
        "config" => "Checking Helix limits",
        "memory" => "Working with saved context",
        "agent" => "Starting an agent",
        "ask" => "Asking a question",
        "screen" if selects_option(a) => "Choose an option",
        "screen" => screen_title(s(&a["surface"]), s(&a["action"])),
        "artifact" => "Creating an interactive view",
        "extensions" => "Loading an extension",
        "jobs" => "Checking background work",
        "wait" => "Waiting for an event",
        _ => "Loading tool details",
    }
}

fn selects_option(a: &Value) -> bool {
    a["surface"] == "browser"
        && a["action"] == "select"
        && (!a["element"].is_null() || !a["id"].is_null())
}

/// Each browser and Mac action reads differently in the timeline.
fn screen_title(surface: &str, action: &str) -> &'static str {
    match (surface, action) {
        ("browser" | "mac", "sample") => "Read screen colors",
        (_, "help") => "Loading tool details",
        ("mac", "fill") => "Fill in a Mac form",
        ("mac", "click") => "Click in a Mac app",
        ("mac", "type" | "set_value") => "Type in a Mac app",
        ("mac", "key") => "Press a key in a Mac app",
        ("mac", "scroll") => "Scroll a Mac app",
        ("mac", "read" | "inspect") => "Read a Mac app",
        ("mac", "snapshot") => "Screenshot a Mac app",
        ("mac", "focus" | "activate") => "Switch Mac app",
        ("mac", _) => "Mac app",
        ("personal", "click") => "Click in shared Chrome",
        ("personal", "type") => "Type in shared Chrome",
        ("personal", "read") => "Read shared Chrome",
        ("personal", "snapshot") => "Screenshot shared Chrome",
        ("personal", "status" | "disconnect") => "Shared Chrome",
        (_, "open") => "Open a page",
        ("browser", "navigate") => "Navigate to a page",
        ("browser", "reload") => "Reload a page",
        (_, "click") => "Click in a page",
        ("browser", "move" | "hover") => "Move the pointer on a page",
        ("browser", "drag") => "Drag on a page",
        ("browser", "fill") => "Fill in a form",
        (_, "type") => "Type in a page",
        (_, "key") => "Press a key",
        (_, "scroll") => "Scroll a page",
        (_, "read" | "inspect") => "Read a page",
        (_, "snapshot") => "Screenshot a page",
        (_, "js") => "Run a page script",
        (_, "upload") => "Upload to a page",
        (_, "close") => "Close a tab",
        (_, "tabs" | "select") => "Browser tabs",
        ("personal", _) => "Shared Chrome",
        _ => "Browser",
    }
}

fn gmail_title(action: &str) -> &'static str {
    match action {
        "search" | "drafts" => "Search Gmail",
        "message" | "thread" | "attachment" | "draft" | "label" | "labels" => "Read Gmail",
        "send" | "draft_send" => "Send an email",
        "reply" => "Reply to an email",
        "forward" => "Forward an email",
        "draft_create" | "draft_update" => "Draft an email",
        "modify" | "archive" | "trash" | "label_create" | "label_color" => "Organize Gmail",
        _ => "Gmail",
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
    // Code Mode callers can parse the original preview programmatically.
    execute_with_preview(app, r, id, name, a, cancel, None).await
}

pub async fn execute_with_preview(
    app: &App,
    r: &Run,
    id: &str,
    name: &str,
    mut a: Value,
    cancel: &CancellationToken,
    selected: Option<&mut String>,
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
    // A read returns elements[].id. Accept that spelling on input as well
    // so a valid handle never falls back to a click or typing at the cursor.
    if name == "screen"
        && matches!(
            (s(&a["surface"]), s(&a["action"])),
            ("browser" | "personal" | "mac", "click" | "type")
                | ("browser", "key" | "upload" | "select")
                | ("mac", "scroll" | "set_value")
        )
        && let Some(fields) = a.as_object_mut()
        && let Some(target) = fields.remove("id").filter(|v| !v.is_null())
    {
        ensure!(!s(&target).trim().is_empty(), "Expected an element ID");
        ensure!(
            fields
                .get("element")
                .is_none_or(|e| e.is_null() || e == &target),
            "Conflicting element and id. Use one ID from the latest read."
        );
        fields.insert("element".into(), target);
    }
    if name == "screen" && a["surface"] == "browser" && a["action"] == "hover" {
        a["action"] = json!("move");
    }
    // A two-point drag uses the same WebKit validation as a longer path.
    if name == "screen"
        && a["surface"] == "browser"
        && a["action"] == "drag"
        && a["path"].is_null()
        && let Some(fields) = a.as_object_mut()
        && fields.get("from").is_some_and(Value::is_object)
        && fields.get("to").is_some_and(Value::is_object)
    {
        let path = json!([fields.remove("from"), fields.remove("to")]);
        fields.insert("path".into(), path);
    }
    // A Mac field replacement must never fall back to typing at the cursor.
    // Canonicalize before authorization and the persistent input journal.
    if name == "screen" && a["surface"] == "mac" && a["action"] == "set_value" {
        ensure!(
            !s(&a["element"]).trim().is_empty() && a["value"].is_string(),
            "Use set_value with a focused field's element ID and a string value."
        );
        ensure!(
            a["text"].is_null() || a["text"] == a["value"],
            "Conflicting text and value. Supply one value."
        );
        a["action"] = json!("type");
        a["text"] = a["value"].take();
    }
    // Bind Cargo's approval digest and the worker to the very same folder.
    // Hold the lease until the command finishes or its job takes ownership.
    let selection = (name == "workspace" && !matches!(s(&a["op"]), "fork" | "snapshot"))
        .then(|| workspace::Selection::new(app, r, &a))
        .transpose()?;
    let r = selection.as_ref().map_or(r, |selected| &selected.run);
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
                help["preview"] = json!(
                    "Long Bash or Code Mode output may show selected lines. Read the original with memory recall or read and source_id. Use # CCM_FULL in Bash or // CCM_FULL in Code Mode for the usual 8 KiB head/tail preview."
                );
                let topic = &a["topic"];
                if r.protected {
                    help["approval"] = json!(
                        "Cargo fetch requires owner approval. If it returns a job, continue independent work then wait for job:ID."
                    );
                } else {
                    help["code"]["screen"] = json!(
                        "For dependent actions use screen(args). If it throws, check error.result and error.operation_id before retrying. In foreground Code Mode, print or return a screen snapshot object to see the image. For a known browser tab: return screen({surface:'browser',tab,action:'snapshot',resolution:'points'})"
                    );
                }
                let shared: &[&str] = match s(topic) {
                    "bash" | "code" => &["background", "output", "preview"],
                    "fetch" => &["approval"],
                    "image" | "wait_file" => &["paths"],
                    _ => &[],
                };
                focused_help(help, topic, shared)
            }
            "jobs" => json!({
                "list":"Pass {} to see recent jobs with their status, source IDs and a short failure summary, plus fork IDs, subagents, open questions and this task's remaining budget.",
                "result":"Pass {job:ID} for one job's full result. Read its complete output with memory read and the source_id.",
                "input":"Send {job,stdin} to an interactive job. Include a newline when needed. Use {job,eof:true} to close stdin.",
                "signal":"Use {job,signal} with INT, TERM or KILL to interrupt or stop one of your running jobs.",
                "wait":"Call wait with {for:'job:ID'} or {for:'child:ID'} for completion without polling."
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
                "event":"Set for to job, job:ID, child, child:ID, answer or any. Use the returned job or child ID. No polling.",
                "timer":"Use {for:'timer',seconds:60}, {until:'19:00',zone:'Europe/Kyiv'} or until with an RFC3339 offset. HH:MM defaults to Mac time. Only HH:MM accepts an IANA zone. Choose one time field, up to one year and before the Persistent deadline.",
                "checks":"For repeated checks, anchor each wait to the original cadence and skip missed slots. Check the cutoff before waiting again. A past HH:MM rolls over to tomorrow.",
                "behavior":"seconds alone waits for any event or timeout. An event with a timeout resumes on the first. User input may wake the chat early. This never wakes the Mac.",
                "note":"Briefly tell the user what you will do next in their language. Omit private details."
            }),
            "config" => json!({
                "get":"Read the global preferences with {}. See memory stats for the effective window, which also respects the model limit.",
                "set":"Only when the owner explicitly asks. Supply one or both fields. Changes persist and apply on the next request or delegation. Zero max_subagents disables new agents. Keep selected context within context_window using memory edits. Supply auto_compact:false to fail a request that would not fit instead of leaving out the oldest work.",
                "agents":"Queued, running, waiting and paused agents count until finished. Zero disables new agents.",
                "defaults":config::Config::default(),
            }),
            "memory" => {
                let mut help = helix_memory::help();
                help["video"] = json!(
                    "When native video is unavailable, use {op:'video',id} for metadata. Add start_seconds, end_seconds and optional fps (default 1) to see silent frames from that interval."
                );
                help
            }
            "gmail" => helix_gmail::help(),
            "document" => {
                let topic = &a["topic"];
                let help = documents::tool::help(s(topic));
                let shared: &[&str] = match s(topic) {
                    "edit" | "create" | "image" => &["locations", "links", "models"],
                    _ => &["locations", "links"],
                };
                match s(topic) {
                    "check" | "simulate" | "export" => focused_help(help, &json!("models"), shared),
                    _ => focused_help(help, topic, shared),
                }
            }
            "schedule" => {
                json!({"fields":"{title,prompt,date:YYYY-MM-DD,time:HH:MM,zone:IANA,repeat:once|daily|weekdays|weekly,wake?:bool}. Uses the current account, model and effort. Each run starts in a new chat. Set wake only if the owner wants the Mac to wake up.",
                       "trigger":"Start on an event instead: {title,prompt,trigger:{type:'mail',query:Gmail search}} or {type:'folder',path:absolute folder}, daily_limit? in trigger (default 20 runs). Omit date, time and repeat. The run gets a list of the new messages or changed files. Only events after creation count. Save output outside the watched folder, or the task starts itself again.",
                       "local_time":chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                       "local_zone":helix_calendar::local_zone(),
                       "workspace":if r.standalone() { "A separate task folder shared by this schedule's runs. Include all instructions needed for a fresh start." } else { "The current project folder." }})
            }
            "artifact" => artifact::help(),
            "screen" => screen_help(&a["topic"])?,
            "extensions" => helix_extensions::help(),
            "agent" => {
                let mut help = json!({"task":"Give the subagent a concrete assignment, including the user’s constraints.","files":"Optional array of relevant file paths. They guide the subagent in the shared workspace.","budget":"Optional positive number of model decisions, taken from your remaining budget. Defaults to half of what you can share; you keep one request to read results. Unused requests return to you when the agent ends.","workspace":"shared (default) edits the caller’s directory directly. Use fork or {mode:'fork',from?:snapshotOrForkId} for an independent APFS copy. Omitting from copies the current directory.",
                       "results":"Wait for child:ID. A fork receipt gives fork, path and base_snapshot. The child event adds result_snapshot and changes. Inspect workspace fork diff, then apply selected files or discard when idle."});
                agents::help(app, r, &mut help).await?;
                help
            }
            _ => json!(definitions(r)),
        }),
        "config" => config::tool(app, r, a).await,
        "research" => research::search(app, r, cancel, &a).await,
        "ask" => {
            app.transaction(|db| Ok(json!({"accepted":true,"question":ask(db,r,&a["questions"])?})))
        }
        "memory" if a["op"] == "video" => media::frames(app, r, &a, cancel).await,
        "memory"
            if matches!(
                s(&a["op"]),
                "read" | "bytes" | "image" | "search" | "recall"
            ) =>
        {
            sources::tool(app, r, &a, cancel).await
        }
        "memory" if matches!(s(&a["op"]), "stats" | "plan") => {
            let (_publication, settings) = config::snapshot(&app.root);
            let db = app.db.lock();
            r.check(&db)?;
            if a["op"] == "stats" {
                inference::context_state(&db, r, &app.root, &settings)
            } else {
                inference::context_plan(&db, r, &app.root, &a, &settings)
            }
        }
        "memory" => {
            sources::edit(app, r, cancel, |db, memory| {
                let replaces = match s(&a["op"]) {
                    "edit" | "compact" => !a["note"].is_null(),
                    "undo" | "restore" => true,
                    _ => false,
                };
                // With `base`, the memory compares the version itself.
                if replaces && a["base"].is_null() {
                    notes::seen(app, db, r)?;
                }
                memory.command(a.clone())
            })
            .await
        }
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
                    json!({"jobs":[one(&db,"SELECT json_object('id',id,'fork',fork,'status',status,'result',json(result)) FROM jobs WHERE run=? AND id=?",[r.id.as_str(),job])?]}),
                );
            }
            // Other calls of this turn may have changed the budget.
            let r = Run::get(&db, &r.id)?;
            let jobs = rows(
                &db,
                "SELECT json_object('id',id,'fork',fork,'status',status,'result',json(result)) FROM jobs WHERE run=? ORDER BY rowid DESC LIMIT 30",
                [&r.id],
            )?;
            Ok(json!({
                "jobs":jobs.iter().map(job_summary).collect::<Vec<_>>(),
                "agents":rows(&db,"SELECT json_object('id',id,'fork',fork,'status',status,'turns',turns,'budget',budget) FROM runs WHERE parent=?",[&r.id])?,
                "open_questions":rows(&db,"SELECT json_quote(id) FROM questions WHERE run=? AND status='open'",[&r.id])?,
                "turns_left":r.budget-r.turns,"deadline":r.deadline,"now":now()
            }))
        }
        "agent" => spawn_child(app, r, id, &a, progress, cancel).await,
        "workspace" => {
            match helix_worker::operation(&a)? {
                helix_worker::Operation::Version => {
                    ensure!(
                        a["folder"].is_null() && r.folder.is_none(),
                        "Snapshots and forks apply to the primary folder only"
                    );
                    return workspace::execute(app, r, a, cancel).await;
                }
                helix_worker::Operation::Edit => workspace::baseline(app, r, cancel).await?,
                helix_worker::Operation::Read => (),
            }
            let selection = selection.context("Missing workspace selection")?;
            if a["background"] == true || a["op"] == "wait_file" || a["interactive"] == true {
                ensure!(a["op"] != "image", "View images in the foreground");
                start_job(app, selection, id, auth)
            } else {
                work(app, &selection.run, id, auth, cancel, false, selected).await
            }
        }
        "extensions" => {
            if matches!(s(&a["op"]), "tools" | "schema" | "call") {
                workspace::baseline(app, r, cancel).await?;
            }
            let sessions = {
                let db = app.db.lock();
                r.check_effect(&db)?;
                // A mode switch can occur between authorization and pool admission.
                ensure!(
                    !protected_mode(&db)?,
                    "Extensions unavailable in Protected Mode"
                );
                app.extensions
                    .lock()
                    .for_run_with_home(&r.id, &app.root, &r.cwd, &app.home)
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
                .execute_signed_in(
                    auth.into_args(),
                    cancel.clone(),
                    &path,
                    slots,
                    &app.sign_ins,
                )
                .await;
            if !path.exists() {
                return result;
            }
            let mut data = result
                .unwrap_or_else(|e| json!({"error":clip(&e.to_string(),2048),"operation_id":id}));
            let archived = async {
                if path.metadata()?.len() == 0 {
                    return Ok(None);
                }
                let slot = r
                    .history(&app.db.lock(), &app.root)
                    .reserve_file()?
                    .on_discard(crate::store::discard_copy);
                let stderr = path.clone();
                let copy = tokio::task::spawn_blocking(move || slot.copy(&stderr)).await??;
                app.transaction(|db| {
                    copy.finish(
                        &Run::get(db, &r.id)?.history(db, &app.root),
                        id,
                        "MCP stderr",
                        false,
                    )
                })
                .map(Some)
            };
            // The call has ended. Losing its log must not hide its result.
            match archived.await {
                Ok(None) => {}
                Ok(Some(source)) => data["source_id"] = json!(source),
                Err::<_, anyhow::Error>(error) => {
                    data["stderr_error"] = json!(clip(&error.to_string(), 2048));
                }
            }
            let _ = fs::remove_file(path);
            Ok(data)
        }
        "document" => documents::tool::execute(app, r, id, auth.into_args(), cancel).await,
        "schedule" => schedule(app, r, id, auth).await,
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
    if job["fork"].is_string() {
        summary["fork"] = job["fork"].clone();
    }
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

async fn spawn_child(
    app: &App,
    parent: &Run,
    id: &str,
    args: &Value,
    progress: Option<String>,
    cancel: &CancellationToken,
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
    let config = &args["workspace"];
    let kind = agents::chosen(app, parent, args).await?;
    // Check before cloning, then check again in the transaction that
    // reserves the budget. Concurrent Code Mode calls can fill the last slot.
    fn available(db: &Connection, limit: usize, parent: &Run) -> Result<i64> {
        ensure!(
            limit > 0,
            "Subagents are disabled. Continue the task yourself."
        );
        let active: usize = db.query_row(
            "SELECT count(*) FROM runs WHERE parent=? AND status IN ('ready','running','waiting','paused')",
            [&parent.id],
            |row| row.get(0),
        )?;
        ensure!(
            active < limit,
            "This task has {active} unfinished subagents (limit {limit}). Use wait with {{for:'child'}} or continue independently."
        );
        // Earlier calls of this turn may have reserved or returned requests.
        let current = Run::get(db, &parent.id)?;
        // The lead keeps at least one request to read its children's results.
        let remaining = current.budget - current.turns - 1;
        ensure!(
            remaining > 0,
            "No request budget left to share with an agent"
        );
        Ok(remaining)
    }
    let limit = config::load(&app.root)?.max_subagents;
    available(&app.db.lock(), limit, parent)?;
    let publish = {
        let (app, parent, id, cancel) =
            (app.clone(), parent.clone(), id.to_owned(), cancel.clone());
        let (task, files) = (task.to_owned(), files.to_vec());
        move |db: &Connection, mut receipt: Value, limit: usize| {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            parent.check(db)?;
            let remaining = available(db, limit, &parent)?;
            let id = id.as_str();
            // A linked folder selected for one Code Mode invocation is not
            // the child's primary workspace or its snapshot baseline.
            let cwd = receipt["path"]
                .as_str()
                .or_else(|| parent.cwd.to_str().filter(|_| parent.folder.is_none()));
            let fork = receipt["fork"].as_str().or(parent.fork.as_deref());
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
            "INSERT INTO runs(id,thread,parent,root_run,cwd,account,gmail,mode,effort,model,context_window,grants,status,started,budget,instructions,scheduled,fork)
             SELECT ?1,thread,id,root_run,coalesce(?5,cwd),account,gmail,mode,effort,model,context_window,'[]','ready',?2,?3,instructions,scheduled,?6 FROM runs WHERE id=?4",
            params![id, now(), budget, parent.id, cwd, fork],
        )?;
            if let Some(kind) = &kind {
                db.execute(
                    "UPDATE runs SET instructions=?1,effort=coalesce(?2,effort) WHERE id=?3",
                    params![kind.instructions(&parent.instructions), kind.effort, id],
                )?;
                receipt["type"] = json!(kind.name);
            }
            let child = Run::get(db, id)?;
            child
                .history(db, &app.root)
                .assignment(&parent.id, &task, &files)?;
            event(
                db,
                id,
                "activity",
                &task,
                json!({"tool":"agent","parent":parent.id,"title":progress,"fork":child.fork,"type":receipt["type"]}),
            )?;
            receipt["child"] = json!(id);
            receipt["budget"] = json!(budget);
            Ok(receipt)
        }
    };
    let result = if config.is_null() || config == "shared" {
        workspace::baseline(app, parent, cancel).await?;
        let (_publication, settings) = config::snapshot(&app.root);
        let limit = settings?.max_subagents;
        app.transaction(|db| publish(db, json!({"workspace":"shared"}), limit))?
    } else if config == "fork" || config["mode"] == "fork" {
        let mut fork = workspace::agent_fork(app, parent, id, config, cancel, publish).await?;
        fork["workspace"] = json!("fork");
        fork
    } else {
        bail!("Use workspace shared, fork or {{mode:'fork',from?:id}}")
    };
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

fn start_job(
    app: &App,
    selection: workspace::Selection,
    id: &str,
    auth: Authorized,
) -> Result<Value> {
    let r = &selection.run;
    app.transaction(|db| {
        r.check(db)?;
        db.execute(
            "INSERT INTO jobs(id,run,revision,args,status,started,fork) VALUES(?,?,?,?,'queued',?,?)",
            params![id, r.id, r.revision, auth.args().to_string(), now(), r.fork],
        )?;
        event(
            db,
            &r.id,
            "job",
            "Background job queued",
            json!({"job":id,"tool":auth.args()["op"],"status":"running","fork":r.fork}),
        )?;
        Ok(())
    })?;
    let receipt = json!({"job":id,"status":"queued","fork":r.fork});
    spawn_job(app, selection, id, auth);
    Ok(receipt)
}

/// Run an owner-approved request as its already recorded job.
pub fn start_approved(app: &App, id: &str) -> Result<()> {
    let (selection, auth) = match (|| -> Result<_> {
        let (run, auth) = app.transaction(|db| policy::approved(db, id, &app.root))?;
        let selection = workspace::Selection::new(app, &run, auth.args())?;
        Ok((selection, auth))
    })() {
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
            &selection.run.id,
            "job",
            "Approved job started",
            json!({"job":id,"tool":auth.args()["op"],"status":"running"}),
        )
    })?;
    spawn_job(app, selection, id, auth);
    Ok(())
}

fn spawn_job(app: &App, selection: workspace::Selection, id: &str, auth: Authorized) {
    let r = &selection.run;
    let token = app.shutdown.child_token();
    let key = format!("{}:{id}", r.id);
    app.jobs.lock().insert(key.clone(), token.clone());
    let (app, job) = (app.clone(), id.to_owned());
    tokio::spawn(async move {
        let run = &selection.run;
        let start = Instant::now();
        let mut selected = String::new();
        let mut data = work(&app, run, &job, auth, &token, true, Some(&mut selected))
            .await
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        data["job"] = json!(job);
        data["fork"] = json!(run.fork);
        data["duration_ms"] = json!(start.elapsed().as_millis());
        // The outcome is what was true when the work ended, not when a full
        // disk finally let it be stored.
        let (stopping, stopped) = (app.shutdown.is_cancelled(), token.is_cancelled());
        let done = runtime::settle(&app, |db| {
            let mut data = data.clone();
            let state = Run::get(db, &run.id)?;
            // A service stop interrupts a job, but its owner still needs that event on restart.
            let interrupted = stopping && state.status != "cancelled";
            let status = if interrupted {
                data["error"] =
                    json!("Interrupted by service shutdown. Inspect results before retrying.");
                "interrupted"
            } else if stopped || state.revision != run.revision || state.status == "cancelled" {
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
                && (!stopped || interrupted)
            {
                if status == "completed" && !selected.is_empty() {
                    sources::select_preview(&mut data, selected.clone());
                }
                notify(db, &run.id, &format!("job:{job}"), "job", &data)?;
            }
            Ok(())
        })
        .await;
        if done.is_err() {
            eprintln!("Unable to record a background result");
        }
        drop(selection);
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
    selected: Option<&mut String>,
) -> Result<Value> {
    let args = auth.into_args();
    // A restored approval can enqueue a job before runtime dispatch starts.
    if background
        && let Some(ready) = app.worker_start.get()
        && !ready.is_cancelled()
    {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("Cancelled"),
            _ = ready.cancelled() => {}
        }
    }
    // Nested callbacks return their text directly to the calling script.
    // Only model-facing jobs have a separate preview selection.
    let mut job = code::Job::start(
        app,
        r,
        id,
        background,
        args["op"] == "code",
        selected.is_some(),
        cancel,
    )
    .await?;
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
            Ok(Some(r.context(db, &app.root)?.plan_checkout()?))
        } else {
            Ok(None)
        }
    })?;
    let (notes, worker) = {
        let (app, run) = (app.clone(), r.id.clone());
        let scratch = helix_worker::needs_scratch(&args);
        tokio::task::spawn_blocking(move || -> Result<_> {
            let notes = notes.map(helix_memory::CheckoutPlan::create).transpose()?;
            let mut worker = app.worker.clone();
            if let Some(checkout) = &notes {
                worker = worker.with_context_dir(checkout.path())?;
            }
            if scratch {
                worker = scratch::worker(&app, &run, &worker)?;
            }
            Ok((notes, worker))
        })
        .await??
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
    let op = s(&args["op"]).to_owned();
    // Keep only a short search key when handing ownership of the call to the worker.
    let command = selected
        .as_ref()
        .and_then(|_| sources::preview_command(&args));
    if matches!(op.as_str(), "bash" | "patch" | "fetch") {
        job.observe(cancel).await?;
    }
    let result = worker
        .execute_with_tools(id, &r.cwd, &path, args, cancel.clone(), Some(&mut job))
        .await;
    app.unconfined.lock().remove(id);
    let mut data = result.unwrap_or_else(|e| json!({"error":e.to_string()}));
    job.finish(&mut data, cancel).await;
    if r.fork.is_some() {
        data["fork"] = json!(r.fork);
    }
    let image = op == "image" && data["ok"] == true;
    let output = if path.is_file() {
        Some(sources::spool(app, r, &path, image, &mut data, command.zip(selected)).await?)
    } else {
        None
    };
    let edits = if let Some(notes) = notes {
        let edit = tokio::task::spawn_blocking(move || notes.finish()).await?;
        Some(
            async {
                let edit = edit?;
                let excerpts = helix_memory::Excerpts::default();
                if edit.needs_excerpts() {
                    let db = app.db.lock();
                    r.check(&db)?;
                    r.context(&db, &app.root)?
                        .with_excerpts(&excerpts)
                        .prepare_checkout_excerpts(&edit)?;
                }
                Ok::<_, anyhow::Error>((edit, sources::read_excerpts(excerpts, cancel).await?))
            }
            .await,
        )
    } else {
        None
    };
    let saved = app.transaction(|db| {
        let state = Run::get(db, &r.id)?;
        let history = state.context(db, &app.root)?;
        if let Some(file) = output {
            let label = if image { "Image" } else { &op };
            data["source_id"] = json!(file.finish(&history, id, label, !image && !r.scheduled)?);
        }
        if let Some(edits) = edits
            && !cancel.is_cancelled()
            && state.revision == r.revision
        {
            match edits.and_then(|(edit, excerpts)| {
                if edit.edits_note() {
                    notes::seen(app, db, r)?;
                }
                history.with_excerpts(&excerpts).apply_checkout(edit)
            }) {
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

// Block duplicate deliveries across recovery and between a task and its agents,
// including display-name changes.
// A label, draft or message can change again in another mail client. Its old
// outcome stays in history without locking future edits to that mailbox.
fn blocked_mail(db: &Connection, r: &Run, account: &str, args: &Value) -> Result<Option<Value>> {
    let action = s(&args["action"]);
    let delivery = matches!(action, "send" | "reply" | "forward" | "draft_send");
    let key = delivery.then(|| delivery_key(account, args.clone()));
    let mut statement = db.prepare_cached(
        "SELECT id,status,run,request FROM effects WHERE account=?1 COLLATE NOCASE
           AND (status='executing' OR (?2 AND (status='unknown' OR (status='confirmed'
             AND run IN (SELECT id FROM runs WHERE root_run=?3)))))
           AND json_extract(request,'$.action')=?4 ORDER BY rowid DESC",
    )?;
    let mut rows = statement.query(params![account, delivery, r.root_run, action])?;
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

fn screen_help(topic: &Value) -> Result<Value> {
    let shared: &[&str] = match s(topic) {
        "browser" => &["actions", "web", "key", "js", "snapshot"],
        "personal" => &["actions", "web"],
        "mac" => &["actions", "key", "snapshot"],
        _ => &["actions"],
    };
    Ok(focused_help(
        serde_json::from_str(include_str!("../macos/Browser/help.json"))?,
        topic,
        shared,
    ))
}

/// Build a separate read so the service can confirm the action first. Never
/// pass the input payload, element or coordinates on to the observation.
fn screen_observation(args: &Value) -> Result<Option<Value>> {
    let action = s(&args["action"]);
    let surface = s(&args["surface"]);
    let settle = args.get("settle_ms").filter(|v| !v.is_null());
    if let Some(ms) = settle {
        // Check before dispatching a click or a form edit, even though the
        // delay only applies to the separate observation.
        ensure!(
            surface == "browser"
                && (!args["observe"].is_null() || matches!(action, "read" | "snapshot" | "sample"))
                && ms.as_f64().is_some_and(|v| (0.0..120_000.0).contains(&v)),
            "Use settle_ms from 0 to under 120000 with a Helix browser read, snapshot, sample or observe."
        );
    }
    let Some(observe) = args.get("observe").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let supported = matches!(
        (surface, action),
        ("browser" | "mac", "click" | "type" | "key" | "scroll")
            | (
                "browser",
                "open" | "navigate" | "reload" | "select" | "status" | "fill" | "move" | "drag"
            )
            | ("mac", "focus" | "activate" | "fill")
    );
    ensure!(
        supported && matches!(s(observe), "read" | "snapshot"),
        "Use observe:'read' or 'snapshot' with Helix browser navigation or status, Mac focus or input on either surface."
    );
    let mut request = json!({"surface":surface,"action":observe});
    if let Some(ms) = settle {
        request["settle_ms"] = ms.clone();
    }
    if surface == "mac" {
        request["bundle"] = args["bundle"].clone();
    } else if action != "open" {
        request["tab"] = args["tab"].clone();
    }
    if observe == "snapshot" {
        if surface == "browser"
            && matches!(
                action,
                "open" | "navigate" | "reload" | "click" | "move" | "drag"
            )
            && args["rect"].is_null()
            && args["compare"].is_null()
        {
            request["empty_fields"] = json!(true);
        }
        ensure!(
            args["format"].is_null() || matches!(s(&args["format"]), "png" | "jpeg"),
            "Use png or jpeg for the snapshot format."
        );
        if !args["resolution"].is_null() {
            ensure!(
                surface == "browser" && matches!(s(&args["resolution"]), "native" | "points"),
                "Use resolution:'points' or 'native' for Helix browser snapshots."
            );
            request["resolution"] = args["resolution"].clone();
        }
        for key in ["rect", "compare", "format"] {
            if !args[key].is_null() {
                request[key] = args[key].clone();
            }
        }
    }
    Ok(Some(request))
}

async fn screen_action(
    app: &App,
    r: &Run,
    operation: Option<&str>,
    request: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let result = app.broker.execute(r, request, operation, cancel, app).await;
    let Some(id) = operation else { return result };
    let outcome = match &result {
        Ok(data) if data["outcome_unknown"] == true => WriteOutcome::Unknown,
        Ok(data) if data["ok"] == true => WriteOutcome::Confirmed,
        Ok(data) if data["ok"] == false => WriteOutcome::Rejected,
        _ => WriteOutcome::Unknown,
    };
    confirmed(app, r, id, outcome, result)
}

/// A form has one model call but each edit gets its own durable receipt.
/// Only pass type actions to the UI. Submitting the form is a separate step.
async fn fill_form(
    app: &App,
    r: &Run,
    id: &str,
    mut args: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Field {
        #[serde(alias = "id")]
        element: String,
        #[serde(alias = "value")]
        text: String,
    }
    let target = match s(&args["surface"]) {
        "browser" => "tab",
        "mac" => "bundle",
        _ => bail!("Use fill in the Helix browser or a Mac app."),
    };
    let fields: Vec<Field> = serde_json::from_value(args["fields"].take())
        .context("Pass fields as an array of {element, text} pairs.")?;
    let destination = required(&args, target)?;
    let mut seen = std::collections::HashSet::new();
    ensure!(
        !fields.is_empty()
            && fields
                .iter()
                .all(|f| !f.element.trim().is_empty() && seen.insert(&f.element)),
        "Pass a different element ID for each field."
    );
    for (i, field) in fields.iter().enumerate() {
        let operation = format!("{id}:field:{i}");
        let mut edit = json!({"surface":args["surface"],"action":"type",(target):destination,
                              "element":field.element,"text":field.text});
        if target == "bundle" {
            edit["focus_field"] = json!(true);
        }
        let mut data = screen_action(app, r, Some(&operation), edit, cancel)
            .await
            .map_err(|error| {
                anyhow::anyhow!("{i} fields matched. {error:#} Check the form before retrying.")
            })?;
        ensure!(
            data.is_object(),
            "Missing field result. Check the form before retrying."
        );
        if data["ok"] != true || data["matches"] != true {
            let error = data["error"].as_str().unwrap_or("The value did not match.");
            let message = format!("Field {}: {error} Check the form before retrying.", i + 1);
            data["partial"] = json!(i > 0 || data["ok"] == true);
            data["ok"] = json!(false);
            data["filled"] = json!(i);
            data["error"] = json!(message);
            return Ok(data);
        }
    }
    Ok(json!({"ok":true,"filled":fields.len()}))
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
    ensure!(
        surface != "mac" || action != "type" || a["focus_field"].is_null(),
        "Use fill with explicit field IDs to move focus. Plain type requires the focused field."
    );
    if action == "help" {
        let mut help = screen_help(&a["surface"])?;
        help["ok"] = json!(true);
        return Ok(help);
    }
    if surface == "browser" && matches!(action, "keydown" | "keyup" | "key_down" | "key_up") {
        bail!(
            "Use action:'key' with key or simultaneous keys and duration_ms. Helix releases them automatically."
        );
    }
    if matches!(surface, "browser" | "personal") && action == "click" && !a["element"].is_null() {
        // Both web adapters activate an element with a DOM click, ignoring pointer options.
        let modifiers = &a["modifiers"];
        ensure!(
            (a["button"].is_null() || a["button"] == "left")
                && (modifiers.is_null() || modifiers.as_array().is_some_and(Vec::is_empty))
                && (a["count"].is_null() || a["count"].as_f64() == Some(1.0))
                && (a["duration_ms"].is_null() || a["duration_ms"].as_f64() == Some(0.0)),
            "An element ID supports only a single plain left click. For a right click, modifiers or a hold, use x,y without an ID in the Helix browser."
        );
    }
    let observation = screen_observation(&a)?;
    let may_submit = matches!(action, "click" | "key");
    let tab_status = surface == "browser" && action == "status";
    if !app.broker.available()
        && app.transaction(|db| {
            r.check_effect(db)?;
            if !app.broker.arm_wait() {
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
            | "move"
            | "drag"
            | "upload"
            | "close"
            | "open"
            | "navigate"
            | "reload"
            | "key"
            | "scroll"
            | "activate"
            | "focus"
            | "js"
    ) || selects_option(&a);
    let mut data = if action == "fill" {
        fill_form(app, r, id, a, cancel).await?
    } else {
        screen_action(app, r, mutating.then_some(id), a, cancel).await?
    };
    if let Some(mut request) = observation {
        if data["ok"] != true || data["loading"] == true || data["download"] == true {
            return Ok(data);
        }
        // A passive status query can address an unselected tab. Never
        // select it or dispatch a capture against the current tab instead.
        if tab_status && data["selected"] != true {
            data["observation_error"] = json!("Select this tab before requesting a view.");
            return Ok(data);
        }
        if request["surface"] == "browser" && request["tab"].is_null() {
            request["tab"] = data["tab"].clone();
        }
        if may_submit && request["settle_ms"].is_null() {
            // An explicit delay runs in WebKit so hidden pages keep animating.
            // Give asynchronous form responses and short transitions a chance
            // to land. The input is already recorded and the broker is free.
            tokio::select! {
                _ = cancel.cancelled() => return Ok(data),
                _ = tokio::time::sleep(Duration::from_millis(180)) => {}
            }
        }
        // Recheck the live task and selected tab or foreground app on a
        // separate dispatch. A lost focus must never trigger reactivation.
        let view: Result<()> = async {
            let mut view = app.broker.execute(r, request, None, cancel, app).await?;
            ensure!(
                view["ok"] == true,
                "{}",
                view["error"].as_str().unwrap_or("Check the view again.")
            );
            sources::screen(app, r, id, &mut view).await?;
            if let Value::Object(fields) = view {
                for (key, value) in fields {
                    if key != "ok" {
                        data[key] = value;
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = view {
            data["observation_error"] = json!(error.to_string());
        }
    } else {
        sources::screen(app, r, id, &mut data).await?;
    }
    Ok(data)
}

// The calendar change, operation ID and receipt commit together.
async fn schedule(app: &App, r: &Run, id: &str, auth: Authorized) -> Result<Value> {
    let args = auth.into_args();
    let mut request = json!({
        "title":required(&args,"title")?,"prompt":required(&args,"prompt")?,
        "wake":args["wake"]==true,"mode":r.mode,"model":r.model,"effort":r.effort,
        "project":if r.standalone() { calendar::TASK_FOLDER } else { &r.project },
        "account":r.account,"gmail":r.gmail
    });
    if args["trigger"].is_null() {
        for key in ["zone", "time", "date", "repeat"] {
            request[key] = json!(required(&args, key)?);
        }
    } else {
        request["trigger"] = args["trigger"].clone();
        if r.gmail.is_none() {
            request["gmail"] = json!(triggers::mailbox(app));
        }
        triggers::resolve(app, &mut request).await?;
    }
    let result = app.transaction(|db| {
        r.check_effect(db)?;
        calendar::check_mode(app, db, "create", &request)?;
        intent(db, r, id, &r.account, &request)?;
        let task = helix_calendar::command(db, "create", request, now())?;
        db.execute(
            "UPDATE effects SET status='confirmed',confirmation=? WHERE id=?",
            params![json!({"schedule":task["id"]}).to_string(), id],
        )?;
        let mut receipt =
            json!({"schedule":task["id"],"next_due":task["next_due"],"zone":task["zone"]});
        if !task["trigger"].is_null() {
            receipt["trigger"] = task["trigger"].clone();
        }
        Ok(receipt)
    })?;
    app.schedule.notify_one();
    app.triggers.notify();
    Ok(result)
}
