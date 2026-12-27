//! The owner's commands around tools and at the end of a task. They come from
//! `~/.helix/hooks.json` only, and nothing runs without that file.
use crate::*;
use serde::Deserialize;
use std::{fs, io::ErrorKind, os::unix::fs::MetadataExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

const OUTPUT: usize = 16 * 1024;
const TIMEOUT: u64 = 30;
const UNKNOWN: &str = "Helix stopped before it ended. Its outcome is unknown.";

/// One row per command that started. The ID comes from the event, so a restart
/// never runs the same one again. `note` is what `after_tool` adds to a result.
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS hook_runs(
           id TEXT PRIMARY KEY, run TEXT NOT NULL REFERENCES runs ON DELETE CASCADE, operation TEXT, event TEXT NOT NULL,
           status TEXT NOT NULL, started INTEGER NOT NULL, note TEXT);
         CREATE INDEX IF NOT EXISTS hook_notes ON hook_runs(operation) WHERE note IS NOT NULL;",
    )?;
    for row in rows(
        db,
        "SELECT json_array(id,run,event) FROM hook_runs WHERE status='running'",
        [],
    )? {
        report(db, s(&row[1]), s(&row[2]), UNKNOWN)?;
    }
    db.execute(
        "UPDATE hook_runs SET status='unknown' WHERE status='running'",
        [],
    )?;
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Hooks {
    before_tool: Vec<Hook>,
    after_tool: Vec<Hook>,
    run_finished: Vec<Hook>,
    needs_you: Vec<Hook>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    command: String,
    /// Names of tools. All of them if left out.
    tools: Option<Vec<String>>,
    /// Seconds
    timeout: Option<u64>,
}

fn load(home: &Path) -> Result<Option<Hooks>> {
    static CACHE: config::Cached<Option<Hooks>> = config::Cached::new();
    CACHE.read(home.join("hooks.json"), || read_hooks(home))
}

fn read_hooks(home: &Path) -> Result<Option<Hooks>> {
    let bytes = match fs::read(home.join("hooks.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Cannot read hooks.json"),
    };
    let hooks: Hooks = serde_json::from_slice(&bytes).context("Invalid hooks.json")?;
    for hook in [
        &hooks.before_tool,
        &hooks.after_tool,
        &hooks.run_finished,
        &hooks.needs_you,
    ]
    .into_iter()
    .flatten()
    {
        ensure!(
            hook.timeout.is_none_or(|time| (1..=600).contains(&time)),
            "Invalid hooks.json: use a timeout from 1 to 600 seconds"
        );
    }
    ensure!(
        hooks
            .run_finished
            .iter()
            .chain(&hooks.needs_you)
            .all(|hook| hook.tools.is_none()),
        "Invalid hooks.json: only before_tool and after_tool can name tools"
    );
    Ok(Some(hooks))
}

/// The hooks for a tool call. A broken file is shown once per task.
fn matching(app: &Service, r: &Run, name: &str, after: bool) -> Result<Vec<Hook>> {
    let hooks = match load(&app.home) {
        Ok(None) => return Ok(vec![]),
        Ok(Some(hooks)) => hooks,
        Err(error) => {
            return app.transaction(|db| {
                let text = format!("Hooks are off. {error:#}");
                event_once(
                    db,
                    &r.id,
                    "activity",
                    &text,
                    details(),
                    Some("hooks:invalid"),
                )?;
                Ok(vec![])
            });
        }
    };
    let list = if after {
        hooks.after_tool
    } else {
        hooks.before_tool
    };
    let list: Vec<_> = list
        .into_iter()
        .filter(|hook| {
            hook.tools
                .as_ref()
                .is_none_or(|tools| tools.iter().any(|t| t == name))
        })
        .collect();
    Ok(list)
}

fn details() -> Value {
    json!({"tool":"hook","status":"failed"})
}

fn report(db: &Connection, run: &str, event_name: &str, text: &str) -> Result<()> {
    event(
        db,
        run,
        "activity",
        &format!("Hook {event_name} failed. {text}"),
        details(),
    )
}

