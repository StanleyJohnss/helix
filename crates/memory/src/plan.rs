//! Read-only estimates over the active thread's replay metadata. No transcript
//! scans, additional provider calls or automatic changes to working memory.
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};

use super::{Memory, context::ids, replay::Slots};

const PAGE: usize = 16;

/// The service supplies observations separately from the model's arguments.
/// A new run starts with the original illustrative warm-prefix scenario.
#[derive(serde::Serialize)]
pub struct Calibration {
    pub bytes_per_token: f64,
    pub tokens_per_image: u64,
    pub prefix_reuse: f64,
    pub input_ratio: f64,
    pub text_pairs: usize,
    pub image_pairs: usize,
    pub cache_pairs: usize,
    pub write_pairs: usize,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            bytes_per_token: 4.0,
            tokens_per_image: 1000,
            prefix_reuse: 1.0,
            input_ratio: 20.0,
            text_pairs: 0,
            image_pairs: 0,
            cache_pairs: 0,
            write_pairs: 0,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Payload {
    bytes: u64,
    image_bytes: u64,
    images: u64,
}

impl Payload {
    fn add(&mut self, bytes: u64, images: usize) {
        self.bytes += bytes;
        if images > 0 {
            self.image_bytes += bytes;
            self.images += images as u64;
        }
    }

    fn tokens_after(self, removed: Self, scale: &Calibration) -> u64 {
        // Never count a retained screenshot's data URL as text.
        let bytes = self
            .bytes
            .saturating_sub(self.image_bytes)
            .saturating_sub(removed.bytes.saturating_sub(removed.image_bytes));
        let images = self.images.saturating_sub(removed.images);
        (bytes as f64 / scale.bytes_per_token).ceil() as u64 + images * scale.tokens_per_image
    }
}

#[derive(Default)]
struct Batch {
    count: usize,
    saved: Payload,
    tail: Payload,
}

struct Impact {
    saved: u64,
    lost: u64,
    warm: u64,
    retained: Option<u64>,
    cold: Option<u64>,
}

impl Batch {
    fn add(&mut self, saved: u64, tail: Payload, images: usize) {
        self.count += 1;
        self.saved.add(saved, images);
        // A batch invalidates the suffix once at its earliest change.
        if tail.bytes > self.tail.bytes {
            self.tail = tail;
        }
    }

    fn impact(&self, input: Option<u64>, scale: &Calibration) -> Impact {
        let saved = self.saved.tokens_after(Payload::default(), scale);
        let retained = input.and_then(|n| n.checked_sub(saved));
        let suffix = self
            .tail
            .tokens_after(self.saved, scale)
            .min(retained.unwrap_or(u64::MAX));
        // Only previously reusable tokens incur a new miss. Saved tokens
        // avoid a mix of warm and cold work on each subsequent request.
        let penalty = scale.input_ratio - 1.0;
        let lost = (suffix as f64 * scale.prefix_reuse).round() as u64;
        let saving = saved as f64 * (1.0 + penalty * (1.0 - scale.prefix_reuse));
        let payback = |tokens: u64| (tokens as f64 * penalty / saving).ceil().max(1.0) as u64;
        Impact {
            saved,
            lost,
            warm: payback(lost),
            retained,
            cold: retained.map(payback),
        }
    }

    fn preview(
        &self,
        input: Option<u64>,
        steps: Option<u64>,
        horizon: Option<u64>,
        scale: &Calibration,
    ) -> Value {
        if self.count == 0 {
            return Value::Null;
        }
        let cost = self.impact(input, scale);
        // A comparison with unchanged history cannot predict what the model
        // will do when it reaches the reserve, including whether it will compact.
        let before_reserve = horizon.map(|n| cost.warm < n);
        let pays_off = steps
            .filter(|&n| n < cost.warm || before_reserve != Some(false))
            .map(|n| n >= cost.warm);
        json!({
            "count":self.count, "saved_bytes":self.saved.bytes, "estimated_saved_tokens":cost.saved,
            "estimated_reprocessed_tokens":cost.lost, "break_even_requests":cost.warm,
            "estimated_input_after":cost.retained,
            "cold_break_even_requests":cost.cold,
            "pays_off_in_steps":pays_off, "pays_off_before_reserve":before_reserve,
        })
    }
}

impl Memory<'_> {
    #[must_use]
    pub fn with_calibration(mut self, scale: Calibration) -> Self {
        self.calibration = scale;
        self
    }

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
        let input = last["input_tokens"].as_u64();
        let mut batch = Batch::default();
        let parts = rev.state.fragments()?;
        let mut suffix = if parts.is_empty() {
            rev.state.note.len() as u64
        } else {
            0
        };
        let mut pictures = Payload::default();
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
                if !masked && slot.media.as_deref() == Some("Image") {
                    // User uploads can follow an older editable result.
                    pictures.add(slot.saved as u64, 1);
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
                if !masked && !images.is_empty() {
                    pictures.add(slot.saved as u64, images.len());
                }
                let tail = Payload {
                    bytes: suffix + tail.saturating_add_signed(-later),
                    ..pictures
                };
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
                    let mut entry = json!({"id":id,"tool":tool,"call_id":call,"source_id":source,
                        "hidden":masked,"saved_bytes":slot.saved});
                    if !masked {
                        let mut single = Batch::default();
                        single.add(slot.saved as u64, tail, images.len());
                        let cost = single.impact(input, &self.calibration);
                        entry["alone"] = json!([cost.saved, cost.lost, cost.warm]);
                        batch.add(slot.saved as u64, tail, images.len());
                    }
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
        let mut result = json!({
            "revision":rev.number,"outputs":page,"next":next,"last_request":last,
            "growth_tokens_per_request":growth,"estimated_requests_to_reserve":horizon,
            "selection":if explicit {"hide"} else {"visible on this page"},
            "steps":steps,"preview":batch.preview(input,steps,horizon,&self.calibration),
            "calibration":self.calibration,
            "basis":"No changes. Fewer than 3 comparable pairs use defaults for text, images or prefix reuse. The estimated miss/read price ratio includes reported writes after 3 priced pairs. A cold replay loses the whole prefix. Payback beyond the reserve is uncertain."
        });
        if !explicit && batch.count > 0 {
            result["alone_basis"] = json!(
                "Each alone estimates [saved_tokens, lost_cached_tokens, break_even_requests]. Costs overlap. Preview a batch with hide."
            );
        }
        Ok(result)
    }
}
