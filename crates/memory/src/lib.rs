//! Versioned model-selected context and the project evidence store.
//!
//! The service constructs `Memory` from an authenticated run. Neither the model
//! nor an extension passes project, thread, sharing, path or role parameters.

mod archive;
mod context;
pub mod media;
mod plan;
mod replay;
mod search;

use std::{cell::OnceCell, path::Path};

use anyhow::{Result, bail, ensure};
pub use archive::{
    Collection, CopyPlan, FileSlot, Held, PreparedExchange, PreparedFile, ReadPlan, ReadResult,
    RecordSync, VideoPlan, collect, delete_project, delete_thread, reassign_thread, ripgrep,
};
pub use context::{Checkout, CheckoutEdit, CheckoutPlan, Excerpts, Fit, Oversize, request_budget};
pub use plan::Calibration;
use rusqlite::Connection;
use serde_json::{Value, json};

// Bind project, thread and service-resolved relatives in positions 1–3.
// Keying by thread lets SQLite scan only the relevant chronology ranges.
// A null value grants descendant files only. Each ancestor is an exact pair.
const FAMILY_BLOCK: &str = "(b.thread IN (SELECT key FROM json_each(?3))
    AND ((b.kind='file' AND b.thread=b.run) OR
         (b.thread,b.run) IN (SELECT key,value FROM json_each(?3))))";

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    // Keep placement outside state so older readers still understand every revision.
    if !db.column_exists(None, "memory_revisions", "note_anchors")? {
        db.execute(
            "ALTER TABLE memory_revisions ADD COLUMN note_anchors TEXT",
            [],
        )?;
    }
    if !db.column_exists(None, "memory_revisions", "snapshot_after")? {
        // Older snapshots followed every block. Freeze their current position
        // once, without guessing an edit time from second-resolution timestamps.
        db.execute_batch(
            "ALTER TABLE memory_revisions ADD COLUMN snapshot_after INTEGER;
             UPDATE memory_revisions SET snapshot_after=(SELECT coalesce(max(seq),0) FROM memory_blocks);",
        )?;
    }
    replay::backfill(db)
}

/// The service owns run relationships. Memory only resolves them for a source query.
pub trait FamilyLookup {
    fn family(&self, db: &Connection) -> Result<Family>;
}

pub struct Family {
    pub descendants: Vec<String>,
    pub ancestors: Vec<(String, String)>,
}

impl Family {
    fn encode(self) -> Option<String> {
        let mut family = serde_json::Map::new();
        for run in self.descendants {
            family.insert(run, Value::Null);
        }
        for (thread, run) in self.ancestors {
            family.insert(thread, Value::String(run));
        }
        (!family.is_empty()).then(|| Value::Object(family).to_string())
    }
}

