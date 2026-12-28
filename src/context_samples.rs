//! Local context measurements. Only counters and operation names survive a request.
use crate::*;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

pub mod reads;

pub fn init(db: &Connection) -> Result<()> {
    reads::init(db)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_samples(
            request_id TEXT PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL, operation TEXT,
            before_bytes INTEGER, after_bytes INTEGER, common_prefix_bytes INTEGER,
            estimated_saved_tokens INTEGER, estimated_reprocessed_tokens INTEGER,
            break_even_requests INTEGER
        );",
    )?;
    if !db.column_exists(None, "context_samples", "text_bytes")? {
        db.execute_batch(
            "ALTER TABLE context_samples ADD COLUMN text_bytes INTEGER;
             ALTER TABLE context_samples ADD COLUMN image_count INTEGER;",
        )?;
    }
    // Additive and transactional, like the context samples themselves. Older
    // requests (including fixtures) have no evidence of which route was used.
    if !db.column_exists(None, "requests", "transport")? {
        db.execute_batch(
            "ALTER TABLE requests ADD COLUMN transport TEXT;
             ALTER TABLE requests ADD COLUMN previous_response_id INTEGER;
             ALTER TABLE requests ADD COLUMN matched_prefix_bytes INTEGER;
             ALTER TABLE requests ADD COLUMN matched_prefix_ratio REAL;
             ALTER TABLE requests ADD COLUMN replay_reason TEXT;",
        )?;
    }
    Ok(())
}

/// Only these counters and fixed labels can enter diagnostics and the ledger.
/// The previous response ID itself never leaves the provider.
#[derive(Clone, Serialize, Deserialize)]
pub struct Transport {
    transport: String,
    previous_response_id: bool,
    matched_prefix_bytes: Option<u64>,
    matched_prefix_ratio: Option<f64>,
    replay_reason: Option<String>,
}

impl Transport {
    pub fn read(report: Value, memory_edit: bool) -> Option<Self> {
        let mut route = serde_json::from_value::<Self>(report).ok()?;
        if memory_edit && route.replay_reason.as_deref() == Some("prefix_mismatch") {
            route.replay_reason = Some("memory_edit".into());
        }
        Some(route)
    }

    pub fn record(&self, db: &Connection, turn: &str) -> Result<()> {
        db.prepare_cached(
            "UPDATE requests SET transport=?, previous_response_id=?, matched_prefix_bytes=?,
             matched_prefix_ratio=?, replay_reason=? WHERE id=?",
        )?
        .execute(params![
            self.transport,
            self.previous_response_id,
            self.matched_prefix_bytes,
            self.matched_prefix_ratio,
            self.replay_reason,
            turn
        ])?;
        Ok(())
    }
}

