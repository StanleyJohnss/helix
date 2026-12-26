//! Local context measurements. Only counters and operation names survive a request.
use crate::*;
use rusqlite::OptionalExtension;

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_samples(
            request_id TEXT PRIMARY KEY REFERENCES requests(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL, operation TEXT,
            before_bytes INTEGER, after_bytes INTEGER, common_prefix_bytes INTEGER,
            estimated_saved_tokens INTEGER, estimated_reprocessed_tokens INTEGER,
            break_even_requests INTEGER
        );",
    )?;
    Ok(())
}

/// One historical observation after all results of the producing request.
/// Never use a different turn's usage or sum across provider retries.
pub fn meter(
    db: &Connection,
    r: &Run,
    turn: &str,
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
    Ok(Some(format!(
        "[Helix previous input {tokens}/{window}{cache}]"
    )))
}

#[derive(Default)]
pub struct Change {
    operation: Option<String>,
    view: Option<(usize, usize, usize)>,
    preview: Value,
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
            "SELECT c.revision,q.input FROM requests q JOIN context_samples c ON c.request_id=q.id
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
        change.preview = memory.selection_estimate(prior, tokens).unwrap_or_default();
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
    async fn measured_edits_follow_the_exact_request_and_preserve_the_receipt() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let settings = config::load(&app.root);
        let db = app.db.lock();
        let memory = r.history(&db, &app.root);
        let request = |id: &str, attempts: i64| -> Result<()> {
            db.execute(
                "INSERT INTO requests(id,run,revision,kind,started_ms,status,input,cached,attempts)
                VALUES(?,?,?,'model',0,'completed',2000,1800,?)",
                params![id, r.id, r.revision, attempts],
            )?;
            Ok(())
        };
        request("old", 1)?;
        record(&db, "old", 0, Change::default())?;
        let observation = meter(&db, &r, "old", &settings)?.unwrap();
        assert!(observation.contains("cache 90.0%"));
        let call =
            json!({"type":"function_call","call_id":"id","name":"workspace","arguments":"{}"});
        let result = json!({"type":"function_call_output","call_id":"id","output":"measurement".repeat(500)});
        memory.exchange_with_meter("old", &[call], &[result], Some(&observation))?;
        let original = serde_json::to_vec(&memory.input()?)?;
        let page = memory.command(json!({"op":"plan"}))?;
        memory.command(json!({"op":"edit","hide":[page["outputs"][0]["id"]]}))?;
        let input = memory.input()?;
        assert_eq!(input.last().unwrap()["content"], observation);
        let projected = serde_json::to_vec(&input)?;
        let prefix = original
            .iter()
            .zip(&projected)
            .take_while(|(a, b)| a == b)
            .count();
        let sample = change(&db, &r, &app.root, 1, &input)?;
        assert_eq!(sample.view, Some((original.len(), projected.len(), prefix)));
        assert_eq!(
            sample.preview["estimated_saved_tokens"],
            page["preview"]["estimated_saved_tokens"]
        );
        request("new", 1)?;
        record(&db, "new", 1, sample)?;
        request("retried", 2)?;
        assert!(meter(&db, &r, "retried", &settings)?.is_none());
        let stats = inference::context_state(&db, &r, &app.root, &settings)?;
        assert_eq!(stats["last_edit"]["common_prefix_bytes"], prefix);
        db.execute("DELETE FROM requests WHERE id='new'", [])?;
        assert!(inference::context_state(&db, &r, &app.root, &settings)?["last_edit"].is_null());
        Ok(())
    }
}
