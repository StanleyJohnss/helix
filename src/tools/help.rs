//! Detailed tool references, optionally narrowed to one operation or surface.
use super::{AGENT_NAME, AGENT_TITLE, definitions};
use crate::{App, Result, Run, Value, agents, artifact, config, documents, json, required, s};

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

pub(super) fn screen(topic: &Value) -> Result<Value> {
    let shared: &[&str] = match s(topic) {
        "browser" => &["actions", "web", "key", "js", "devtools", "snapshot"],
        "personal" => &["actions", "web"],
        "mac" => &["actions", "key", "snapshot"],
        _ => &["actions"],
    };
    Ok(focused_help(
        serde_json::from_str(include_str!("../../macos/Browser/help.json"))?,
        topic,
        shared,
    ))
}

pub(super) async fn lookup(app: &App, r: &Run, a: &Value) -> Result<Value> {
    Ok(match required(a, "name")? {
        "workspace" => {
            let mut help = helix_worker::help();
            help["preview"] = json!(
                "Long Bash or Code Mode output may show selected lines. Read the original with memory recall or read and source_id. Use # CCM_FULL in Bash or // CCM_FULL in Code Mode for the usual 8 KiB head/tail preview."
            );
            let topic = &a["topic"];
            help["code"]["screen"] = json!(
                "For dependent actions use screen(args). If it throws, check error.result and error.operation_id before retrying. In foreground Code Mode, print or return a screen snapshot object to see the image. For a known browser tab: return screen({surface:'browser',tab,action:'snapshot',resolution:'points'})"
            );
            let shared: &[&str] = match s(topic) {
                "bash" | "code" => &["background", "output", "preview"],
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
            "agent":"Use {op:'cancel',child:ID} to stop one agent and its jobs. Send {op:'steer',child:ID,text} to an active agent or {op:'continue',child:ID,text,budget?} to a completed agent after its result arrives. Continuing shares a fresh budget and keeps its history, settings and original workspace. A discarded fork cannot continue.",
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
            "get":"Use {} or {op:'get'} for global settings and the active custom_theme, if any. Use {op:'get',custom_theme:'id'} to read another custom theme without switching. Appearance fields may be absent before the Mac app first connects.",
            "set":"Only the interactive lead, only when the owner explicitly asks. Supply op:'set' and the fields to change. Settings persist across all chats. Appearance changes apply in the app as soon as active edits allow.",
            "context_window":"Positive integer in tokens. Applies to new requests. See memory stats for the effective model limit. Keep selected context within the window using memory edits.",
            "auto_compact":"Set false to fail oversized requests instead of dropping the oldest work.",
            "max_subagents":"Nonnegative integer per task. Queued, running, waiting and paused agents count until finished. Zero disables new agents.",
            "theme":"An installed theme ID. A direct choice turns off system pairing.",
            "built_in_themes":config::BUILT_INS,
            "mode":"system, light or dark. Single-mode themes keep this choice for other themes.",
            "accent":"Use theme for the authored default, system for the Mac accent, a preset below or #RRGGBB.",
            "accents":config::ACCENTS,
            "accent_send":"Boolean. Tint the Send button with the accent. False keeps the theme's Send color.",
            "custom_theme":"Complete Helix theme object. Use a unique id without path separators. Saves or replaces that custom theme in ~/.helix/themes. Preserve unrelated fields when editing. Include theme with the same id to activate it. Missing colors inherit Instrument.",
            "palettes":"Set modes to both, light or dark. Each light or dark object accepts #RRGGBB for canvas, side (sidebar), surface, well, ink, output, muted, mint, bubble, send, sendInk and syntax.{string,literal,keyword,name,removed}. Keep text contrast at least 4.5:1.",
            "style":"Choose corner (round, painted, cut), radius (0 for square), texture (none, grain, scanlines, grid, halftone, dots, fiber, fineGrain), mark (none, stripe, ticks, brackets, doubleRule, bar) and font families textFace, headFace, monoFace.",
            "example":{"op":"set","custom_theme":{"id":"tide","name":"Tide","modes":"both","light":{"mint":"#005C6A"},"dark":{"mint":"#67DFD4"}},"theme":"tide","accent":"theme","accent_send":true},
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
            json!({"read":"List this account's schedules with {op:'list',project?:ID}. Use {op:'get',id} for the prompt and full details.",
               "fields":"Create with {op?:'create',title,prompt,date:YYYY-MM-DD,time:HH:MM,zone:IANA,repeat:once|daily|weekdays|weekly,wake?:bool}. Uses the current account, model and effort. Each run starts in a new chat. Set wake only if the owner wants the Mac to wake up.",
               "trigger":"Start on an event instead: {title,prompt,trigger:{type:'mail',query:Gmail search}} or {type:'folder',path:absolute folder}, daily_limit? in trigger (default 20 runs). Omit date, time and repeat. The run gets a list of the new messages or changed files. Only events after creation count. Save output outside the watched folder, or the task starts itself again.",
               "local_time":chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
               "local_zone":helix_calendar::local_zone(),
               "workspace":if r.standalone() { "A separate task folder shared by this schedule's runs. Include all instructions needed for a fresh start." } else { "The current project folder." }})
        }
        "artifact" => artifact::help(),
        "screen" => screen(&a["topic"])?,
        "extensions" => helix_extensions::help(),
        "agent" => {
            let mut help = json!({"task":"Give the subagent a concrete assignment, including the user’s constraints.",
               "name":format!("{AGENT_NAME} Optional, up to 32 characters. Examples include Scout and Beacon."),
               "title":AGENT_TITLE,"files":"Optional array of relevant file paths. They guide the subagent in the shared workspace.","budget":"Optional positive number of model decisions, taken from your remaining budget. Defaults to half of what you can share; you keep one request to read results. Unused requests return to you when the agent ends.","workspace":"shared (default) edits the caller’s directory directly. Use fork or {mode:'fork',from?:snapshotOrForkId} for an independent APFS copy. Omitting from copies the current directory.",
               "results":"Wait for child:ID. A fork receipt gives fork, path and base_snapshot. The child event adds result_snapshot and changes. Inspect workspace fork diff, then apply selected files or discard when idle."});
            agents::help(app, r, &mut help).await?;
            help
        }
        _ => json!(definitions(r)),
    })
}