/// False if this one has started before.
fn start(
    db: &Connection,
    id: &str,
    run: &str,
    operation: Option<&str>,
    event: &str,
) -> Result<bool> {
    Ok(db.execute(
        "INSERT OR IGNORE INTO hook_runs(id,run,operation,event,status,started)
         VALUES(?,?,?,?,'running',?)",
        params![id, run, operation, event, now()],
    )? > 0)
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Ends the command with everything it started, also when the caller goes away.
struct Group(tokio::process::Child);
impl Drop for Group {
    fn drop(&mut self) {
        // Child::id becomes None as soon as wait reaps the process, even
        // if this future is dropped while draining the remaining pipe data.
        if let Some(pid) = self.0.id() {
            // SAFETY: user_command put this unreaped child in its own group.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

async fn read(mut stream: impl AsyncRead + Unpin, kept: &mut Vec<u8>) {
    let mut buffer = [0; 8192];
    while let Ok(count @ 1..) = stream.read(&mut buffer).await {
        let room = OUTPUT.saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..count.min(room)]);
    }
}

async fn execute(
    hook: &Hook,
    cwd: &Path,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<Output> {
    let limit = hook.timeout.unwrap_or(TIMEOUT);
    let time = tokio::time::sleep(Duration::from_secs(limit));
    tokio::pin!(time);
    // The same environment as Bash. The first one waits for the login shell.
    let mut command = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("Cancelled"),
        _ = &mut time => bail!("It took longer than {limit} seconds."),
        command = helix_worker::user_command(cwd, Path::new("/bin/sh")) => command?,
    };
    let child = command
        .args(["-c", &hook.command])
        .spawn()
        .context("It could not start")?;
    let mut group = Group(child);
    let child = &mut group.0;
    let mut stdin = child.stdin.take().context("Missing input")?;
    let out = child.stdout.take().context("Missing hook output pipe")?;
    let err = child.stderr.take().context("Missing hook error pipe")?;
    let input = input.to_string();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let status = {
        // A command need not read its input.
        let write = async {
            let _ = stdin.write_all(input.as_bytes()).await;
            drop(stdin);
        };
        let streams = async { tokio::join!(write, read(out, &mut stdout), read(err, &mut stderr)) };
        tokio::pin!(streams);
        let mut open = true;
        let status = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => bail!("Cancelled"),
                _ = &mut time => bail!("It took longer than {limit} seconds."),
                _ = &mut streams, if open => open = false,
                status = child.wait() => break status?,
            }
        };
        // Something it left in the background can hold the streams open.
        if open {
            let _ = tokio::time::timeout(Duration::from_millis(200), &mut streams).await;
        }
        status
    };
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).trim().to_owned();
    Ok(Output {
        code: status.code(),
        stdout: text(stdout),
        stderr: text(stderr),
    })
}

