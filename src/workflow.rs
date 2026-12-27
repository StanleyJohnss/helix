//! Workflow suggestions. Counts finished work since the last routine review and,
//! when asked, describes repeated and noisy commands from the saved history.
//!
//! Everything here is local and deterministic. Nothing calls a model or the
//! network, and nothing runs until the interface asks. The summary holds command
//! shapes, never command text, so values typed into commands stay on this Mac.
use crate::usage::Item;
use crate::*;
use rusqlite::{OpenFlags, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;

mod shape;
pub(crate) use shape::read_paths;

const FILE: &str = "workflow.json";
/// The card appears after this many finished chats, or after this many commands
/// that also returned this much text.
const CHATS: usize = 20;
const CALLS: u64 = 50;
const BYTES: u64 = 500_000;
/// How long Later hides the card.
const SNOOZE: i64 = 7 * 86_400;
/// Older work is left out, as in Usage Details.
const DAYS: i64 = 30;
/// One count reads at most this much saved history, newest first.
const BLOCKS: usize = 20_000;
const READ: usize = 64 << 20;
/// The summary is part of a chat message.
const SUMMARY: usize = 6_000;
/// A result of this size is worth naming on its own.
const NOISY: u64 = 8_000;
const REVIEWS: usize = 40;
/// Runs of past reviews, kept because a rewind can move them to another chat.
const REVIEW_RUNS: usize = 1_000;
/// Chats the summary lists by number.
const LISTED: usize = 14;

/// Guards the file. Take it before the database lock.
static STATE: Mutex<()> = Mutex::new(());

/// A missing file means the defaults. A file that cannot be read or parsed
/// means off, so that damage never brings the card back.
fn load(app: &Service) -> Value {
    let found = match std::fs::read(app.root.join(FILE)) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return json!({}),
        Err(_) => None,
    };
    let Some(mut state) = found.filter(Value::is_object) else {
        return json!({"enabled":false});
    };
    // Valid JSON can still be damaged. Keep intact accounts and never index a
    // non-object as a batch when the owner next clicks Later.
    let mut damaged = state.get("enabled").is_some_and(|v| !v.is_boolean());
    if let Some(accounts) = state.get_mut("accounts") {
        if let Some(accounts) = accounts.as_object_mut() {
            let count = accounts.len();
            accounts.retain(|_, batch| batch.is_object());
            damaged |= accounts.len() != count;
        } else {
            damaged = true;
            *accounts = json!({});
        }
    }
    if damaged {
        state["enabled"] = json!(false);
    }
    state
}

fn save(app: &Service, state: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(&app.root)?;
    file.write_all(&serde_json::to_vec(state)?)?;
    file.as_file().sync_all()?;
    file.persist(app.root.join(FILE))?;
    Ok(())
}

/// For bookkeeping on the way to something else, which must not fail with it.
fn keep(app: &Service, state: &Value) {
    if let Err(error) = save(app, state) {
        eprintln!("Unable to save workflow suggestions: {error:#}");
    }
}

/// The signed-in ChatGPT account. Each keeps its own batch and cooldown, and
/// only its chats are counted.
fn account(app: &Service) -> String {
    s(&app.profiles.lock()["provider"]["account"]).to_owned()
}

fn check_account(args: &Value, account: &str) -> Result<()> {
    ensure!(
        args.get("account").is_none_or(|seen| seen == account),
        "Your ChatGPT account changed. Try again."
    );
    Ok(())
}

