//! Recovery for context overflow and explicit rejection of a new working note.
//! Each change is a new revision. The original history stays available.
use crate::*;
use helix_memory::{Fit, Oversize};
use rusqlite::OptionalExtension;

pub fn init(db: &Connection) -> Result<()> {
    // `size` and `input` belong to the last request with a known token count.
    // `compacted` is the run, its revision and the memory revision that made room
    // without an answer since. Rows of deleted chats have no more use.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_fit(
           scope TEXT PRIMARY KEY, model TEXT, size INTEGER, input INTEGER, compacted TEXT);
         DELETE FROM context_fit WHERE scope NOT IN (SELECT id FROM threads)
           AND scope NOT IN (SELECT id FROM runs);
         CREATE TEMP TRIGGER IF NOT EXISTS forget_context_fit BEFORE DELETE ON main.threads
         BEGIN
             DELETE FROM context_fit WHERE scope=old.id OR scope IN
                 (SELECT id FROM runs WHERE thread=old.id AND parent IS NOT NULL);
         END;",
    )?;
    Ok(())
}

#[derive(Debug)]
struct Overflow {
    base: i64,
    size: u64,
    /// The provider's error, or None if Helix did not send the request.
    refused: Option<anyhow::Error>,
}

impl std::fmt::Display for Overflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.refused {
            Some(error) => error.fmt(f),
            None => f.write_str("The next request does not fit into the context window."),
        }
    }
}
impl std::error::Error for Overflow {}

/// Collect calibration counters in the existing fit pass. The admission
/// and emergency compaction estimates stay in their original units.
#[derive(Default, Clone, Copy)]
pub struct Size {
    pub tokens: u64,
    text_bytes: u64,
    images: u64,
    other_media: bool,
}

fn measure(value: &Value) -> Size {
    fn bytes(value: &Value, size: &mut Size) -> u64 {
        match value {
            Value::String(text) if text.starts_with("data:") => {
                if text.starts_with("data:image/") {
                    size.images += 1;
                } else {
                    size.other_media = true;
                }
                4000
            }
            Value::String(text) => text.len() as u64 + 2,
            Value::Array(items) => items.iter().map(|v| bytes(v, size)).sum(),
            Value::Object(fields) => fields
                .iter()
                .map(|(key, value)| match (key.as_str(), value) {
                    ("encrypted_content", Value::String(text)) => text.len() as u64 * 3 / 4,
                    _ => key.len() as u64 + 4 + bytes(value, size),
                })
                .sum(),
            _ => 4,
        }
    }
    let mut size = Size::default();
    let total = bytes(value, &mut size);
    size.tokens = total / 4;
    size.text_bytes = total - 4000 * size.images;
    size
}

struct Scale {
    /// Size and tokens of the last answered request
    known: Option<(u64, u64)>,
    window: u64,
    limit: u64,
}

