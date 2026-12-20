//! Versioned model-selected context and the project evidence store.
//!
//! The service constructs `Memory` from an authenticated run. Neither the model
//! nor an extension passes project, thread, sharing, path or role parameters.

mod archive;
mod context;
mod replay;
mod search;

use std::path::Path;

use anyhow::{Result, bail, ensure};
pub use archive::{
    FileSlot, PreparedFile, ReadPlan, ReadResult, collect, delete_project, delete_thread,
    reassign_thread,
};
pub use context::Checkout;
use rusqlite::Connection;
use serde_json::{Value, json};

// Scope queries bind project, thread and the current descendant run IDs in
// positions 1–3. A child's private thread key equals its own run ID.
const DESCENDANT_FILE: &str =
    "(b.kind='file' AND b.thread=b.run AND b.thread IN (SELECT value FROM json_each(?3)))";

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    replay::backfill(db)
}

pub struct Memory<'a> {
    db: &'a Connection,
    root: &'a Path,
    project: &'a str,
    thread: &'a str,
    run: &'a str,
    descendants: Option<String>,
}

impl<'a> Memory<'a> {
    pub fn new(
        db: &'a Connection,
        root: &'a Path,
        project: &'a str,
        thread: &'a str,
        run: &'a str,
    ) -> Self {
        Self {
            db,
            root,
            project,
            thread,
            run,
            descendants: None,
        }
    }

    /// Only the caller that resolved the run tree supplies these IDs.
    /// Rebuild the list before finishing a detached read.
    #[must_use]
    pub fn with_descendants(mut self, runs: Vec<String>) -> Self {
        self.descendants = (!runs.is_empty())
            .then(|| Value::Array(runs.into_iter().map(Value::String).collect()).to_string());
        self
    }

    /// Only the service may supply these messages. They never enter the editable set.
    pub fn user(&self, key: &str, text: &str) -> Result<String> {
        self.user_item(key, &json!({"role":"user","content":text}))
    }

    pub fn user_item(&self, key: &str, item: &Value) -> Result<String> {
        ensure!(
            item["role"] == "user" && (item["content"].is_string() || item["content"].is_array()),
            "Expected a user message."
        );
        self.record(key, "user", std::slice::from_ref(item))
    }

    /// Preserve the service event and its origin in the next request.
    pub fn signal(&self, key: &str, data: &Value) -> Result<String> {
        self.record(key, "signal", &[evidence("Event", data)?])
    }

    /// The lead agent's assignment must survive local compaction.
    pub fn assignment(&self, parent: &str, task: &str, files: &[Value]) -> Result<String> {
        let request = json!({"delegated_by":parent, "task":task, "files":files});
        let item = json!({
            "role":"assistant",
            "content":format!("[Helix assignment from the lead agent. You share the working directory. Listed files are starting points.]\n{request}")
        });
        self.record("assignment", "signal", &[item])
    }

    /// Store all provider output in order, followed by all local call results.
    /// An incomplete pair is a service recovery obligation and cannot be hidden.
    pub fn exchange(&self, key: &str, output: &[Value], results: &[Value]) -> Result<String> {
        let mut open = std::collections::HashSet::new();
        for item in output {
            ensure!(
                item.is_object()
                    && item.get("role").is_none_or(|r| r == "assistant")
                    && item["type"] != "function_call_output",
                "Invalid provider output item."
            );
            if item["type"] == "function_call" {
                let id = call_id(item)?;
                ensure!(open.insert(id), "Duplicate function call.");
            }
        }
        for result in results {
            ensure!(
                result["type"] == "function_call_output"
                    && result.get("role").is_none()
                    && (result["output"].is_string() || result["output"].is_array())
                    && open.remove(call_id(result)?),
                "Expected one result for each function call."
            );
        }
        ensure!(open.is_empty(), "A function call still needs a result.");
        let items: Vec<_> = output.iter().chain(results).cloned().collect();
        self.record(key, "exchange", &items)
    }

    /// Model-facing interface. The authenticated service decides the scope.
    pub fn command(&self, args: Value) -> Result<Value> {
        match args["op"].as_str() {
            Some("index") => self.index(&args),
            Some("read" | "bytes" | "image" | "search") => {
                self.prepare_read(&args)?.execute(|| false)?.finish(self)
            }
            Some("history") => self.history(&args),
            Some("edit" | "undo" | "restore" | "compact") => self.change(&args),
            Some("stats") => self.stats(),
            Some("help") => Ok(help()),
            _ => bail!("Unknown memory operation. Use help for the available operations."),
        }
    }
}

fn call_id(item: &Value) -> Result<&str> {
    item["call_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Function call ID is missing."))
}

fn evidence(label: &str, value: &Value) -> Result<Value> {
    Ok(json!({
        "role":"assistant",
        "content":format!("[Helix {label}]\n{}", serde_json::to_string(value)?)
    }))
}

pub fn help() -> Value {
    json!({
        "index":"{op:'index',before?:cursor} lists sources including subagent files, the current note, revision and selections. Use hideable IDs to omit whole exchanges, job output or upload bodies from future input.",
        "image":"{op:'image',id} opens an archived image or screenshot for visual inspection. Use the source_id returned by a tool or a subagent as id.",
        "stats":"{op:'stats'} reports stored and active byte counts, hidden payloads and the revision.",
        "read":"{op:'read',id,start?,end?} exact inclusive lines starting at 1. Defaults to 40 lines. A page stops at EOF or 500 lines. Pass next as start to continue.",
        "bytes":"{op:'bytes',id,offset?:0,limit?:16384} base64 byte range from an archived file.",
        "search":"{op:'search',query,before?:cursor} finds literal text in archived sources. Pass next as before to continue.",
        "edit":"{op:'edit',base?:revision,note?:text,hide?:[id],show?:[id],evidence?:[{id,start?,end?}]} replaces supplied note and ordered evidence. Use hide/show with eligible IDs. Only payloads change for uploads and completed jobs.",
        "history":"{op:'history',before?:revision} lists changes. {op:'undo'} or {op:'restore',revision} creates a new revision.",
        "compact":"{op:'compact',keep?:[eligible IDs],note?:text,evidence?:[excerpts]} omits other exchanges, upload bodies and job output. Retains user instructions, status, source pointers and originals.",
        "files":"Bash and Code Mode can edit memory.md and context.json under HELIX_CONTEXT_DIR when available. Archived sources reflect the time they were recorded. Recheck files that may have changed."
    })
}
