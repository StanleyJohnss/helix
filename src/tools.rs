//! Tool definitions and dispatch shared by model calls and Code Mode.
use crate::{
    App, CancellationToken, Context, Result, Run, Value, artifact, ask, bail, config, documents,
    ensure, event, inference, json, media, notes, params,
    policy::{self, Decision},
    research, s, sources, waits, workspace,
};

mod agent;
mod code;
mod effects;
mod extensions;
mod help;
mod jobs;
mod mail;
mod screen;
mod titles;

pub(super) use effects::intent;
pub use jobs::control_job;
pub use titles::{status, title};

const AGENT_TITLE: &str = "Optional task title (3–6 words in the chat's language).";
const AGENT_NAME: &str = "Pick an English callsign (1–2 words).";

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
        "Interactive reply (html, chart, diagram, simulation, mockup). Chart data:{labels,series:[{name,values}]}.",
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
            "{op:'plan'} lists revision and output IDs with individual savings and cache costs (alone). Pass hide to estimate a batch. {op:'edit',base:revision,hide:[output IDs],note?:replacement} or show IDs. Keep useful screenshots while they fit. To reduce them, edit once with keep_screen_groups:N for the latest N tool capture groups. index (note and sources), search (query), recall/read/bytes/image (id=source_id), stats, undo, restore, compact, history.",
            json!({"op":text,"id":text,"query":text,"hide":{"type":"array","items":text},"show":{"type":"array","items":text},"steps":{"type":"integer"}}),
        ),
        tool(
            "config",
            "Read global context_window, max_subagents, theme, mode, accent, accent_send, custom_theme with {}. Only the interactive lead may set on explicit owner request. See help.",
            json!({"op":{"enum":["get","set"]}}),
        ),
        artifact,
        tool(
            "wait",
            "Pause after this turn, no polling. for: job:ID, child:ID, job, child, answer or any (default). {for:'timer',seconds:60} or {until:'21:00'} (next HH:MM in an IANA zone or Mac time, or RFC3339 with offset). note: brief next step in the user's language.",
            json!({"for":text,"seconds":{"type":"integer"},"until":text,"zone":text,"note":text}),
        ),
        tool(
            "jobs",
            "List jobs/agents. Use job ID for results, stdin, eof:true or signal (INT/TERM/KILL). With child ID: op cancel, steer an active agent with text, or continue a completed agent with text and optional budget.",
            json!({"job":text,"stdin":text,"signal":text,"child":text,"op":text,"text":text,"budget":{"type":"integer"}}),
        ),
    ];
    if r.parent.is_none() {
        list.push(tool(
            "agent",
            "Delegate here or in an APFS copy (workspace:'fork') -> child ID.",
            json!({"task":text,"title":{"type":"string","description":AGENT_TITLE},
                   "name":{"type":"string","description":AGENT_NAME},
                   "workspace":{"type":["string","object"]}}),
        ));
    }
    list.push(tool(
        "workspace",
        "op:'bash' + command (filter logs with rg -C 3). op:'code' + QuickJS script combines sync bash(command) -> string, patch(diff) -> summary, tool(name,args) -> JSON. Print or return selected evidence. Long jobs: background:true (no &), wait {for:'job:ID'}. Also patch, image, wait_file, fetch (Cargo), snapshot, fork. Help by topic.",
        json!({"op":text,"command":text,"script":text,"action":text,"fork":text,"folder":text,"background":{"type":"boolean"}}),
    ));
    list.extend([
        tool("document", "PDF, Office, text, images, 3D models. op: read, search, show, edit, create, image, check, simulate, export, comments, reply, versions, restore. See help.", json!({"op":text,"path":text})),
        tool("research", "Separate web search without chat history. Include context in query.", json!({"query":text})),
        tool("extensions", "Skills and MCP. Start with op:'catalog'.", json!({"op":text})),
        tool(
            "screen",
            "Helix {surface:'browser',action:'open',url} -> tab. Shared Chrome {surface:'personal',action:'status'} -> tab. Mac {surface:'mac',action:'status'} -> foreground bundle. Use focus for running apps. Pass surface and tab/bundle to read, then click/type with fresh IDs. Helix js takes script. Also key, snapshot, browser drag path:[{x,y},{x,y}]. Dependent Code Mode steps: screen(args) (throws on failure). Verify changes before retrying.",
            json!({"surface":text,"action":text,"tab":text,"bundle":text}),
        ),
        tool("gmail", "Connected mailbox. Use help for actions and write requirements.", json!({"action":text})),
        tool("schedule", if r.standalone() {
            "List schedules (op:'list'), get one (op:'get', id) or schedule fresh chats sharing a new folder. Use help for triggers."
        } else {
            "List schedules (op:'list'), get one (op:'get', id) or schedule fresh chats in this project. Use help for triggers."
        }, json!({"op":text,"id":text,"title":text,"prompt":text})),
    ]);
    list
}

