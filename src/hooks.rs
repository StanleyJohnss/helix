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
                if !protected_mode(db)? {
                    let text = format!("Hooks are off. {error:#}");
                    event_once(
                        db,
                        &r.id,
                        "activity",
                        &text,
                        details(),
                        Some("hooks:invalid"),
                    )?;
                }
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
    if list.is_empty() || protected_mode(&app.db.lock())? {
        return Ok(vec![]);
    }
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
struct Group(Option<i32>);
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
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
    let mut child = command
        .args(["-c", &hook.command])
        .spawn()
        .context("It could not start")?;
    let mut group = Group(child.id().map(|id| id as i32));
    let mut stdin = child.stdin.take().context("Missing input")?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let input = input.to_string();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let status = {
        // A command need not read its input.
        let write = async {
            let _ = stdin.write_all(input.as_bytes()).await;
            drop(stdin);
        };
        let streams = async {
            tokio::join!(
                write,
                read(out.expect("piped"), &mut stdout),
                read(err.expect("piped"), &mut stderr)
            )
        };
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
    group.0 = None;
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
    // Protected Mode stops what is registered here.
    let cancel = &cancel.child_token();
    app.unconfined.lock().insert(id.to_owned(), cancel.clone());
    if protected_mode(&app.db.lock())? {
        cancel.cancel();
    }
    let result = execute(hook, cwd, input, cancel).await;
    app.unconfined.lock().remove(id);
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
    let mut seen = -1;
    loop {
        // Register before checking the cursor. Coalesce bursts and retry
        // failures as before, without a recurring timer on an idle service.
        let moved = app.moved.notified();
        tokio::pin!(moved);
        moved.as_mut().enable();
        if app.cursor.load(Ordering::Acquire) == seen {
            tokio::select! {
                _ = app.shutdown.cancelled() => return,
                _ = &mut moved => {}
            }
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        let cursor = app.cursor.load(Ordering::Acquire);
        match lifecycle(&app).await {
            Ok(()) => seen = cursor,
            Err(error) => eprintln!("Unable to run hooks: {error:#}"),
        }
    }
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
    let (protected, found) = {
        let db = app.db.lock();
        // The questions come first, or SQLite reads every event.
        let found = rows(
            &db,
            "SELECT json_array('run_finished',id||':'||ended,id,json_object('status',status,'error',error))
               FROM runs WHERE parent IS NULL AND status IN ('completed','failed','cancelled') AND ended>=?1
             UNION ALL
             SELECT json_array('needs_you',q.id,q.run,json_object('question',q.id,'title',e.text))
               FROM questions q CROSS JOIN runs r ON r.id=q.run
               CROSS JOIN events e ON e.run=q.run AND e.kind='ask' AND json_extract(e.data,'$.question')=q.id
               WHERE q.status='open' AND r.parent IS NULL AND e.at>=?1",
            [since],
        )?;
        (protected_mode(&db)?, found)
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
            let first = app.transaction(|db| {
                let first = start(db, &key, &r.id, None, event)?;
                if first && protected {
                    // It must not run later, when the mode is off again.
                    db.execute("UPDATE hook_runs SET status='skipped' WHERE id=?", [&key])?;
                }
                Ok(first)
            })?;
            if !first || protected {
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

    fn set(app: &Service, hooks: Value) -> Result<()> {
        fs::write(app.home.join("hooks.json"), hooks.to_string())?;
        Ok(())
    }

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

    /// Plays a script in a new chat and returns its run and next input.
    async fn play(app: &App, script: Value) -> Result<(Run, String)> {
        let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
        let args = json!({"thread":uuid(),"text":format!("fixture:{script}")});
        let started = commands::handle(app, "chat.start", &args, &uuid()).await?;
        let run = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let run = Run::get(&app.db.lock(), s(&started["run"]))?;
                if !matches!(run.status.as_str(), "ready" | "running" | "waiting") {
                    return Ok::<_, anyhow::Error>(run);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        dispatch.abort();
        let mut input = r_input(app, &run)?;
        // The script itself is in the first message.
        input.remove(0);
        Ok((run, json!(input).to_string()))
    }

    fn r_input(app: &Service, run: &Run) -> Result<Vec<Value>> {
        run.history(&app.db.lock(), &app.root).input()
    }

    async fn service() -> Result<(tempfile::TempDir, App)> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        Ok((tmp, app))
    }

    fn bash(command: &str) -> Value {
        json!({"name":"workspace","args":{"op":"bash","command":command}})
    }

    #[tokio::test]
    async fn hooks_block_a_call_or_add_to_its_result() -> Result<()> {
        let (tmp, app) = service().await?;
        let log = tmp.path().join("log");
        let guard = format!(
            "input=$(cat); case $input in *'\"touch forbidden\"'*) echo 'Not on Friday' >&2; exit 2;; esac; printf '%s\\n' \"$input\" >> '{}'",
            log.display()
        );
        set(
            &app,
            json!({
                "before_tool":[{"command":guard,"tools":["workspace"]},{"command":"echo odd >&2; exit 3"}],
                "after_tool":[{"command":"grep -q first && echo Formatted","tools":["workspace"]}]
            }),
        )?;
        let script = json!([
            [bash("echo first")],
            [bash("touch forbidden")],
            [{"name":"workspace","args":{"op":"code","script":"print('nested ' + tool('workspace', {op:'bash',command:'echo first'}).hook)\ntry { bash('touch forbidden') } catch (e) { print('refused ' + e) }"}}],
            ["Done."]
        ]);
        let (run, input) = play(&app, script).await?;
        assert_eq!(run.status, "completed");
        assert!(!run.cwd.join("forbidden").exists());
        assert!(input.contains(r#"\"hook\":\"Formatted\""#), "{input}");
        assert!(
            input.contains("blocked this call") && input.contains("Not on Friday"),
            "{input}"
        );
        assert!(
            input.contains("nested Formatted") && input.contains("refused Error: A hook"),
            "{input}"
        );
        let seen: Vec<Value> = fs::read_to_string(&log)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        // The first call, Code Mode, and the call inside it
        assert_eq!(seen.len(), 3);
        assert_eq!(
            (s(&seen[0]["event"]), s(&seen[0]["tool"])),
            ("before_tool", "workspace")
        );
        assert_eq!(seen[0]["args"]["command"], "echo first");
        // An ordinary failure is shown and changes nothing.
        let shown = texts(&app, &run.id)?;
        assert!(
            shown
                .iter()
                .any(|t| t.starts_with("Hook before_tool failed. Exit status 3. odd"))
        );
        Ok(())
    }

    #[tokio::test]
    async fn nothing_runs_without_the_file_or_in_protected_mode() -> Result<()> {
        let (_tmp, app) = service().await?;
        let script = json!([[bash("echo first")], ["Done."]]);
        play(&app, script.clone()).await?;
        assert!(statuses(&app)?.is_empty());
        set(
            &app,
            json!({"before_tool":[{"command":"exit 2"}],"run_finished":[{"command":"true"}]}),
        )?;
        let (_tmp, _, r) = crate::tests::setup().await?;
        app.db
            .lock()
            .execute("UPDATE service_settings SET protected=1", [])?;
        assert!(matching(&app, &r, "workspace", false)?.is_empty());
        play(&app, script.clone()).await?;
        lifecycle(&app).await?;
        let skipped = statuses(&app)?;
        assert!(skipped.contains(&json!(["run_finished", "skipped"])));
        assert!(skipped.iter().all(|row| row[1] == "skipped"));

        // A broken file never stops work.
        app.db
            .lock()
            .execute("UPDATE service_settings SET protected=0", [])?;
        lifecycle(&app).await?;
        assert_eq!(statuses(&app)?, skipped);
        set(
            &app,
            json!({"before_tool":[{"command":"exit 2","when":"always"}]}),
        )?;
        let (run, _) = play(&app, script).await?;
        assert_eq!(run.status, "completed");
        let shown = texts(&app, &run.id)?;
        assert_eq!(
            shown
                .iter()
                .filter(|t| t.starts_with("Hooks are off. Invalid hooks.json"))
                .count(),
            1
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_hook_ends_with_its_limit_the_task_or_the_service() -> Result<()> {
        let (tmp, app, r) = crate::tests::setup().await?;
        let mark = tmp.path().join("late");
        let slow = format!("(sleep 2; touch '{}') & wait", mark.display());
        let hook = |command: &str, timeout| Hook {
            command: command.into(),
            tools: None,
            timeout: Some(timeout),
        };
        let never = CancellationToken::new();
        let input = json!({"large":"x".repeat(200_000)});
        let error = execute(&hook(&slow, 1), &r.cwd, &input, &never)
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("longer than 1 seconds"));
        let stop = CancellationToken::new();
        let slow = hook(&slow, 60);
        let (result, ()) = tokio::join!(execute(&slow, &r.cwd, &input, &stop), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            stop.cancel();
        });
        assert!(result.is_err());
        // The mode stops a hook that already runs, and it stays off.
        let (result, set) = tokio::join!(
            run(
                &app,
                ("x", &r.id, "after_tool"),
                &slow,
                &r.cwd,
                &input,
                &never
            ),
            async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                commands::handle(&app, "protected.set", &json!({"enabled":true}), &uuid()).await
            }
        );
        set?;
        assert!(result.is_err() && !never.is_cancelled());
        assert!(
            run(
                &app,
                ("y", &r.id, "after_tool"),
                &hook("true", 9),
                &r.cwd,
                &input,
                &never
            )
            .await
            .is_err()
        );
        // Unread input, endless output and a process left behind
        let noisy = "sleep 5 & head -c 3000000 /dev/zero | tr '\\0' x; echo end >&2";
        let started = std::time::Instant::now();
        let output = execute(&hook(noisy, 30), &r.cwd, &input, &never).await?;
        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(
            (output.stdout.len(), output.stderr.as_str()),
            (OUTPUT, "end")
        );
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!mark.exists(), "The processes of a stopped hook must end");

        // A restart in the middle neither repeats nor forgets it.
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

    #[tokio::test]
    async fn a_subagent_question_does_not_run_the_owners_notification_hook() -> Result<()> {
        let (_tmp, app, lead) = crate::tests::setup().await?;
        set(&app, json!({"needs_you":[{"command":"true"}]}))?;
        let child = uuid();
        tools::execute(
            &app,
            &lead,
            &child,
            "agent",
            json!({"task":"Read the sample."}),
            &CancellationToken::new(),
        )
        .await?;
        app.transaction(|db| {
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&child])?;
            let agent = Run::get(db, &child)?;
            store::ask(db, &agent, &json!([{"id":"scope","title":"Which period?"}]))?;
            Ok(())
        })?;
        lifecycle(&app).await?;
        assert!(statuses(&app)?.is_empty());
        assert_eq!(
            chats::result(&app.db.lock(), &lead.thread)?["questions"],
            json!(["Which period?"])
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_service_reports_finished_tasks_and_requests_once() -> Result<()> {
        let (tmp, app, r) = crate::tests::setup().await?;
        let log = tmp.path().join("log");
        let append = format!("cat >> '{0}'; echo >> '{0}'", log.display());
        set(
            &app,
            json!({"run_finished":[{"command":append}],"needs_you":[{"command":append}]}),
        )?;
        let items = json!([{"id":"a","title":"Which one?"}]);
        app.transaction(|db| {
            store::ask(db, &r, &items)?;
            Ok(())
        })?;
        let lines = async |count: usize| {
            for _ in 0..200 {
                lifecycle(&app).await?;
                let text = fs::read_to_string(&log).unwrap_or_default();
                if text.lines().count() >= count {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // A repeated look must not add a line.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let text = fs::read_to_string(&log)?;
            Ok::<_, anyhow::Error>(
                text.lines()
                    .map(serde_json::from_str)
                    .collect::<Result<Vec<Value>, _>>()?,
            )
        };
        let seen = lines(1).await?;
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (s(&seen[0]["event"]), s(&seen[0]["title"])),
            ("needs_you", "Which one?")
        );
        app.transaction(|db| finish(db, &r.id, "failed", Some("No luck")))?;
        let seen = lines(2).await?;
        assert_eq!(seen.len(), 2);
        assert_eq!(
            (s(&seen[1]["event"]), s(&seen[1]["error"])),
            ("run_finished", "No luck")
        );
        Ok(())
    }
}