/// Runs one hook that has a row and stores how it ended.
async fn run(
    app: &Service,
    (id, run, event): (&str, &str, &str),
    hook: &Hook,
    cwd: &Path,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<Output> {
    let result = execute(hook, cwd, input, cancel).await;
    let problem = match &result {
        Ok(output) if output.code == Some(0) => None,
        Ok(output) if output.code == Some(2) && event == "before_tool" => None,
        Ok(output) => Some(format!(
            "{} {}",
            match output.code {
                Some(code) => format!("Exit status {code}."),
                None => "A signal ended it.".into(),
            },
            clip(&output.stderr, 1024)
        )),
        Err(_) if app.shutdown.is_cancelled() => Some(UNKNOWN.into()),
        Err(_) if cancel.is_cancelled() => None,
        Err(error) => Some(error.to_string()),
    };
    let status = match (&result, &problem) {
        (Err(_), None) => "cancelled",
        (Err(_), _) if app.shutdown.is_cancelled() => "unknown",
        (_, Some(_)) => "failed",
        _ => "done",
    };
    app.transaction(|db| {
        let note = result
            .as_ref()
            .ok()
            .filter(|_| event == "after_tool" && status == "done")
            .map(|output| output.stdout.as_str())
            .filter(|text| !text.is_empty());
        db.execute(
            "UPDATE hook_runs SET status=?,note=? WHERE id=?",
            params![status, note, id],
        )?;
        if let Some(text) = problem {
            report(db, run, event, text.trim())?;
        }
        Ok(())
    })?;
    result
}

fn context(r: &Run, event: &str) -> Value {
    json!({"event":event,"run":r.id,"parent":r.parent,"thread":r.thread,"cwd":r.cwd})
}

/// Fails if a hook blocks the call, with the reason for Astra. The caller has
/// stored that the call started, so recovery never repeats it.
pub async fn before(
    app: &App,
    r: &Run,
    id: &str,
    name: &str,
    args: &Value,
    cancel: &CancellationToken,
) -> Result<()> {
    let hooks = matching(app, r, name, false)?;
    if hooks.is_empty() {
        return Ok(());
    }
    let mut input = context(r, "before_tool");
    input["operation"] = json!(id);
    input["tool"] = json!(name);
    input["args"] = args.clone();
    for (index, hook) in hooks.iter().enumerate() {
        let key = format!("before_tool:{id}:{index}");
        app.transaction(|db| start(db, &key, &r.id, Some(id), "before_tool"))?;
        let result = run(
            app,
            (&key, &r.id, "before_tool"),
            hook,
            &r.cwd,
            &input,
            cancel,
        )
        .await;
        ensure!(!cancel.is_cancelled(), "Cancelled");
        if let Ok(output) = result
            && output.code == Some(2)
        {
            bail!(
                "A hook of the owner blocked this call and it did not run. {}",
                clip(&output.stderr, 1900)
            );
        }
    }
    // The owner may have changed the task or the mode in the meantime.
    r.check(&app.db.lock())
        .context("The task was paused or changed during a hook. This call did not run.")
}

/// Hooks to run once the outcome of a call is stored, with their IDs.
pub type After = Vec<(String, Hook)>;

pub fn select_after(app: &Service, r: &Run, id: &str, name: &str) -> Result<After> {
    Ok(matching(app, r, name, true)?
        .into_iter()
        .enumerate()
        .map(|(index, hook)| (format!("after_tool:{id}:{index}"), hook))
        .collect())
}

/// Belongs in the transaction that stores the outcome.
pub fn queue_after(db: &Connection, r: &Run, id: &str, hooks: &After) -> Result<()> {
    for (key, _) in hooks {
        start(db, key, &r.id, Some(id), "after_tool")?;
    }
    Ok(())
}

pub async fn after(
    app: &App,
    r: &Run,
    id: &str,
    (name, args, result): (&str, &Value, &Value),
    hooks: &After,
    cancel: &CancellationToken,
) {
    if hooks.is_empty() {
        return;
    }
    let mut input = context(r, "after_tool");
    input["operation"] = json!(id);
    input["tool"] = json!(name);
    input["args"] = args.clone();
    input["result"] = result.clone();
    if let Some(fields) = input["result"].as_object_mut() {
        fields.remove("image_base64");
        fields.remove("frames");
    }
    for (key, hook) in hooks {
        // A failure is in the timeline and changes nothing for the call.
        let _ = run(
            app,
            (key, &r.id, "after_tool"),
            hook,
            &r.cwd,
            &input,
            cancel,
        )
        .await;
    }
}

/// What the hooks add to a result, in their order.
pub fn note(db: &Connection, operation: &str) -> Result<Option<String>> {
    let notes = db
        .prepare_cached(
            "SELECT note FROM hook_runs WHERE operation=? AND note IS NOT NULL ORDER BY rowid",
        )?
        .query_map([operation], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((!notes.is_empty()).then(|| notes.join("\n")))
}

/// Runs the hooks for finished tasks and open requests, with or without a
/// window. It looks at what the database says now, so a restart loses nothing
/// that ended within the last hour.
pub async fn monitor(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    let mut seen = None;
    while !app.shutdown.is_cancelled() {
        // Subscribe before scanning so a commit during dispatch wakes us too.
        let moved = app.moved.notified();
        match scan(&app, &mut seen).await {
            Ok(()) => tokio::select! {
                _ = app.shutdown.cancelled() => return,
                _ = moved => {}
            },
            Err(error) => {
                // Retry a failed scan even if there is no further activity.
                eprintln!("Unable to run hooks: {error:#}");
                tokio::select! {
                    _ = app.shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        }
    }
}

async fn scan(app: &App, seen: &mut Option<i64>) -> Result<()> {
    // The snapshot's questions version tracks both runs and questions.
    // Stream writes and hook receipts need no file or history scan.
    let version = app
        .db
        .lock()
        .prepare_cached("SELECT version FROM dirty WHERE name='questions'")?
        .query_row([], |row| row.get(0))?;
    if *seen != Some(version) {
        lifecycle(app).await?;
        *seen = Some(version);
    }
    Ok(())
}

async fn lifecycle(app: &App) -> Result<()> {
    let Ok(Some(hooks)) = load(&app.home) else {
        return Ok(());
    };
    if hooks.run_finished.is_empty() && hooks.needs_you.is_empty() {
        return Ok(());
    }
    // Setting up a hook must not report what happened before.
    let file = fs::metadata(app.home.join("hooks.json"))?;
    let since = file.mtime().max(file.ctime()).max(now() - 3600);
    // An update waits for hooks that have started.
    let _activity = app.updates.activity()?;
    let found = {
        let db = app.db.lock();
        // The questions come first, or SQLite reads every event.
        rows(
            &db,
            "SELECT json_array('run_finished',id||':'||ended,id,json_object('status',status,'error',error))
               FROM runs WHERE parent IS NULL AND status IN ('completed','failed','cancelled') AND ended>=?1
             UNION ALL
             SELECT json_array('needs_you',q.id,q.run,json_object('question',q.id,'title',e.text))
               FROM questions q CROSS JOIN runs r ON r.id=q.run
               CROSS JOIN events e ON e.run=q.run AND e.kind='ask' AND json_extract(e.data,'$.question')=q.id
               WHERE q.status='open' AND r.parent IS NULL AND e.at>=?1",
            [since],
        )?
    };
    for item in found {
        let event = s(&item[0]);
        let list = if event == "run_finished" {
            &hooks.run_finished
        } else {
            &hooks.needs_you
        };
        for (index, hook) in list.iter().enumerate() {
            let key = format!("{event}:{}:{index}", s(&item[1]));
            let r = Run::get(&app.db.lock(), s(&item[2]))?;
            if !app.transaction(|db| start(db, &key, &r.id, None, event))? {
                continue;
            }
            let mut input = context(&r, event);
            for (name, value) in item[3].as_object().into_iter().flatten() {
                input[name] = value.clone();
            }
            // One slow command must not hold back the others.
            let (app, hook, event) = (app.clone(), hook.clone(), event.to_owned());
            let (taken, wait) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let _activity = app.updates.activity();
                let _ = taken.send(());
                let cancel = app.shutdown.child_token();
                let cwd = if r.cwd.is_dir() {
                    r.cwd.clone()
                } else {
                    app.home.clone()
                };
                let _ = run(&app, (&key, &r.id, &event), &hook, &cwd, &input, &cancel).await;
            });
            let _ = wait.await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(app: &Service, run: &str) -> Result<Vec<String>> {
        Ok(rows(
            &app.db.lock(),
            "SELECT json_quote(text) FROM events WHERE run=? AND kind='activity' ORDER BY id",
            [run],
        )?
        .iter()
        .map(|text| s(text).to_owned())
        .collect())
    }

    fn statuses(app: &Service) -> Result<Vec<Value>> {
        rows(
            &app.db.lock(),
            "SELECT json_array(event,status) FROM hook_runs ORDER BY rowid",
            [],
        )
    }

    #[tokio::test]
    async fn restarting_never_replays_an_interrupted_hook() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let db = app.db.lock();
        assert!(start(
            &db,
            "before_tool:a:0",
            &r.id,
            Some("a"),
            "before_tool"
        )?);
        init(&db)?;
        assert!(!start(
            &db,
            "before_tool:a:0",
            &r.id,
            Some("a"),
            "before_tool"
        )?);
        drop(db);
        assert_eq!(statuses(&app)?, [json!(["before_tool", "unknown"])]);
        assert!(
            texts(&app, &r.id)?
                .iter()
                .any(|t| t.contains("outcome is unknown"))
        );
        Ok(())
    }
}