/// A network status code filters HTTP requests. All other status fields
/// are timeline metadata, omitted from arguments and repeat detection.
pub(crate) fn http_status_filter(name: &str, args: &Value) -> bool {
    name == "screen"
        && args["surface"] == "browser"
        && args["action"] == "network"
        && args["status"].is_number()
}

pub(crate) fn strip_progress(name: &str, args: &mut Value) {
    if !http_status_filter(name, args)
        && let Some(fields) = args.as_object_mut()
    {
        fields.remove("status");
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
    r.check(&app.db.lock())?;
    ensure!(a.is_object(), "Tool arguments must be a JSON object");
    let progress = status(&a);
    strip_progress(name, &mut a);
    if name == "screen" {
        screen::normalize(&mut a)?;
    }
    // Hold the lease until the command finishes or its job takes ownership.
    let selection = (name == "workspace" && !matches!(s(&a["op"]), "fork" | "snapshot"))
        .then(|| workspace::Selection::new(app, r, &a))
        .transpose()?;
    let r = selection.as_ref().map_or(r, |selected| &selected.run);
    let prepared = policy::prepare(name, a);
    let auth = match app.transaction(|db| policy::authorize(db, r, id, prepared))? {
        Decision::Allow(auth) => auth,
        Decision::Deny(reason) => bail!(reason),
    };
    ensure!(
        definitions(r).iter().any(|t| t["name"] == name),
        "Tool unavailable in this task"
    );
    let a = auth.args().clone();
    match name {
        "help" => help::lookup(app, r, &a).await,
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
            let data = sources::tool(app, r, &a, cancel).await?;
            let op = s(&a["op"]);
            if matches!(op, "read" | "recall")
                && let Some(source) = data["source"]["id"].as_str()
            {
                app.transaction(|db| {
                    crate::context_samples::reads::memory(db, app, r, id, op, source)
                })?;
            }
            Ok(data)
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
        "jobs" => jobs::execute(app, r, id, &a).await,
        "agent" => agent::spawn_child(app, r, id, &a, progress, cancel).await,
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
                jobs::start_job(app, selection, id, auth)
            } else {
                jobs::work(app, &selection.run, id, auth, cancel, false, selected).await
            }
        }
        "extensions" => {
            workspace::Observation::track(
                app,
                r,
                cancel,
                a["op"] == "call",
                extensions::execute(app, r, id, auth, cancel),
            )
            .await
        }
        "document" => {
            workspace::Observation::track(
                app,
                r,
                cancel,
                matches!(s(&a["op"]), "edit" | "create" | "restore" | "export"),
                documents::tool::execute(app, r, id, auth.into_args(), cancel),
            )
            .await
        }
        "schedule" => effects::schedule(app, r, id, auth).await,
        "gmail" => mail::execute(app, r, id, auth, cancel).await,
        "screen" => screen::execute(app, r, id, auth, cancel).await,
        _ => bail!("Unknown tool"),
    }
}
