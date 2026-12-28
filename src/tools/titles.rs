//! Activity labels and optional progress text for the timeline.
use super::screen::selects_option;
use crate::{Value, clip, documents, media, s};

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
        "schedule" if a["op"] == "list" => "Listing scheduled tasks",
        "schedule" if a["op"] == "get" => "Reading a scheduled task",
        "schedule" => "Scheduling a task",
        "config" if a["op"] == "set" => "Changing Helix settings",
        "config" => "Checking Helix settings",
        "memory" => "Working with saved context",
        "agent" => "Starting an agent",
        "ask" => "Asking a question",
        "screen" if selects_option(a) => "Choose an option",
        "screen" => screen_title(s(&a["surface"]), s(&a["action"])),
        "artifact" => "Creating an interactive view",
        "extensions" => "Loading an extension",
        "jobs" if a["op"] == "cancel" => "Stopping an agent",
        "jobs" if a["op"] == "steer" => "Sending an agent a follow-up",
        "jobs" if a["op"] == "continue" => "Continuing an agent’s task",
        "jobs" => "Checking background work",
        "wait" => "Waiting for an event",
        _ => "Loading tool details",
    }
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
        ("browser", "console") => "Read the page console",
        ("browser", "network") => "Read network requests",
        ("browser", "inspect") => "Inspect page elements",
        ("browser", "viewport") => "Resize the browser viewport",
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