fn ids(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Where the review chat stands.
enum Review {
    Done,
    Running,
    Stopped,
    Missing,
}

fn review(db: &Connection, thread: &str, account: &str) -> Result<Review> {
    let found: Option<(bool, bool, i64)> = db
        .query_row(
            // Reaching a question means the analysis reached the owner.
            "SELECT coalesce(max(r.status='completed'),0)
                    OR EXISTS(SELECT 1 FROM questions q JOIN runs a ON a.id=q.run
                              WHERE a.thread=?1 AND a.account=?2 AND q.approval IS NULL),
                    coalesce(max(r.status IN ('ready','running','waiting','paused')),0), count(*)
             FROM runs r WHERE r.thread=?1 AND r.account=?2 AND r.parent IS NULL",
            [thread, account],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(match found {
        Some((true, ..)) => Review::Done,
        Some((_, true, _)) => Review::Running,
        Some((.., runs)) if runs > 0 => Review::Stopped,
        _ => Review::Missing,
    })
}

/// Settles one account's review chat. Returns it while it is still running.
fn advance(db: &Connection, account: &str, batch: &mut Value, now: i64) -> Result<Option<String>> {
    // A clock that was ahead must not hide new work until it catches up.
    for (key, latest) in [
        ("last_workflow_review_at", now),
        ("snoozed_until", now + SNOOZE),
    ] {
        if batch[key].as_i64().is_some_and(|at| at > latest) {
            batch[key] = json!(latest);
        }
    }
    let Some(thread) = batch["pending"]["thread"].as_str().map(str::to_owned) else {
        return Ok(None);
    };
    let at = batch["pending"]["at"].as_i64().unwrap_or(now).min(now);
    let stopped = batch["pending"]["stopped"] == true;
    match review(db, &thread, account)? {
        Review::Done => {
            batch["last_workflow_review_at"] = json!(at);
            batch["snoozed_until"] = Value::Null;
            batch["pending"] = Value::Null;
        }
        Review::Running => return Ok(Some(thread)),
        // Stopped before it said anything: the work still waits for a review,
        // but the card should not come straight back. The chat can be continued.
        Review::Stopped if !stopped => {
            batch["snoozed_until"] = json!(now + SNOOZE);
            batch["pending"]["stopped"] = json!(true);
        }
        Review::Stopped => {}
        // The message may still be on its way, or it was never sent.
        Review::Missing if now.saturating_sub(at) > 86_400 => batch["pending"] = Value::Null,
        Review::Missing => {}
    }
    Ok(None)
}

/// Brings the saved state up to date with the review chats and the clock.
/// Returns the chat of the signed-in account's running review.
fn refresh(app: &Service, state: &mut Value, now: i64, current: &str) -> Result<Option<String>> {
    let before = state.clone();
    let mut running = None;
    let db = app.db.lock();
    if let Some(accounts) = state.get_mut("accounts").and_then(Value::as_object_mut) {
        for (id, batch) in accounts {
            let found = advance(&db, id, batch, now)?;
            if id == current {
                running = found;
            }
        }
    }
    // Note the runs of each review while they are still in its chat. The list
    // is read back in one order, so an unchanged history leaves it unchanged.
    if state["reviews"].is_array() {
        let known = state["review_runs"].as_array().cloned().unwrap_or_default();
        let mut runs = rows(
            &db,
            "SELECT json_quote(id) FROM runs WHERE thread IN (SELECT value FROM json_each(?1))
             OR id IN (SELECT value FROM json_each(?2)) ORDER BY rowid DESC LIMIT ?3",
            params![
                state["reviews"].to_string(),
                json!(known).to_string(),
                REVIEW_RUNS as i64
            ],
        )?;
        runs.reverse();
        if !runs.is_empty() {
            state["review_runs"] = json!(runs);
        }
    }
    drop(db);
    if *state != before {
        keep(app, state);
    }
    Ok(running)
}

/// Records finished reviews before their chats are deleted or rewound. A failure
/// is only logged: it must never stop the owner from doing either.
pub fn settle(app: &Service) {
    let _state = STATE.lock();
    let mut state = load(app);
    if state["reviews"].is_array()
        && let Err(error) = refresh(app, &mut state, now(), &account(app))
    {
        eprintln!("Unable to update workflow suggestions: {error:#}");
    }
}

pub fn set(app: &App, a: &Value) -> Result<Value> {
    let enabled = a["enabled"]
        .as_bool()
        .context("Expected enabled as a boolean.")?;
    let _state = STATE.lock();
    let mut state = load(app);
    state["enabled"] = json!(enabled);
    save(app, &state)?;
    Ok(json!({"enabled":enabled}))
}

pub async fn later(app: &App, args: &Value) -> Result<Value> {
    {
        let _state = STATE.lock();
        let mut state = load(app);
        let account = account(app);
        check_account(args, &account)?;
        state["accounts"][account]["snoozed_until"] = json!(now() + SNOOZE);
        save(app, &state)?;
    }
    status(app).await
}

/// The saved state after a refresh, and what it means for counting.
struct Window {
    enabled: bool,
    since: i64,
    /// The count starts at the last review, not at the 30-day limit.
    reviewed: bool,
    snoozed_until: i64,
    reviewing: Option<String>,
    account: String,
    skip: Skip,
}

/// What is left out of the count: review chats, their runs wherever a rewind
/// put them, and chats that used another account.
#[derive(Default)]
struct Skip {
    chats: HashSet<String>,
    runs: HashSet<String>,
}

impl Skip {
    fn has(&self, chat: &str, run: &str) -> bool {
        self.chats.contains(chat) || self.runs.contains(run)
    }
}

fn window(app: &Service, state: &mut Value, now: i64) -> Result<Window> {
    let account = account(app);
    let reviewing = refresh(app, state, now, &account)?;
    let batch = &state["accounts"][&account];
    let limit = now - DAYS * 86_400;
    let last = batch["last_workflow_review_at"].as_i64();
    Ok(Window {
        // On unless turned off: showing the card costs nothing.
        enabled: state["enabled"] != false,
        since: last.map_or(limit, |at| at.max(limit)),
        reviewed: last.is_some_and(|at| at >= limit),
        snoozed_until: batch["snoozed_until"].as_i64().unwrap_or(0),
        reviewing,
        skip: Skip {
            chats: ids(&state["reviews"]).map(str::to_owned).collect(),
            runs: ids(&state["review_runs"]).map(str::to_owned).collect(),
        },
        account,
    })
}

impl Window {
    /// Leaves out chats of other accounts, as the daily tip does.
    fn skip_other_accounts(&mut self, db: &Connection) -> Result<()> {
        let foreign = rows(
            db,
            "SELECT DISTINCT json_quote(thread) FROM runs WHERE account<>?",
            [&self.account],
        )?;
        self.skip
            .chats
            .extend(foreign.iter().map(|id| s(id).to_owned()));
        Ok(())
    }
}

/// A separate connection, so reading history never holds up running tasks.
fn reader(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(4))?;
    // Foreign chat IDs, command history and chat titles must describe one
    // snapshot. This read transaction ends when the connection closes.
    db.execute_batch("BEGIN")?;
    Ok(db)
}

#[derive(Default, Clone, Copy)]
struct Sum {
    calls: u64,
    bytes: u64,
}

impl Sum {
    fn add(&mut self, bytes: u64) {
        self.calls += 1;
        self.bytes += bytes;
    }
}

struct Command {
    chat: String,
    shape: String,
    bytes: u64,
}

#[derive(Default)]
struct History {
    /// Commands run through Bash and Code Mode, newest first.
    commands: Vec<Command>,
    tools: BTreeMap<String, Sum>,
    chats: BTreeMap<String, Sum>,
    total: Sum,
    /// The budget ran out before the start of the window.
    partial: bool,
}

/// Saved tool calls since `since`, without what is skipped. Subagents count
/// for the chat that started them.
fn history(
    db: &Connection,
    since: i64,
    skip: &Skip,
    mut shapes: Option<&mut shape::Shapes>,
) -> Result<History> {
    let mut found = History::default();
    // Walk back from the newest block and stop once the rows are clearly older,
    // so the cost follows the window rather than the size of the archive.
    let mut query = db.prepare(
        "SELECT r.thread,b.observed,b.items,b.run FROM memory_blocks b LEFT JOIN runs r ON r.id=b.run
         WHERE b.kind='exchange' ORDER BY b.seq DESC",
    )?;
    let mut rows = query.query([])?;
    let (mut older, mut blocks, mut read) = (0, 0, 0);
    while let Some(row) = rows.next()? {
        if row.get::<_, i64>(1)? < since {
            older += 1;
            // A clock change can leave a few blocks out of order.
            if older > 200 {
                break;
            }
            continue;
        }
        older = 0;
        let Some(chat) = row.get::<_, Option<String>>(0)? else {
            continue;
        };
        if skip.has(&chat, row.get_ref(3)?.as_str().unwrap_or_default()) {
            continue;
        }
        let Ok(text) = row.get_ref(2)?.as_str() else {
            continue;
        };
        blocks += 1;
        read += text.len();
        if blocks > BLOCKS || read > READ {
            found.partial = true;
            break;
        }
        let Ok(items) = serde_json::from_str::<Vec<Item>>(text) else {
            continue;
        };
        let calls: HashMap<&str, &Item> = items
            .iter()
            .filter(|item| item.kind == "function_call")
            .filter_map(|item| Some((item.call_id.as_deref()?, item)))
            .collect();
        for item in items.iter().filter(|i| i.kind == "function_call_output") {
            let Some(call) = item.call_id.as_deref().and_then(|id| calls.get(id)) else {
                continue;
            };
            let Some(name) = call.name.as_deref() else {
                continue;
            };
            let bytes = item.output.text;
            found.tools.entry(name.to_owned()).or_default().add(bytes);
            if name != "workspace" {
                continue;
            }
            let Ok(args) = serde_json::from_str::<Value>(call.arguments.as_deref().unwrap_or(""))
            else {
                continue;
            };
            let script = match s(&args["op"]) {
                "bash" => &args["command"],
                "code" => &args["script"],
                _ => continue,
            };
            found.total.add(bytes);
            found.chats.entry(chat.clone()).or_default().add(bytes);
            if let Some(shapes) = shapes.as_deref_mut() {
                let shape = if args["op"] == "code" {
                    shapes.code(s(script))
                } else {
                    shapes.bash(s(script))
                };
                found.commands.push(Command {
                    chat: chat.clone(),
                    shape,
                    bytes,
                });
            }
        }
    }
    Ok(found)
}

/// Chats with a task that finished since `since` and nothing still running.
/// The turns a rewind moved aside belong to the chat they came from.
fn finished(
    db: &Connection,
    since: i64,
    skip: &Skip,
    origins: &HashMap<String, String>,
) -> Result<usize> {
    let mut query = db.prepare(
        "SELECT r.thread,r.id FROM runs r
         WHERE r.parent IS NULL AND r.status='completed' AND r.ended>=?1
           AND NOT EXISTS(SELECT 1 FROM runs a WHERE a.thread=r.thread
                          AND a.status IN ('ready','running','waiting','paused'))",
    )?;
    let mut rows = query.query([since])?;
    let mut chats = HashSet::new();
    while let Some(row) = rows.next()? {
        let chat = row.get_ref(0)?.as_str()?;
        if !skip.has(chat, row.get_ref(1)?.as_str()?) {
            let mut origin = chat;
            // Bounded, in case two records ever point at each other.
            for _ in 0..origins.len() {
                let Some(earlier) = origins.get(origin) else {
                    break;
                };
                origin = earlier;
            }
            chats.insert(origin.to_owned());
        }
    }
    Ok(chats.len())
}

fn counts(chats: usize, found: &History, window: &Window) -> Value {
    json!({"chats":chats,"calls":found.total.calls,"output_bytes":found.total.bytes,
        "output_tokens":found.total.bytes.div_ceil(4),"since":window.since,
        "reviewed":window.reviewed,"partial":found.partial,"reviewing":window.reviewing})
}

fn due(chats: usize, total: Sum) -> bool {
    chats >= CHATS || (total.calls >= CALLS && total.bytes >= BYTES)
}

pub async fn status(app: &App) -> Result<Value> {
    let now = now();
    let mut window = {
        let _state = STATE.lock();
        window(app, &mut load(app), now)?
    };
    let origins = rewind::origins(app);
    let path = app.root.join("history.sqlite3");
    tokio::task::spawn_blocking(move || {
        let db = reader(&path)?;
        window.skip_other_accounts(&db)?;
        let chats = finished(&db, window.since, &window.skip, &origins)?;
        let found = history(&db, window.since, &window.skip, None)?;
        let mut reply = counts(chats, &found, &window);
        reply["account"] = json!(window.account);
        reply["enabled"] = json!(window.enabled);
        reply["due"] = json!(
            window.enabled
                && window.reviewing.is_none()
                && window.snoozed_until <= now
                && due(chats, found.total)
        );
        Ok(reply)
    })
    .await?
}

/// The summary for a review. With `thread`, the chat that is about to receive
/// it is remembered: it does not count, and finishing it ends this batch.
pub async fn summary(app: &App, a: &Value) -> Result<Value> {
    summary_at(app, a, now()).await
}

async fn summary_at(app: &App, a: &Value, now: i64) -> Result<Value> {
    let thread = match a["thread"].as_str() {
        Some(id) => Some(uuid::Uuid::parse_str(id)?.to_string()),
        None => None,
    };
    let mut window = {
        let _state = STATE.lock();
        let mut state = load(app);
        let mut window = window(app, &mut state, now)?;
        check_account(a, &window.account)?;
        if let Some(thread) = &thread
            && window.reviewing.is_none()
        {
            let mut reviews: Vec<Value> = state["reviews"].as_array().cloned().unwrap_or_default();
            reviews.retain(|id| id != thread.as_str());
            reviews.push(json!(thread));
            let extra = reviews.len().saturating_sub(REVIEWS);
            reviews.drain(..extra);
            state["reviews"] = json!(reviews);
            state["accounts"][&window.account]["pending"] = json!({"thread":thread,"at":now});
            keep(app, &state);
            window.skip.chats.insert(thread.clone());
        }
        window
    };
    // A review that is already running is opened instead of starting another.
    if let Some(running) = &window.reviewing {
        return Ok(json!({"reviewing":running}));
    }
    let origins = rewind::origins(app);
    let path = app.root.join("history.sqlite3");
    tokio::task::spawn_blocking(move || {
        let mut shapes = shape::Shapes::new(shape::installed());
        let db = reader(&path)?;
        window.skip_other_accounts(&db)?;
        let chats = finished(&db, window.since, &window.skip, &origins)?;
        let found = history(&db, window.since, &window.skip, Some(&mut shapes))?;
        let mut reply = counts(chats, &found, &window);
        reply["summary"] = json!(describe(&db, &path, chats, &found, &window, now)?);
        Ok(reply)
    })
    .await?
}

/// A name on one line that cannot close or open a tag around the summary.
fn one_line(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.replace('<', "‹").replace('>', "›");
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

fn tokens(bytes: u64) -> String {
    match bytes.div_ceil(4) {
        n if n < 1_000 => n.to_string(),
        n if n < 1_000_000 => format!("{}k", (n + 500) / 1_000),
        n => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn day(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d")
        .to_string()
}

struct Chat {
    title: String,
    updated: i64,
    project: Option<(String, String)>,
}

fn chat(db: &Connection, id: &str) -> Result<Option<Chat>> {
    Ok(db
        .query_row(
            "SELECT t.title,t.updated,p.name,p.path FROM threads t LEFT JOIN projects p ON p.id=t.project
             WHERE t.id=?",
            [id],
            |row| {
                let name: Option<String> = row.get(2)?;
                let path: Option<String> = row.get(3)?;
                Ok(Chat {
                    title: row.get(0)?,
                    updated: row.get(1)?,
                    project: name.zip(path),
                })
            },
        )
        .optional()?)
}

#[derive(Default)]
struct Pattern<'a> {
    sum: Sum,
    /// Output of each chat that ran it.
    chats: BTreeMap<&'a str, u64>,
}

/// The chats the summary lists, numbered. Nothing else may be cited.
#[derive(Default)]
struct Named<'a>(Vec<&'a str>);

impl<'a> Named<'a> {
    fn number(&mut self, chat: &'a str) -> Option<usize> {
        if let Some(at) = self.0.iter().position(|known| *known == chat) {
            return Some(at + 1);
        }
        (self.0.len() < LISTED).then(|| {
            self.0.push(chat);
            self.0.len()
        })
    }
}

fn largest<T>(map: impl IntoIterator<Item = T>, size: impl Fn(&T) -> u64, keep: usize) -> Vec<T> {
    let mut all: Vec<T> = map.into_iter().collect();
    all.sort_by_key(|item| std::cmp::Reverse(size(item)));
    all.truncate(keep);
    all
}

fn describe(
    db: &Connection,
    path: &Path,
    finished: usize,
    found: &History,
    window: &Window,
    now: i64,
) -> Result<String> {
    let mut chats = HashMap::new();
    for id in found.chats.keys() {
        if let Some(info) = chat(db, id)? {
            chats.insert(id.as_str(), info);
        }
    }
    let mut projects = BTreeMap::<Option<&(String, String)>, Sum>::new();
    for (id, sum) in &found.chats {
        let project = chats.get(id.as_str()).and_then(|c| c.project.as_ref());
        let total = projects.entry(project).or_default();
        total.calls += sum.calls;
        total.bytes += sum.bytes;
    }
    let mut patterns = BTreeMap::<&str, Pattern>::new();
    for command in &found.commands {
        let pattern = patterns.entry(&command.shape).or_default();
        pattern.sum.add(command.bytes);
        *pattern.chats.entry(&command.chat).or_default() += command.bytes;
    }

    let mut named = Named::default();
    let mut lines = vec![format!(
        "Window: {} {} to {}. Finished chats: {finished}. Bash and Code Mode calls: {}, about {} tokens of output{}.",
        if window.reviewed {
            "since the last review,"
        } else {
            "the last 30 days,"
        },
        day(window.since),
        day(now),
        found.total.calls,
        tokens(found.total.bytes),
        if found.partial {
            " (only the newest part was read)"
        } else {
            ""
        },
    )];
    lines.push("\nOutput by project:".into());
    for (project, sum) in largest(projects, |p| p.1.bytes, 5) {
        let place = project.map_or_else(
            || "chats without a project".into(),
            |(name, path)| format!("{} at {}", one_line(name, 60), one_line(path, 160)),
        );
        lines.push(format!(
            "- {place}: {} commands, ~{}",
            sum.calls,
            tokens(sum.bytes)
        ));
    }
    lines.push("\nOutput by tool:".into());
    for (name, sum) in largest(&found.tools, |t| t.1.bytes, 6) {
        let name = if name == "workspace" {
            "workspace (commands and files)"
        } else {
            name
        };
        lines.push(format!(
            "- {name}: {} calls, ~{}",
            sum.calls,
            tokens(sum.bytes)
        ));
    }
    lines.push("\nLargest single results:".into());
    let noisy = found.commands.iter().filter(|c| c.bytes >= NOISY);
    for command in largest(noisy, |c| c.bytes, 6) {
        let chat = named
            .number(&command.chat)
            .map_or_else(String::new, |number| format!(" (#{number})"));
        lines.push(format!(
            "- ~{}: `{}`{chat}",
            tokens(command.bytes),
            command.shape,
        ));
    }
    lines.push(
        "\nRepeated command shapes, by total output. Arguments are removed, and …1, …2 stand for programs not installed here:"
            .into(),
    );
    let repeated = patterns
        .into_iter()
        .filter(|(shape, p)| p.sum.calls >= 3 && !shape::anonymous(shape));
    for (shape, pattern) in largest(repeated, |p| p.1.sum.bytes, 12) {
        let ran = largest(pattern.chats.iter(), |c| *c.1, 3);
        let ran: Vec<_> = ran
            .iter()
            .filter_map(|(id, _)| named.number(id))
            .map(|number| format!("#{number}"))
            .collect();
        lines.push(format!(
            "- {}× in {} chats, ~{}: `{shape}`{}",
            pattern.sum.calls,
            pattern.chats.len(),
            tokens(pattern.sum.bytes),
            if ran.is_empty() {
                String::new()
            } else {
                format!(" ({})", ran.join(" "))
            },
        ));
    }
    for (id, _) in largest(&found.chats, |c| c.1.bytes, 5) {
        named.number(id);
    }

    // A heading with nothing under it says less than no heading.
    let mut kept = vec![];
    for (at, line) in lines.iter().enumerate() {
        let empty = line.starts_with('\n') && lines.get(at + 1).is_none_or(|l| l.starts_with('\n'));
        if !empty {
            kept.push(line);
        }
    }

    // The chat list and the way to read it must survive the size limit.
    let mut tail = String::from(if named.0.is_empty() {
        "\nNo commands were counted in this window.\n"
    } else {
        "\nChats:\n"
    });
    for (at, id) in named.0.iter().enumerate() {
        let Some(info) = chats.get(id) else { continue };
        let project = info.project.as_ref().map_or(String::new(), |(name, _)| {
            format!(", {}", one_line(name, 40))
        });
        let _ = writeln!(
            tail,
            "#{} {id} {} \"{}\"{project}",
            at + 1,
            day(info.updated),
            one_line(&info.title, 70),
        );
    }
    let _ = write!(
        tail,
        "\nTo read one chat's commands and results, only for reading:\n\
         sqlite3 -readonly '{}' \"SELECT e.kind,substr(e.text,1,200),substr(json_extract(e.data,'$.command'),1,500),substr(json_extract(e.data,'$.output'),1,1000) FROM events e JOIN runs r ON r.id=e.run WHERE r.thread='CHAT_ID' ORDER BY e.id LIMIT 100\"\n(100 events at a time; add OFFSET 100 for more)",
        path.display().to_string().replace('\'', "'\\''"),
    );

    let mut out = String::new();
    let room = SUMMARY.saturating_sub(tail.chars().count());
    let mut used = 0;
    for line in kept {
        used += line.chars().count() + 1;
        if used > room {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&tail);
    Ok(out)
}

#[cfg(test)]
mod tests;
