//! Find words in every chat, archived ones included, and open the history
//! around a result. The window for new activity is left alone.
use crate::history::{self, MAX_EVENTS};
use crate::*;
use rusqlite::OpenFlags;
use std::{cmp::Reverse, collections::BinaryHeap, sync::atomic::AtomicU64};

const LIMIT: usize = 50;
const MAX_QUERY: usize = 200;
/// Characters of context on each side of a match.
const LEAD: usize = 30;
const TRAIL: usize = 160;
const PAGE_BYTES: usize = 4 * 1024 * 1024;
/// How much follows the message a page is opened around.
const AFTER: usize = 100;
const AFTER_BYTES: usize = 1024 * 1024;

pub fn init(db: &Connection) -> Result<()> {
    // Literal queries shorter than three characters still use the partial index.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS said_events ON events(id) WHERE kind IN ('user','answer','assistant');",
    )?;
    Ok(())
}

/// Only the latest search matters: a new one ends the one before it.
#[derive(Default)]
pub struct Searches(AtomicU64);

pub async fn search(app: &App, args: &Value) -> Result<Value> {
    let ticket = app.searches.0.fetch_add(1, Ordering::Relaxed) + 1;
    let query = args["query"].as_str().unwrap_or_default().trim().to_owned();
    if query.is_empty() {
        return Ok(json!({"results":[],"more":false}));
    }
    ensure!(
        query.chars().count() <= MAX_QUERY,
        "Search for up to {MAX_QUERY} characters."
    );
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        // A long scan must not hold the connection that tasks write through.
        let db = Connection::open_with_flags(
            app.root.join("history.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(4))?;
        scan(&db, &query, || {
            app.shutdown.is_cancelled() || app.searches.0.load(Ordering::Relaxed) != ticket
        })
    })
    .await?
}

// Use the same Unicode simple folds as the verifier. SQLite's own trigram
// folding misses, for example, historical Cyrillic and Cherokee. One trigram
// from each end bounds the expression independently of the query length.
fn candidates(query: &str) -> Option<String> {
    use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};
    fn term(chars: &[char]) -> String {
        let mut terms = vec![String::new()];
        for &c in chars {
            let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
            class.case_fold_simple();
            let mut expanded = Vec::new();
            for range in class.iter() {
                for variant in range.start()..=range.end() {
                    for prefix in &terms {
                        expanded.push(format!("{prefix}{variant}"));
                    }
                }
            }
            terms = expanded;
        }
        let alternatives = terms
            .iter()
            .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
            .collect::<Vec<_>>();
        format!("({})", alternatives.join(" OR "))
    }
    let chars: Vec<_> = query.chars().collect();
    if chars.len() < 3 || query.contains('\0') {
        return None;
    }
    let first = term(&chars[..3]);
    let last = &chars[chars.len() - 3..];
    Some(if last == &chars[..3] {
        first
    } else {
        format!("{first} AND {}", term(last))
    })
}

