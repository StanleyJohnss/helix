//! Read-only estimates over the active thread's replay metadata. No transcript
//! scans, additional provider calls or automatic changes to working memory.
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};

use super::{Memory, context::ids, replay::Slots};

const PAGE: usize = 16;
// CCM's illustrative 20:1 cold/warm input scenario, not a plan tariff.
const MISS_PREMIUM: u64 = 19;

#[derive(Default)]
struct Batch {
    count: usize,
    saved: u64,
    text_bytes: u64,
    images: u64,
    tail: u64,
}

impl Batch {
    fn add(&mut self, saved: u64, tail: u64, images: usize) {
        self.count += 1;
        self.saved += saved;
        if images == 0 {
            self.text_bytes += saved;
        } else {
            self.images += images as u64;
        }
        // A batch invalidates the suffix once at its earliest change.
        self.tail = self.tail.max(tail);
    }

    fn estimate(&self, input: Option<u64>, steps: Option<u64>, horizon: Option<u64>) -> Value {
        if self.count == 0 {
            return Value::Null;
        }
        // Match the service's rough fit estimate. A larger PNG does not
        // consume more image tokens merely because it compresses poorly.
        let saved = self.text_bytes.div_ceil(4) + 1000 * self.images;
        // Base64 and opaque reasoning bytes in a suffix need not correspond
        // to text tokens. A warm prefix cannot exceed the measured input.
        let retained = input.and_then(|n| n.checked_sub(saved));
        let lost = self
            .tail
            .saturating_sub(self.saved)
            .div_ceil(4)
            .min(retained.unwrap_or(u64::MAX));
        let payback = |tokens: u64| tokens.saturating_mul(MISS_PREMIUM).div_ceil(saved).max(1);
        let warm = payback(lost);
        // A comparison with unchanged history cannot predict what the model
        // will do when it reaches the reserve, including whether it will compact.
        let before_reserve = horizon.map(|n| warm < n);
        let pays_off = steps
            .filter(|&n| n < warm || before_reserve != Some(false))
            .map(|n| n >= warm);
        json!({
            "count":self.count, "saved_bytes":self.saved, "estimated_saved_tokens":saved,
            "estimated_reprocessed_tokens":lost, "break_even_requests":warm,
            "estimated_input_after":retained,
            "cold_break_even_requests":retained.map(payback),
            "pays_off_in_steps":pays_off, "pays_off_before_reserve":before_reserve,
        })
    }
}