impl Scale {
    fn load(db: &Connection, r: &Run, settings: &Result<config::Config>) -> Result<Self> {
        let (window, _) = inference::window_size(r.model.as_deref(), r.context_window, settings);
        let known = db
            .query_row(
                "SELECT size,input FROM context_fit
                 WHERE scope=? AND model IS ? AND size>0 AND input>0",
                params![r.history_scope(), r.model],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let mut limit = window - inference::reserve(window) / 2;
        if known.is_none() {
            // The size is a guess. Let the provider decide a close case.
            limit += window / 4;
        }
        Ok(Self {
            known,
            window,
            limit,
        })
    }

    fn tokens(&self, size: u64) -> u64 {
        match self.known {
            Some((before, input)) if size >= before => input + (size - before),
            Some((before, input)) => scaled(size, input, before),
            None => size,
        }
    }

    /// The inverse of `tokens`.
    fn size(&self, tokens: u64) -> u64 {
        match self.known {
            Some((before, input)) if tokens >= input => before + (tokens - input),
            Some((before, input)) => scaled(tokens, before, input),
            None => tokens,
        }
    }
}

fn scaled(value: u64, by: u64, over: u64) -> u64 {
    (u128::from(value) * u128::from(by) / u128::from(over)) as u64
}

fn enabled(settings: &Result<config::Config>) -> bool {
    settings.as_ref().map_or(true, |config| config.auto_compact)
}

/// Returns the size of the request, or an error if it can't fit.
pub fn check(app: &App, r: &Run, base: i64, request: &Value) -> Result<Size> {
    let size = measure(request);
    let settings = config::load(&app.root);
    if enabled(&settings) {
        let scale = Scale::load(&app.db.lock(), r, &settings)?;
        if scale.tokens(size.tokens) > scale.limit {
            bail!(Overflow {
                base,
                size: size.tokens,
                refused: None
            });
        }
    }
    Ok(size)
}

/// Keep the size with a refusal for its length.
pub fn refused(error: anyhow::Error, base: i64, size: u64) -> anyhow::Error {
    if helix_provider::too_long(&error) {
        Overflow {
            base,
            size,
            refused: Some(error),
        }
        .into()
    } else {
        error
    }
}

pub fn unsent(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Overflow>()
        .is_some_and(|full| full.refused.is_none())
}

/// After an answer. A retried request has no token count of its own.
/// The count of an answer with web searches includes pages that are not in the
/// request, so it says nothing about the next one.
pub fn answered(
    db: &Connection,
    r: &Run,
    measurement: Size,
    turn: Option<&str>,
    response: &Value,
    input: Option<i64>,
) -> Result<()> {
    let searched = response["output"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["type"] == "web_search_call"));
    let Some(input) = input.filter(|_| !searched) else {
        db.execute(
            "UPDATE context_fit SET compacted=NULL WHERE scope=?",
            [r.history_scope()],
        )?;
        return Ok(());
    };
    if let Some(turn) = turn
        && !measurement.other_media
    {
        db.prepare_cached(
            "UPDATE context_samples SET text_bytes=?,image_count=? WHERE request_id=?",
        )?
        .execute(params![measurement.text_bytes, measurement.images, turn])?;
    }
    db.execute(
        "INSERT INTO context_fit(scope,model,size,input) VALUES(?,?,?,?)
         ON CONFLICT(scope) DO UPDATE SET
           model=excluded.model,size=excluded.size,input=excluded.input,compacted=NULL",
        params![r.history_scope(), r.model, measurement.tokens, input],
    )?;
    Ok(())
}

/// The provider named the new note before doing any work. Restore only
/// its text, keeping the latest selections, tool results and user messages.
/// Requiring a completed predecessor rules out a second recovery attempt.
pub fn recover_note(app: &Service, db: &Connection, r: &Run, turn: &str) -> Result<bool> {
    r.check(db)?;
    let revision: Option<i64> = db
        .query_row(
            "SELECT s.revision FROM requests q JOIN context_samples s ON s.request_id=q.id
             JOIN requests p ON p.rowid=(SELECT max(rowid) FROM requests
                 WHERE run=q.run AND kind='model' AND rowid<q.rowid)
             JOIN context_samples prior ON prior.request_id=p.id
             WHERE q.id=?1 AND q.run=?2 AND q.revision=?3 AND q.kind='model' AND q.status='failed'
               AND p.revision=q.revision AND p.status='completed' AND prior.revision+1=s.revision",
            params![turn, r.id, r.revision],
            |row| row.get(0),
        )
        .optional()?;
    let Some(base) = revision else {
        return Ok(false);
    };
    let memory = r.context(db, &app.root)?;
    if memory.revision()? != base {
        return Ok(false);
    }
    let (rejected, operation) = memory.note(base)?;
    if !matches!(operation.as_str(), "edit" | "files") || rejected.is_empty() {
        return Ok(false);
    }
    let previous = if base == 1 {
        String::new()
    } else {
        memory.note(base - 1)?.0
    };
    if previous == rejected {
        return Ok(false);
    }
    let saved = memory.command(json!({"op":"edit","base":base,"note":previous}))?;
    memory.signal(&format!("note_rejected:{turn}"), &json!({
        "event":"note_rejected","revision":saved["revision"],"rejected":base,
        "note":"ChatGPT rejected the latest working note. Helix restored the previous note and kept your other changes. The rejected note is available in memory history."
    }))?;
    event(
        db,
        &r.id,
        "activity",
        "Restored the previous working note after ChatGPT rejected the new one",
        json!({"tool":"memory","op":"edit","revision":saved["revision"],"automatic":true}),
    )?;
    Ok(true)
}

/// Returns true if the run can go on with a new request. This happens between
/// exchanges, once until the next answer.
pub fn make_room(app: &Service, r: &Run, turn: &str, error: &anyhow::Error) -> Result<bool> {
    let Some(full) = error.downcast_ref::<Overflow>() else {
        return Ok(false);
    };
    let (_publication, settings) = config::snapshot(&app.root);
    if !enabled(&settings) {
        return Ok(false);
    }
    app.transaction(|db| compact(app, db, r, turn, full, &settings))
}