fn scan(db: &Connection, query: &str, cancelled: impl Fn() -> bool) -> Result<Value> {
    let pattern = regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()?;
    let filter = candidates(query);
    let mut said = db.prepare(if filter.is_some() {
        // Merge the descending scans. Sorting all matching text would defer
        // cancellation and the 51-row cutoff until the entire scan finished.
        "SELECT f.rowid,e.text FROM message_fts(?1) f CROSS JOIN events e ON e.id=f.rowid
         WHERE instr(e.text,char(0))=0
         UNION ALL SELECT id,text FROM events INDEXED BY message_nul
           WHERE instr(text,char(0))>0 AND kind IN ('user','answer','assistant')
         ORDER BY 1 DESC"
    } else {
        "SELECT id,text FROM events INDEXED BY said_events
         WHERE ?1 IS NULL AND kind IN ('user','answer','assistant') ORDER BY id DESC"
    })?;
    // Subagents have their own transcript, and text still being written may
    // turn out to be a progress message.
    let mut place = db.prepare(
        "SELECT json_object('event',e.id,'thread',t.id,'title',t.title,
           'at',coalesce(nullif(json_extract(e.data,'$.sent_at'),0),e.at),
           'role',iif(e.kind='assistant','assistant','user'))
         FROM events e JOIN runs r ON r.id=e.run JOIN threads t ON t.id=r.thread
         WHERE e.id=? AND r.parent IS NULL AND NOT coalesce(json_extract(e.data,'$.streaming'),0)",
    )?;
    let mut results = vec![];
    let mut more = false;
    let mut events = said.query([filter])?;
    while let Some(event) = events.next()? {
        ensure!(!cancelled(), "This search was replaced.");
        let text = event.get_ref(1)?.as_str()?;
        let Some(hit) = pattern.find(text) else {
            continue;
        };
        let Some(row) = place
            .query_map([event.get::<_, i64>(0)?], |row| row.get::<_, String>(0))?
            .next()
            .transpose()?
        else {
            continue;
        };
        if results.len() == LIMIT {
            more = true;
            break;
        }
        let mut result: Value = serde_json::from_str(&row)?;
        let (before, after) = (&text[..hit.start()], &text[hit.end()..]);
        result["before"] = json!(lead(before));
        result["match"] = json!(flat(hit.as_str().chars()));
        result["after"] = json!(trail(after));
        results.push(result);
    }
    Ok(json!({"results":results,"more":more}))
}