impl Memory<'_> {
    /// The service supplies measured counters separately from tool arguments.
    pub fn plan(&self, args: &Value, last: &Value, growth: Option<u64>) -> Result<Value> {
        self.plan_for(self.current()?, args, last, growth)
    }

    /// Replay the planner for the batch that actually disappeared. Both
    /// selections see the same history, including the edit receipt itself.
    pub fn selection_estimate(&self, prior: i64, input: Option<u64>) -> Result<Value> {
        let before = self.version(Some(prior))?;
        let after = self.current()?;
        let hidden = &after.state.hidden;
        if !before.state.hidden.is_subset(hidden) || before.state.hidden == *hidden {
            return Ok(Value::Null);
        }
        let hide: Vec<_> = hidden.difference(&before.state.hidden).cloned().collect();
        let plan = self.plan_for(
            before,
            &json!({"hide":hide}),
            &json!({"input_tokens":input}),
            None,
        )?;
        Ok(plan["preview"].clone())
    }

    fn plan_for(
        &self,
        rev: super::context::Revision,
        args: &Value,
        last: &Value,
        growth: Option<u64>,
    ) -> Result<Value> {
        let hidden = &rev.state.hidden;
        let mut chosen = ids(args, "hide")?;
        let explicit = !args["hide"].is_null();
        let steps = match &args["steps"] {
            Value::Null => None,
            n => Some(
                n.as_u64()
                    .filter(|n| *n > 0)
                    .context("Use a positive number of requests.")?,
            ),
        };
        let mut before = match &args["before"] {
            Value::Null => None,
            value => Some(value.as_str().context("Use the next cursor from plan.")?),
        };
        ensure!(
            !explicit || before.is_none(),
            "Use before for listing or hide to preview a batch."
        );
        let mut q = self.db.prepare(
            "SELECT b.id,coalesce(v.original_bytes,length(cast(b.items AS blob))),v.slots,
                    CASE WHEN b.kind='signal' THEN json_extract(v.compact,'$[0].content') END, b.seq
             FROM memory_blocks b LEFT JOIN memory_views v ON v.owner=b.id
             WHERE b.project=? AND b.thread=? AND b.kind<>'file' ORDER BY b.seq DESC",
        )?;
        let mut rows = q.query(params![self.project, self.thread])?;
        let mut page = Vec::new();
        let mut more = false;
        let mut batch = Batch::default();
        let parts = rev.state.fragments()?;
        let mut suffix = if parts.is_empty() {
            rev.state.note.len() as u64
        } else {
            0
        };
        let mut parts = parts.into_iter().rev().peekable();
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(4)?;
            while let Some((_, part)) = parts.next_if(|(after, _)| *after >= seq) {
                suffix += serde_json::to_vec(&part)?.len() as u64;
            }
            let owner = row.get_ref(0)?.as_str()?;
            let job = row.get_ref(3)?.as_str_or_null()?;
            if job.is_none() && hidden.contains(owner) {
                continue; // A whole exchange is already out of the active prefix.
            }
            let original: u64 = row.get(1)?;
            let raw = row.get_ref(2)?.as_str_or_null()?.unwrap_or("{}");
            if raw == "{}" {
                suffix += original;
                continue;
            }
            let slots: Slots = serde_json::from_str(raw)?;
            let mut slots: Vec<_> = slots.into_iter().collect();
            slots.sort_by_key(|(_, s)| s.output.as_ref().map(|o| o.tail));
            let mut removed = 0i64;
            for (id, slot) in slots {
                let masked = hidden.contains(&id);
                let later = removed;
                if masked {
                    removed += slot.saved;
                }
                if slot.saved <= 0 {
                    continue;
                }
                let (tool, call, source, tail, images) = if let Some(output) = slot.output {
                    (
                        output.tool,
                        output.call_id,
                        output.source_id,
                        output.tail,
                        output.image_source_ids,
                    )
                } else if let Some(job) = job {
                    let Some((_, body)) = job.split_once('\n') else {
                        continue;
                    };
                    let event: Value = serde_json::from_str(body)?;
                    let data = &event["data"];
                    if !matches!(data["status"].as_str(), Some("completed" | "success"))
                        || event["omitted"]["fields"].as_array().is_some_and(|fields| {
                            fields.iter().any(|field| field == "image_base64")
                        })
                    {
                        continue;
                    }
                    (
                        "job".into(),
                        data["job"].as_str().unwrap_or_default().into(),
                        data["source_id"].as_str().unwrap_or(owner).into(),
                        original,
                        Vec::new(),
                    )
                } else {
                    continue;
                };
                let tail = suffix + tail.saturating_add_signed(-later);
                // A dry run should not put a redundant index page into context.
                if explicit {
                    if !masked && chosen.remove(&id) {
                        batch.add(slot.saved as u64, tail, images.len());
                    }
                    continue;
                }
                if let Some(cursor) = before {
                    if id == cursor {
                        before = None;
                    }
                } else if page.len() < PAGE {
                    if !masked {
                        batch.add(slot.saved as u64, tail, images.len());
                    }
                    let mut entry = json!({"id":id,"tool":tool,"call_id":call,"source_id":source,
                        "hidden":masked,"saved_bytes":slot.saved});
                    if !images.is_empty() {
                        entry["image_source_ids"] = json!(images);
                    }
                    page.push(entry);
                } else {
                    more = true;
                }
            }
            suffix += original.saturating_add_signed(-removed);
            if more || (explicit && chosen.is_empty()) {
                break;
            }
        }
        ensure!(before.is_none(), "Unknown output cursor. Reopen plan.");
        ensure!(
            chosen.is_empty(),
            "Choose visible output IDs from this chat's plan."
        );
        let next = more.then(|| &page[PAGE - 1]["id"]);
        let horizon = last["remaining"].as_u64().and_then(|room| {
            let left = room.saturating_sub(last["reserve"].as_u64()?);
            if left == 0 {
                Some(0)
            } else {
                growth
                    .filter(|&rate| rate > 0)
                    .map(|rate| left.div_ceil(rate))
            }
        });
        Ok(json!({
            "revision":rev.number,"outputs":page,"next":next,"last_request":last,
            "growth_tokens_per_request":growth,"estimated_requests_to_reserve":horizon,
            "selection":if explicit {"hide"} else {"visible on this page"},
            "steps":steps,"preview":batch.estimate(last["input_tokens"].as_u64(),steps,horizon),
            "basis":"No changes. Estimate 1,000 tokens per omitted image, 4 JSON bytes per text token and 20:1 cold/warm input. Assumes an otherwise warm prefix, stable answers and no compaction. Cold scenario loses the entire measured prefix. Payback at or beyond the projected reserve is uncertain. Not billing."
        }))
    }
}