fn compact(
    app: &Service,
    db: &Connection,
    r: &Run,
    turn: &str,
    full: &Overflow,
    settings: &Result<config::Config>,
) -> Result<bool> {
    if r.check(db).is_err() {
        // A new message or a stop came first. The caller looks again.
        return Ok(true);
    }
    let scale = Scale::load(db, r, settings)?;
    let used = scale.tokens(full.size);
    let (window, limit) = match full.refused {
        // The real window is smaller than what was sent, so stay clearly below.
        Some(_) => (scale.window.min(used), scale.limit.min(used - used / 16)),
        None => (scale.window, scale.limit),
    };
    // Leave some space for the notice below and other small additions.
    let limit = limit - (window / 64).min(1024);
    let detail = match &full.refused {
        Some(error) => format!(" {error}"),
        None => String::new(),
    };
    // New input or an edited note may need room again.
    let marker = |memory: i64| format!("{}:{}:{memory}", r.id, r.revision);
    let again: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM context_fit WHERE scope=? AND compacted=?)",
        [r.history_scope(), &marker(full.base)],
        |row| row.get(0),
    )?;
    ensure!(
        !again,
        "The next request still does not fit into the context window after Helix compacted the context. Send a message to try again, or start a new chat.{detail}"
    );
    let request = Oversize {
        base: full.base,
        size: full.size,
        limit: scale.size(limit),
        target: scale.size(window / 2),
    };
    let memory = r.history(db, &app.root);
    let (revision, previous) = match memory.fit(&request, |items| {
        items.iter().map(|v| measure(v).tokens).sum()
    })? {
        Fit::Compacted { revision, previous } => (revision, previous),
        Fit::Stale => return Ok(true),
        Fit::Exhausted => bail!(
            "The next request does not fit into the context window, and there is no earlier work left to leave out. Shorten the instructions, notes or messages, or start a new chat.{detail}"
        ),
        Fit::Protected(size) => bail!(
            "Your messages, the instructions, the working note and selected sources alone need about {} of {} tokens, so the next request does not fit. Shorten them or start a new chat.{detail}",
            scale.tokens(size),
            scale.window
        ),
    };
    memory.signal(
        &format!("compacted:{turn}"),
        &json!({
            "event":"context_compacted","revision":revision,
            "note":format!("The next request did not fit, so Helix left out the oldest exchanges, attached files and job output. Nothing was deleted. Find them with memory index, search and recall, and keep what matters in your note. memory {{op:'restore',revision:{previous}}} brings back the earlier view if there is room. It also brings back the note and sources of that revision, so write newer notes again.")
        }),
    )?;
    db.execute(
        "INSERT INTO context_fit(scope,compacted) VALUES(?,?)
         ON CONFLICT(scope) DO UPDATE SET compacted=excluded.compacted",
        [r.history_scope(), &marker(revision)],
    )?;
    event(
        db,
        &r.id,
        "activity",
        "Compacted context",
        json!({"tool":"memory","op":"compact","revision":revision,"automatic":true}),
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_rejected_note_recovers_once_without_overwriting_owner_edits() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        app.transaction(|db| {
            let memory = r.context(db, &app.root)?;
            let request = |id: &str, status: &str| -> Result<()> {
                db.execute(
                    "INSERT INTO requests(id,run,revision,kind,started_ms,status)
                     VALUES(?,?,?,'model',0,?)",
                    params![id, r.id, r.revision, status],
                )?;
                db.execute(
                    "INSERT INTO context_samples(request_id,revision) VALUES(?,?)",
                    params![id, memory.revision()?],
                )?;
                Ok(())
            };
            memory.write_note("", "owner")?;
            request("accepted", "completed")?;
            memory.command(json!({"op":"edit","note":"draft"}))?;
            request("refused", "failed")?;
            assert!(recover_note(&app, db, &r, "refused")?);
            assert_eq!(memory.note(3)?.0, "owner");
            assert_eq!(memory.note(2)?.0, "draft");
            request("retry", "failed")?;
            assert!(!recover_note(&app, db, &r, "retry")?);

            request("next", "completed")?;
            memory.command(json!({"op":"edit","note":"another draft"}))?;
            request("late", "failed")?;
            memory.write_note("another draft", "correction")?;
            assert!(!recover_note(&app, db, &r, "late")?);
            assert_eq!(memory.note(memory.revision()?)?.0, "correction");
            Ok(())
        })
    }
}