/// One line of text: every run of spaces and line breaks is a single space.
fn flat(text: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in text {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

fn lead(text: &str) -> String {
    let Some((start, _)) = text.char_indices().rev().nth(LEAD) else {
        return flat(text.chars()).trim_start().into();
    };
    let near = &text[start..];
    // Begin at a word where there is one.
    let word = near
        .find(char::is_whitespace)
        .map_or(near, |at| &near[at..]);
    let word = if word.trim().is_empty() { near } else { word };
    format!("…{}", flat(word.chars()).trim_start())
}

fn trail(text: &str) -> String {
    let near = flat(text.chars().take(TRAIL));
    if text.chars().nth(TRAIL).is_some() {
        format!("{}…", near.trim_end())
    } else {
        near.trim_end().into()
    }
}

/// A page that ends a little after one message, wherever it is in the chat.
pub fn around(db: &Connection, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?;
    let event = args["event"].as_i64().context("Missing event")?;
    ensure!(
        db.query_row::<bool, _, _>(
            "SELECT EXISTS(SELECT 1 FROM events e JOIN runs r ON r.id=e.run WHERE e.id=? AND r.thread=?)",
            params![event, thread],
            |row| row.get(0)
        )?,
        "This message is no longer in the chat."
    );
    // The page ends with the event itself, so the reader holds no turn of it yet.
    let mut page = history::around(db, thread, event)?;
    let later = later(db, thread, event, AFTER, AFTER_BYTES)?;
    for key in ["events", "artifacts"] {
        let list = page[key].as_array_mut().context("Missing page")?;
        list.extend(later[key].as_array().into_iter().flatten().cloned());
    }
    page["has_later"] = later["has_later"].clone();
    Ok(page)
}

/// The page after an event, the counterpart of `history.before`.
pub fn after(db: &Connection, args: &Value) -> Result<Value> {
    let after = args["after"]
        .as_i64()
        .filter(|v| *v > 0)
        .context("Missing history boundary")?;
    later(db, required(args, "thread")?, after, MAX_EVENTS, PAGE_BYTES)
}

fn later(db: &Connection, thread: &str, after: i64, count: usize, bytes: usize) -> Result<Value> {
    let mut record = db.prepare_cached(
        "SELECT json_object('id',e.id,'run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data)),
          CASE WHEN a.id IS NOT NULL THEN json_object(
              'artifact_id',a.id,'run',a.run,'revision',a.revision,'manifest',json(a.manifest),'state',json(a.state)) END
         FROM live_events e
         LEFT JOIN artifacts a ON e.kind='artifact' AND a.id=json_extract(e.data,'$.artifact_id') AND a.run=e.run
         WHERE e.id=?",
    )?;
    let (mut events, mut artifacts) = (vec![], vec![]);
    let (mut size, mut more) = (0, false);
    for id in next(db, thread, after, count + 1)? {
        let mut rows = record.query([id])?;
        let row = rows.next()?.context("Missing event")?;
        let event = row.get_ref(0)?.as_str()?;
        let artifact = row.get_ref(1)?.as_str_or_null()?;
        size += event.len() + artifact.map_or(0, str::len) + 2;
        if events.len() == count || (size > bytes && !events.is_empty()) {
            more = true;
            break;
        }
        events.push(serde_json::from_str::<Value>(event)?);
        if let Some(artifact) = artifact {
            artifacts.push(serde_json::from_str::<Value>(artifact)?);
        }
    }
    Ok(json!({"thread":thread,"events":events,"artifacts":artifacts,"has_later":more}))
}

/// The IDs that follow an event. An index orders the events of each run, so
/// merge the runs instead of sorting the whole chat.
fn next(db: &Connection, thread: &str, after: i64, count: usize) -> Result<Vec<i64>> {
    let mut heads = BinaryHeap::new();
    let mut runs = db.prepare_cached(
        "SELECT r.id,(SELECT min(id) FROM events WHERE run=r.id AND id>?2) FROM runs r WHERE r.thread=?1",
    )?;
    let mut rows = runs.query(params![thread, after])?;
    while let Some(row) = rows.next()? {
        if let Some(id) = row.get::<_, Option<i64>>(1)? {
            heads.push(Reverse((id, row.get::<_, String>(0)?)));
        }
    }
    let mut own = db.prepare_cached("SELECT id FROM events WHERE run=?1 AND id>=?2 ORDER BY id")?;
    let mut ids = vec![];
    while let Some(Reverse((head, run))) = heads.pop() {
        // Take this run's events until another run has an older one.
        let limit = heads.peek().map_or(i64::MAX, |Reverse((id, _))| *id);
        let mut rows = own.query(params![run, head])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if id > limit {
                heads.push(Reverse((id, run)));
                break;
            }
            ids.push(id);
            if ids.len() == count {
                return Ok(ids);
            }
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn find(app: &App, query: &str) -> Result<Vec<Value>> {
        let found = commands::handle(app, "chat.search", &json!({"query":query}), &uuid()).await?;
        Ok(found["results"].as_array().unwrap().clone())
    }

    async fn another(app: &App, text: &str) -> Result<Run> {
        let title = json!({"title":"Second"});
        let thread = commands::handle(app, "thread.create", &title, &uuid()).await?;
        let args = json!({"thread":thread["id"],"text":text});
        let run = commands::handle(app, "send", &args, &uuid()).await?;
        Run::get(&app.db.lock(), s(&run["run"]))
    }

    #[tokio::test]
    async fn search_reads_the_words_of_every_chat_literally() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let other = another(&app, "Проверь НАСТРОЙКИ окна").await?;
        let long = format!(
            "{}\n\ncall foo_bar(1)  now {}",
            "до ".repeat(200),
            "é".repeat(400)
        );
        app.transaction(|db| {
            event(db, &run.id, "assistant", &long, json!({}))?;
            event(db, &run.id, "answer", "fooXbar 100% ᲀек ᎠᎡᎢ", json!({}))?;
            event(db, &run.id, "answer", "a\0tail", json!({}))?;
            event(db, &run.id, "commentary", "foo_bar progress", json!({}))?;
            event(db, &run.id, "summary", "foo_bar thinking", json!({}))?;
            event(db, &run.id, "tool", "foo_bar", json!({"output":"foo_bar"}))?;
            event(
                db,
                &run.id,
                "assistant",
                "foo_bar unfinished",
                json!({"streaming":true}),
            )?;
            db.execute(
                "UPDATE runs SET parent=?1,root_run=?1 WHERE id=?2",
                [&run.id, &other.id],
            )?;
            Ok(())
        })?;
        assert!(
            find(&app, "настройки").await?.is_empty(),
            "a subagent's words"
        );
        app.transaction(|db| {
            db.execute(
                "UPDATE runs SET parent=NULL,root_run=id WHERE id=?",
                [&other.id],
            )?;
            Ok(())
        })?;
        let found = find(&app, " настройки ").await?;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (&found[0]["thread"], &found[0]["title"], &found[0]["role"]),
            (&json!(other.thread), &json!("Second"), &json!("user"))
        );
        assert_eq!(
            (&found[0]["before"], &found[0]["match"], &found[0]["after"]),
            (&json!("Проверь "), &json!("НАСТРОЙКИ"), &json!(" окна"))
        );

        let found = find(&app, "FOO_BAR").await?;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["role"], "assistant");
        let excerpt = [s(&found[0]["before"]), s(&found[0]["after"])];
        assert!(
            excerpt[0].starts_with("…до ") && excerpt[0].ends_with("до call "),
            "{excerpt:?}"
        );
        assert!(
            excerpt[1].starts_with("(1) now é") && excerpt[1].ends_with("é…"),
            "{excerpt:?}"
        );
        assert!(excerpt.iter().all(|text| text.chars().count() <= TRAIL + 1));
        assert!(find(&app, "foo.bar").await?.is_empty());
        for query in ["100%", "век", "ꭰꭱꭲ", "tail", "Xb"] {
            assert_eq!(find(&app, query).await?.len(), 1, "{query}");
        }
        assert!(find(&app, "  ").await?.is_empty());
        assert!(find(&app, &"x".repeat(MAX_QUERY + 1)).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_search_stops_at_the_limit_or_when_replaced() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        app.transaction(|db| {
            for n in 0..=LIMIT {
                event(db, &run.id, "answer", &format!("needle {n}"), json!({}))?;
            }
            Ok(())
        })?;
        let db = app.db.lock();
        let found = scan(&db, "needle", || false)?;
        assert_eq!(found["results"].as_array().unwrap().len(), LIMIT);
        assert_eq!(found["results"][0]["after"], format!(" {LIMIT}"));
        assert_eq!(found["more"], true);
        assert_eq!(scan(&db, "needle 1", || false)?["more"], false);
        assert!(scan(&db, "needle", || true).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn pages_around_a_message_join_without_gaps() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let other = another(&app, "Not in this chat").await?;
        app.transaction(|db| {
            // A second run in the same chat, with events of both interleaved.
            db.execute(
                "UPDATE runs SET thread=?,parent=? WHERE id=?",
                [&run.thread, &run.id, &other.id],
            )?;
            for n in 0..1500 {
                let owner = if n % 7 < 3 { &other.id } else { &run.id };
                event(db, owner, "commentary", &format!("step {n}"), json!({}))?;
            }
            Ok(())
        })?;
        let all = rows(
            &app.db.lock(),
            "SELECT json_quote(e.id) FROM events e JOIN runs r ON r.id=e.run WHERE r.thread=? ORDER BY e.id",
            [&run.thread],
        )?;
        let ids = |page: &Value| -> Vec<Value> {
            page["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["id"].clone())
                .collect()
        };
        let target = &all[700];
        let ask = json!({"thread":run.thread,"event":target});
        let page = commands::handle(&app, "history.around", &ask, &uuid()).await?;
        assert_eq!(ids(&page), all[701 - MAX_EVENTS..=700 + AFTER]);
        assert_eq!(
            (&page["has_earlier"], &page["has_later"]),
            (&json!(true), &json!(true))
        );
        let mut seen = ids(&page);
        let mut later = page["has_later"] == true;
        while later {
            let ask = json!({"thread":run.thread,"after":seen.last()});
            let page = commands::handle(&app, "history.after", &ask, &uuid()).await?;
            seen.extend(ids(&page));
            later = page["has_later"] == true;
        }
        assert_eq!(seen, all[701 - MAX_EVENTS..]);
        let ask = json!({"thread":uuid(),"event":target});
        assert!(
            commands::handle(&app, "history.around", &ask, &uuid())
                .await
                .is_err()
        );
        Ok(())
    }
}