fn meter_item(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

pub struct Memory<'a> {
    db: &'a Connection,
    root: &'a Path,
    project: &'a str,
    thread: &'a str,
    run: &'a str,
    calibration: Calibration,
    defer_sync: bool,
    tool_meter: bool,
    excerpts: Option<&'a Excerpts>,
    family: OnceCell<Option<String>>,
    resolve: Option<&'a dyn FamilyLookup>,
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
            calibration: Calibration::default(),
            defer_sync: false,
            tool_meter: false,
            excerpts: None,
            family: OnceCell::new(),
            resolve: None,
        }
    }

    /// Include the reading in the last function result during input projection only.
    #[must_use]
    pub fn with_tool_meter(mut self) -> Self {
        self.tool_meter = true;
        self
    }

    /// Require detached source reads for this operation. Reopen Memory after
    /// each blocking read to get a fresh family and revision.
    #[must_use]
    pub fn with_excerpts(mut self, excerpts: &'a Excerpts) -> Self {
        self.excerpts = Some(excerpts);
        self
    }

    /// The service drains RecordSync after commit and recovers it on startup.
    #[must_use]
    pub fn defer_record_sync(mut self) -> Self {
        self.defer_sync = true;
        self
    }

    /// Only the caller that resolved the run tree supplies these IDs.
    /// Rebuild the list before finishing a detached read.
    #[must_use]
    pub fn with_family(
        mut self,
        descendants: Vec<String>,
        ancestors: Vec<(String, String)>,
    ) -> Self {
        self.family = OnceCell::from(
            Family {
                descendants,
                ancestors,
            }
            .encode(),
        );
        self.resolve = None;
        self
    }

    /// Ordinary replay and unchanged checkouts need no run tree. Resolve
    /// relatives once per database scope, only for operations reading sources.
    #[must_use]
    pub fn with_family_lookup(mut self, resolve: &'a dyn FamilyLookup) -> Self {
        self.family = OnceCell::new();
        self.resolve = Some(resolve);
        self
    }

    fn family(&self) -> Result<Option<&str>> {
        if let Some(family) = self.family.get() {
            return Ok(family.as_deref());
        }
        let Some(resolve) = &self.resolve else {
            return Ok(None);
        };
        let family = resolve.family(self.db)?.encode();
        Ok(self.family.get_or_init(|| family).as_deref())
    }

    #[must_use]
    pub fn with_descendants(self, runs: Vec<String>) -> Self {
        self.with_family(runs, vec![])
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
        self.record(key, "user", &[item])
    }

    /// Preserve the service event and its origin in the next request.
    pub fn signal(&self, key: &str, data: &Value) -> Result<String> {
        self.record(key, "signal", &[&evidence("Event", data)?])
    }

    /// The lead agent's assignment must survive local compaction.
    pub fn assignment(&self, parent: &str, task: &str, files: &[Value]) -> Result<String> {
        let request = json!({"delegated_by":parent, "task":task, "files":files});
        let item = json!({
            "role":"assistant",
            "content":format!("[Helix assignment from the lead agent. You share the working directory. Listed files are starting points.]\n{request}")
        });
        self.record("assignment", "signal", &[&item])
    }

    /// Store all provider output in order, followed by all local call results.
    /// An incomplete pair is a service recovery obligation and cannot be hidden.
    pub fn exchange(&self, key: &str, output: &[Value], results: &[Value]) -> Result<String> {
        self.commit_exchange(key, output, results, None)
    }

    pub fn commit_exchange(
        &self,
        key: &str,
        output: &[Value],
        results: &[Value],
        prepared: Option<PreparedExchange>,
    ) -> Result<String> {
        self.commit_exchange_with_meter(key, output, results, prepared, None)
    }

    pub fn exchange_with_meter(
        &self,
        key: &str,
        output: &[Value],
        results: &[Value],
        meter: Option<&str>,
    ) -> Result<String> {
        self.commit_exchange_with_meter(key, output, results, None, meter)
    }

    /// A measured step ends with one stable, service-authored observation.
    /// It is hidden and restored with the exchange, never with a single result.
    pub fn commit_exchange_with_meter(
        &self,
        key: &str,
        output: &[Value],
        results: &[Value],
        prepared: Option<PreparedExchange>,
        meter: Option<&str>,
    ) -> Result<String> {
        let mut open = std::collections::HashMap::new();
        for item in output {
            ensure!(
                item.is_object() && item.get("role").is_none_or(|r| r == "assistant"),
                "Invalid provider output item."
            );
            let expected = match item["type"].as_str() {
                Some("function_call") => "function_call_output",
                Some("video_read_call") if item["execution"] == "client" => {
                    "video_read_call_output"
                }
                Some("video_metadata_call") if item["execution"] == "client" => {
                    "video_metadata_call_output"
                }
                Some(
                    "function_call_output"
                    | "video_read_call_output"
                    | "video_metadata_call_output",
                ) => bail!("Invalid provider output item."),
                _ => continue,
            };
            ensure!(
                open.insert(call_id(item)?, expected).is_none(),
                "Duplicate tool call."
            );
        }
        for result in results {
            let expected = open
                .remove(call_id(result)?)
                .ok_or_else(|| anyhow::anyhow!("Unexpected tool result."))?;
            let body = &result["output"];
            ensure!(
                result["type"] == expected
                    && result.get("role").is_none()
                    && if expected == "function_call_output" {
                        body.is_string() || body.is_array()
                    } else {
                        result["execution"] == "client" && (body.is_string() || body.is_object())
                    },
                "Expected one matching result per tool call."
            );
        }
        ensure!(open.is_empty(), "A tool call still needs a result.");
        let observation = meter.map(meter_item);
        let items: Vec<_> = output
            .iter()
            .chain(results)
            .chain(observation.iter())
            .collect();
        self.record_prepared(key, "exchange", &items, prepared.map(|file| file.0))
    }

    /// Model-facing interface. The authenticated service decides the scope.
    pub fn command(&self, args: Value) -> Result<Value> {
        match args["op"].as_str() {
            Some("index") => self.index(&args),
            Some("plan") => self.plan(&args, &Value::Null, None),
            Some("read" | "bytes" | "image" | "search" | "recall") => {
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
        .ok_or_else(|| anyhow::anyhow!("Tool call ID is missing."))
}

fn evidence(label: &str, value: &Value) -> Result<Value> {
    Ok(json!({
        "role":"assistant",
        "content":format!("[Helix {label}]\n{}", serde_json::to_string(value)?)
    }))
}

pub fn help() -> Value {
    json!({
        "index":"{op:'index',before?:cursor} lists sources from this chat, project conversations and research, ancestor runs and descendant files. Includes your current note, revision and selections. Only your own hideable IDs can be omitted from future input.",
        "plan":"{op:'plan',before?:cursor,hide?:[output IDs],steps?:positive integer} lists this chat's removable outputs, newest first. Each alone estimates [saved_tokens, lost_cached_tokens, break_even_requests]. Costs overlap. Pass next as before. Preview a batch with hide and estimated remaining requests with steps. No edits. Use id for edit, source_id for recall. Rows with image_source_ids hide just the screenshots. Reopen one with op:'image' and its source ID. An early change can invalidate the cached suffix and reasoning. Batch related edits.",
        "recall":"{op:'recall',id,query?,offset?:0,limit?:2048} reads up to 32768 UTF-8 bytes around the first literal match at or after offset, or forward from offset. Continue with next as offset without query. A miss returns empty text.",
        "image":"{op:'image',id} opens an archived image or screenshot for visual inspection. Use the source_id returned by a tool or a subagent as id.",
        "stats":"{op:'stats'} reports archive bytes, history_bytes_before_edits and active history_bytes, hidden payloads, revision, last model token counts and cache share, last_edit replay prefix and estimates, elapsed seconds, active jobs and agents.",
        "read":"{op:'read',id,start?,end?} exact inclusive lines starting at 1. Defaults to 40 lines. A page stops at EOF or 500 lines. Pass next as start to continue.",
        "bytes":"{op:'bytes',id,offset?:0,limit?:16384} base64 byte range from an archived file.",
        "search":"{op:'search',query,regex?:boolean,before?:cursor} searches archived text including project chats and research. Literal by default. Set regex:true for ripgrep regular expressions. Pass next as before to continue.",
        "edit":"{op:'edit',base?:revision,note?:text,hide?:[id],show?:[id],evidence?:[{id,start?,end?}]} replaces supplied note and ordered evidence. Hide/show output IDs from plan to preserve calls and other results. An exchange ID from index omits the whole turn. Alternatively, {op:'edit',base?:revision,keep_screen_groups:2} keeps the newest 2 visible screenshot groups in this run and hides older pictures once. Each screen or foreground Code Mode result counts as one group. Use an integer >=0 in a separate edit. Text, receipts and originals remain available.",
        "history":"{op:'history',before?:revision} lists changes. {op:'undo'} or {op:'restore',revision} creates a new revision.",
        "compact":"{op:'compact',keep?:[eligible IDs],note?:text,evidence?:[excerpts]} omits other exchanges, upload bodies and job output. Retains user instructions, status, source pointers and originals.",
        "files":"Bash and Code Mode can edit memory.md and context.json under HELIX_CONTEXT_DIR when available. Archived sources reflect the time they were recorded. Recheck files that may have changed."
    })
}
