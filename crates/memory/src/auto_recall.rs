//! A transient hint for a new question about a shortened command. Only
//! active results in this chat participate. Explicit archive reads are separate.
use super::{Block, Memory, PAGE, ReadPlan, ReadRequest};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

// Bound extra work before a model call, not the archive or manual retrieval.
const SCAN_BYTES: u64 = 16 * 1024 * 1024;
const EXCERPT_BYTES: usize = 384;

fn identifier(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn terms(question: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut add = |text: &str| {
        let text = text.trim();
        if terms.len() < 8
            && (5..=128).contains(&text.len())
            && !text.contains(['\n', '\r'])
            && text.contains(char::is_alphabetic)
            && !terms.iter().any(|other: &String| other.contains(text))
        {
            terms.push(text.to_owned());
        }
    };
    for (left, right) in [('`', '`'), ('"', '"'), ('«', '»')] {
        let mut rest = question;
        while let Some((_, tail)) = rest.split_once(left)
            && let Some((literal, tail)) = tail.split_once(right)
        {
            add(literal);
            rest = tail;
        }
    }
    for word in question.split(|c| !identifier(c)) {
        if word.contains('_')
            || word.contains(|c: char| c.is_ascii_digit())
            || word.chars().skip(1).any(|c| c.is_ascii_uppercase())
        {
            add(word);
        }
    }
    terms
}

fn exact(text: &str, term: &str) -> Option<usize> {
    text.match_indices(term).find_map(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + term.len()..].chars().next();
        (!before.is_some_and(identifier) && !after.is_some_and(identifier)).then_some(at)
    })
}

fn command_result(item: &Value) -> Option<Value> {
    if item["type"] == "function_call_output" {
        // Code Mode may return pictures after its ordinary command metadata.
        let raw = item["output"]
            .as_str()
            .or_else(|| item["output"][0]["text"].as_str())
            .filter(|text| text.contains("\"preview\""))?;
        return serde_json::from_str(raw).ok();
    }
    if item["role"] != "assistant" {
        return None;
    }
    let raw = item["content"].as_str()?.strip_prefix("[Helix Event]\n")?;
    if !raw.contains("\"preview\"") {
        return None;
    }
    let mut event: Value = serde_json::from_str(raw).ok()?;
    (event["kind"] == "job").then(|| event["data"].take())
}

impl Memory<'_> {
    /// Called with the replay assembled in the same transaction. A completed
    /// exchange consumes the question even if that exchange is later hidden.
    pub fn prepare_auto_recall(&self, input: &[Value]) -> Result<Option<ReadPlan>> {
        let fresh: bool = self
            .db
            .query_row(
                "SELECT kind='user' AND run=?3 AND event_key NOT LIKE 'signal:question:%'
             FROM memory_blocks WHERE project=?1 AND thread=?2 AND kind IN ('exchange','user')
             ORDER BY seq DESC LIMIT 1",
                params![self.project, self.thread, self.run],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if !fresh {
            return Ok(None);
        }
        let Some(message) = input.iter().rev().find(|v| v["role"] == "user") else {
            return Ok(None);
        };
        let content = &message["content"];
        let mut needles = terms(
            content
                .as_str()
                .or_else(|| content[0]["text"].as_str())
                .unwrap_or_default(),
        );
        if needles.is_empty() {
            return Ok(None);
        }

        let mut remaining = SCAN_BYTES;
        let mut blocks = Vec::new();
        for item in input.iter().rev() {
            if blocks.len() == PAGE || remaining == 0 {
                break;
            }
            let Some(data) = command_result(item) else {
                continue;
            };
            let (Some(id), Some(preview)) = (data["source_id"].as_str(), data["preview"].as_str())
            else {
                continue;
            };
            if preview.starts_with("[Helix omitted ") {
                continue;
            }
            needles.retain(|term| exact(preview, term).is_none());
            if needles.is_empty() {
                return Ok(None);
            }
            let Some(bytes) = data["bytes"].as_u64() else {
                continue;
            };
            if bytes <= super::preview::PREVIEW_BYTES as u64 && bytes <= preview.len() as u64 {
                continue;
            }
            let Ok(block) = self.block(id) else { continue };
            if block.thread == self.thread
                && block.kind == "file"
                && !block.binary
                && matches!(block.label.as_str(), "bash" | "code")
                && block.bytes == bytes
                && block.bytes <= remaining
            {
                remaining -= block.bytes;
                blocks.push(block);
            }
        }
        if blocks.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.read_plan(ReadRequest::AutoRecall {
            blocks,
            terms: needles,
            revision: self.current()?.number,
        })))
    }
}

pub(super) fn excerpts(
    root: &Path,
    blocks: Vec<Block>,
    mut terms: Vec<String>,
    cancelled: &dyn Fn() -> bool,
    digests: &mut serde_json::Map<String, Value>,
) -> Value {
    let mut hits = Vec::new();
    for block in blocks {
        if cancelled() || terms.is_empty() || hits.len() == 4 {
            break;
        }
        let mut bytes = Vec::with_capacity(block.bytes as usize);
        if block.verify(root, cancelled, &mut bytes).is_err() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        while hits.len() < 4 {
            let Some(pos) = terms.iter().find_map(|term| exact(text, term)) else {
                break;
            };
            let start = text.ceil_char_boundary(pos.saturating_sub(100));
            let end = text.floor_char_boundary(start + EXCERPT_BYTES);
            let excerpt = &text[start..end];
            hits.push(json!({
                "source_id":block.id,"observed":block.observed,"offset":start,"text":excerpt
            }));
            digests.insert(block.id.clone(), Value::String(block.digest.clone()));
            terms.retain(|term| exact(excerpt, term).is_none());
        }
    }
    Value::Array(hits)
}