/// Adjacent requests in this run share an account, model and history.
/// Keep gaps in the series so a retry, revision or search cannot become
/// apparent token growth. Only the deltas remove fixed tool and prompt costs.
pub fn calibration(db: &Connection, r: &Run) -> Result<helix_memory::Calibration> {
    struct Sample {
        revision: i64,
        bytes: u64,
        images: u64,
        input: u64,
        cached: Option<u64>,
        writes: Option<u64>,
        extended: Option<u64>,
    }
    let samples = db
        .prepare_cached(
            "SELECT c.revision,c.text_bytes,c.image_count,q.input,q.cached,
                q.status='completed' AND q.attempts=1 AND coalesce(q.input,0)>0 AND
                c.text_bytes IS NOT NULL AND c.image_count IS NOT NULL,
                q.cache_write_tokens,q.cache_write_12h_tokens
             FROM requests q LEFT JOIN context_samples c ON c.request_id=q.id
             WHERE q.run=? AND q.revision=? AND q.kind='model' ORDER BY q.rowid DESC LIMIT 17",
        )?
        .query_map(params![r.id, r.revision], |row| {
            if !row.get::<_, bool>(5)? {
                return Ok(None);
            }
            Ok(Some(Sample {
                revision: row.get(0)?,
                bytes: row.get(1)?,
                images: row.get(2)?,
                input: row.get(3)?,
                cached: row.get(4)?,
                writes: row.get(6)?,
                extended: row.get(7)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut scale = helix_memory::Calibration::default();
    let (mut priced_misses, mut premium) = (0, 0.0);
    let mut text = Vec::new();
    let mut screenshots = Vec::new();
    let (mut cached, mut available) = (0, 0);
    for pair in samples.windows(2) {
        let [Some(now), Some(prior)] = pair else {
            continue;
        };
        if now.revision != prior.revision {
            continue;
        }
        if let Some(n) = now.cached.filter(|&n| n <= now.input) {
            // A cache can also include new items, beyond the previous input.
            cached += n.min(prior.input);
            available += prior.input;
            scale.cache_pairs += 1;
            // Count known zero writes, but never assume that an absent
            // reading is a zero or that every uncached token was written.
            let misses = now.input - n;
            if misses > 0
                && let Some(writes) = now.writes.filter(|&w| w <= misses)
            {
                priced_misses += misses;
                premium += usage::write_premium(writes as f64, now.extended.unwrap_or(0) as f64);
                scale.write_pairs += 1;
            }
        }
        let Some(bytes) = now.bytes.checked_sub(prior.bytes) else {
            continue;
        };
        let Some(tokens) = now.input.checked_sub(prior.input).filter(|&n| n > 0) else {
            continue;
        };
        if now.images == prior.images && bytes > 0 {
            text.push((bytes as f64 / tokens as f64, bytes));
        } else if now.images > prior.images {
            screenshots.push((bytes, tokens, now.images - prior.images));
        }
    }
    // Weight the median by bytes so small receipts and planning calls
    // between large reports do not dominate the estimate.
    scale.text_pairs = text.len();
    if text.len() >= 3 {
        text.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let middle = text.iter().map(|(_, bytes)| bytes).sum::<u64>().div_ceil(2);
        let mut seen = 0;
        for (ratio, bytes) in text {
            seen += bytes;
            if seen >= middle {
                scale.bytes_per_token = ratio;
                break;
            }
        }
    }
    let mut images: Vec<_> = screenshots
        .into_iter()
        .filter_map(|(bytes, tokens, count)| {
            let residual =
                tokens.saturating_sub((bytes as f64 / scale.bytes_per_token).round() as u64);
            (residual > 0).then(|| residual.div_ceil(count))
        })
        .collect();
    scale.image_pairs = images.len();
    if images.len() >= 3 {
        images.sort_unstable();
        scale.tokens_per_image = images[(images.len() - 1) / 2].midpoint(images[images.len() / 2]);
    }
    if scale.cache_pairs >= 3 {
        scale.prefix_reuse = cached as f64 / available as f64;
    }
    if let Some((cold, warm, _)) = r.model.as_deref().and_then(usage::rates) {
        // Long inputs double both read and write prices, leaving the ratio unchanged.
        scale.input_ratio = cold / warm;
        if scale.write_pairs >= 3 {
            scale.input_ratio *= 1.0 + premium / priced_misses as f64;
        }
    }
    Ok(scale)
}

/// One historical observation after all results of the producing request.
/// Never use a different turn's usage or sum across provider retries.
pub fn meter(
    db: &Connection,
    r: &Run,
    turn: &str,
    results: &[Value],
    settings: &Result<config::Config>,
) -> Result<Option<String>> {
    let usage = db
        .query_row(
            "SELECT input,cached FROM requests WHERE id=? AND run=? AND kind='model'
         AND status='completed' AND attempts=1 AND input>0",
            params![turn, r.id],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<u64>>(1)?)),
        )
        .optional()?;
    let Some((tokens, cached)) = usage else {
        return Ok(None);
    };
    let (window, _) = inference::window_size(r.model.as_deref(), r.context_window, settings);
    let cache = cached
        .filter(|&n| n <= tokens)
        .map(|n| format!(", cache {:.1}%", 100.0 * n as f64 / tokens as f64))
        .unwrap_or_default();
    // The measured count predates these results. Give the model an early
    // signal when a single text batch could fill a tenth of the window.
    // Keep bytes explicit. A large register and prose tokenize differently.
    let bytes: u64 = results
        .iter()
        .filter_map(|item| item["output"].as_str())
        .map(|text| text.len() as u64)
        .sum();
    let mut meter = format!("[Helix previous input {tokens}/{window}{cache}]");
    if bytes > 0 && bytes >= window.saturating_mul(4) / 10 {
        meter.push_str(&format!(
            " [New tool text adds {bytes} bytes. Memory plan lists output IDs for batch edits.]"
        ));
    }
    Ok(Some(meter))
}

#[derive(Default)]
pub struct Change {
    operation: Option<String>,
    view: Option<(usize, usize, usize)>,
    preview: Value,
}

impl Change {
    pub fn changed_input(&self) -> bool {
        self.view
            .is_some_and(|(before, after, matched)| before != after || before != matched)
    }
}

/// Compare both revisions on identical history, before adding request-specific
/// reminders, folders and guidance. No previous view is retained between calls.
pub fn change(
    db: &Connection,
    r: &Run,
    root: &Path,
    revision: i64,
    input: &[Value],
) -> Result<Change> {
    if revision == 0 {
        return Ok(Change::default());
    }
    let previous = db
        .query_row(
            "SELECT c.revision,CASE WHEN q.attempts=1 THEN q.input END FROM requests q JOIN context_samples c ON c.request_id=q.id
         WHERE q.run=? AND q.revision=? AND q.kind='model' AND q.status='completed'
         ORDER BY q.rowid DESC LIMIT 1",
            params![r.id, r.revision],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<u64>>(1)?)),
        )
        .optional()?;
    let Some((prior, tokens)) = previous.filter(|(prior, _)| *prior != revision) else {
        return Ok(Change::default());
    };
    let memory = r.context(db, root)?;
    let operation = if revision == prior + 1 {
        memory.note(revision)?.1
    } else {
        "multiple".into()
    };
    let mut change = Change {
        operation: Some(operation),
        ..Change::default()
    };
    // A rewind can separate an earlier selection from this chat. Missing
    // historical evidence must never prevent using the current view.
    if let Ok(old) = memory.input_at_revision(prior) {
        change.view = Some(projection(&old, input)?);
    }
    if revision == prior + 1 {
        change.preview = memory
            .with_calibration(calibration(db, r)?)
            .selection_estimate(prior, tokens)
            .unwrap_or_default();
    }
    Ok(change)
}

// Serialize one message at a time, keeping at most the first differing pair.
// Include array delimiters and separators in the byte offsets.
fn projection(before: &[Value], after: &[Value]) -> Result<(usize, usize, usize)> {
    let mut prefix = 1;
    let mut matched = true;
    let (mut old, mut new) = (2, 2);
    let mut a = Vec::new();
    let mut b = Vec::new();
    for i in 0..before.len().max(after.len()) {
        a.clear();
        b.clear();
        if let Some(item) = before.get(i) {
            serde_json::to_writer(&mut a, item)?;
            old += a.len() + usize::from(i > 0);
        }
        if matched && before.get(i) == after.get(i) {
            new = old;
            prefix = old - 1;
            continue;
        }
        if let Some(item) = after.get(i) {
            serde_json::to_writer(&mut b, item)?;
            new += b.len() + usize::from(i > 0);
        }
        if matched {
            if !a.is_empty() && !b.is_empty() {
                prefix += usize::from(i > 0) + a.iter().zip(&b).take_while(|(x, y)| x == y).count();
            }
            matched = false;
        }
    }
    Ok((old, new, if matched { old } else { prefix }))
}

pub fn record(db: &Connection, turn: &str, revision: i64, change: Change) -> Result<()> {
    let plan = change.preview;
    db.execute(
        "INSERT INTO context_samples(request_id,revision,operation,before_bytes,after_bytes,common_prefix_bytes,
         estimated_saved_tokens,estimated_reprocessed_tokens,break_even_requests)
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![turn,revision,change.operation,change.view.map(|v|v.0),change.view.map(|v|v.1),
            change.view.map(|v|v.2),plan["estimated_saved_tokens"].as_i64(),
            plan["estimated_reprocessed_tokens"].as_i64(),plan["break_even_requests"].as_i64()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plan_calibrates_text_images_and_cache_loss_from_comparable_turns() -> Result<()> {
        let (_tmp, app, mut r) = crate::tests::setup().await?;
        r.model = Some("gpt-6.3-astra".into());
        let db = app.db.lock();
        let memory = r.history(&db, &app.root);
        for (call, bytes) in [("early", 1800), ("late", 12000)] {
            memory.exchange(
                call,
                &[json!({"type":"function_call","name":"workspace","call_id":call})],
                &[json!({"type":"function_call_output","call_id":call,"output":"x".repeat(bytes)})],
            )?;
        }
        drop(db);
        let args = json!({"op":"plan"});
        let plan = || {
            inference::context_plan(
                &app.db.lock(),
                &r,
                &app.root,
                &args,
                &config::load(&app.root),
            )
        };
        let fallback = plan()?;
        let (mut tokens, mut bytes) = (20000i64, 60000usize);
        for i in 0usize..9 {
            let id = uuid();
            let cached = tokens / 2;
            // A numeric report costs 49k tokens. Three small receipts
            // should not dominate its estimate. Each new image costs 1,800.
            let (added, used) = match i {
                1 => (126000, 49000),
                5.. => (1800, 2500),
                _ => (800, 100),
            };
            tokens += used;
            bytes += added;
            let images = i.saturating_sub(4);
            let payload = json!({
                "text":"x".repeat(bytes),
                "images":vec![format!("data:image/png;base64,{}", "A".repeat(4096));images]
            });
            let measured = fit::check(&app, &r, 0, &payload)?;
            let db = app.db.lock();
            db.execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status,attempts,input,cached)
                VALUES(?,?,?,'model',0,'completed',?,?,?)",
                params![
                    id,
                    r.id,
                    r.revision,
                    if i == 8 { 2 } else { 1 },
                    tokens,
                    cached
                ],
            )?;
            record(&db, &id, 0, Change::default())?;
            fit::answered(&db, &r, measured, Some(&id), &json!({}), Some(tokens))?;
        }
        let measured = plan()?;
        let scale = &measured["calibration"];
        assert_eq!(scale["text_pairs"], 4);
        assert_eq!(scale["image_pairs"], 3);
        assert_eq!(scale["bytes_per_token"], 126.0 / 49.0);
        assert_eq!(scale["tokens_per_image"], 1800);
        assert_eq!(scale["prefix_reuse"], 0.5);
        let saved = measured["preview"]["saved_bytes"].as_u64().unwrap();
        assert_eq!(
            fallback["preview"]["estimated_saved_tokens"],
            saved.div_ceil(4)
        );
        assert_eq!(
            measured["preview"]["estimated_saved_tokens"],
            (saved * 49).div_ceil(126)
        );
        let early = measured["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["call_id"] == "early")
            .unwrap();
        let batch = inference::context_plan(
            &app.db.lock(),
            &r,
            &app.root,
            &json!({"op":"plan","hide":[early["id"]]}),
            &config::load(&app.root),
        )?;
        let preview = &batch["preview"];
        let cost = preview["estimated_reprocessed_tokens"].as_u64().unwrap();
        let saving = preview["estimated_saved_tokens"].as_u64().unwrap();
        assert_eq!(
            preview["break_even_requests"],
            (cost * 38).div_ceil(saving * 21)
        );
        assert!(cost > 2200 && cost < 2600);
        // The list should expose the cost of each candidate without
        // separate round trips. A batch pays for the shared suffix once.
        assert_eq!(
            early["alone"],
            json!([saving, cost, preview["break_even_requests"]])
        );
        let late = &measured["outputs"][0];
        assert_eq!(late["call_id"], "late");
        assert!(late["alone"][1].as_u64().unwrap() < cost);
        assert!(
            measured["preview"]["estimated_reprocessed_tokens"]
                .as_u64()
                .unwrap()
                < cost
        );
        // Only reported writes contribute to the observed price of a miss.
        assert_eq!(scale["input_ratio"], 20.0);
        app.db.lock().execute(
            "UPDATE requests SET cache_write_tokens=input-cached WHERE run=?",
            [&r.id],
        )?;
        let written = plan()?;
        assert_eq!(written["calibration"]["input_ratio"], 25.0);
        assert_eq!(written["calibration"]["write_pairs"], 7);
        app.db.lock().execute(
            "UPDATE requests SET cache_write_12h_tokens=cache_write_tokens,
            cache_write_30m_tokens=0 WHERE run=?",
            [&r.id],
        )?;
        let extended = plan()?;
        assert_eq!(extended["calibration"]["input_ratio"], 50.0);
        assert_eq!(
            extended["outputs"][1]["alone"][2],
            (cost * 98).div_ceil(saving * 51)
        );
        Ok(())
    }
}
