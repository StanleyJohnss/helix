use crate::*;
use helix_calendar as calendar;

// Project IDs are UUIDs. This binding gives a task a stable workspace without
// creating an entry in Projects or changing the calendar's stored schema.
pub const TASK_FOLDER: &str = "task-folder";

// A catalog entry alone is not proof that this profile can finish a
// Persistent turn. Preserve existing schedules when editing other fields.
pub fn check_mode(app: &App, db: &Connection, op: &str, args: &Value) -> Result<()> {
    // A partial edit inherits the saved selection just as calendar::command
    // does, even when the foreground chat now uses another model.
    let saved = if op == "update" {
        calendar::command(db, "get", args.clone(), now())?
    } else {
        Value::Null
    };
    let mut selection = json!({});
    for key in ["account", "model", "mode", "effort"] {
        selection[key] = args.get(key).unwrap_or(&saved[key]).clone();
    }
    let (_, model) = commands::validate_accounts(app, &selection)?;
    if selection["mode"] != "persistent"
        || (saved["mode"] == "persistent" && saved["model"] == selection["model"])
    {
        return Ok(());
    }
    ensure!(
        model["capabilities"]["persistent"] == "Verified",
        "Complete a Persistent chat with this model and ChatGPT profile before scheduling one."
    );
    Ok(())
}

pub fn run_now(
    app: &App,
    db: &Connection,
    args: &Value,
    prepared: Option<&folders::Prepared>,
) -> Result<Value> {
    let id = required(args, "id")?;
    let run = calendar::run_now(db, args, now(), |db, task| {
        enqueue(app, db, task, prepared).map_err(|error| {
            let message = error.downcast_ref::<calendar::Blocked>().map_or(
                "Could not start this task. Check the folder and ChatGPT profile.",
                |blocked| blocked.0,
            );
            anyhow::anyhow!(message)
        })
    })?;
    let thread = find(db, "SELECT thread FROM runs WHERE id=?", [&run])?
        .context("Could not find the chat for this run.")?;
    Ok(json!({"id":id,"run":run,"thread":thread}))
}

pub fn retire(db: &Connection, cancel: &mut Vec<String>) -> Result<()> {
    retire_at(db, cancel, now())
}

fn retire_at(db: &Connection, cancel: &mut Vec<String>, at: i64) -> Result<()> {
    for row in rows(
        db,
        "SELECT json_array(id,status) FROM runs WHERE scheduled AND parent IS NULL
         AND status IN ('paused','running','waiting','ready')",
        [],
    )? {
        let id = s(&row[0]);
        if !calendar::assigned(db, id)?
            || (matches!(s(&row[1]), "waiting" | "paused") && !calendar::current(db, id, at)?)
        {
            event(
                db,
                id,
                "status",
                "This scheduled run was superseded.",
                json!({}),
            )?;
            commands::cancel_tree(db, id, cancel)?;
        }
    }
    Ok(())
}

// The provider request uses the Mac’s configured network route. A separate
// reachability check can falsely reject a working VPN or proxy.
pub(super) async fn tick_at(app: &App, at: i64) -> Result<()> {
    tick_with(app, at, |_| Ok(())).await
}

/// A trigger's new position, its arrivals and the run they start commit together.
pub(super) async fn tick_with(
    app: &App,
    at: i64,
    observe: impl Fn(&Connection) -> Result<()>,
) -> Result<()> {
    // Ask the calendar which projects actually need a launch. Roll back the
    // observation with the probe, then repeat it against the current revision.
    // A quiet tick completes immediately in the first transaction.
    let mut projects = std::collections::BTreeSet::new();
    let probe = tick(
        app,
        at,
        &observe,
        |_, task| {
            projects.insert(required(task, "project")?.to_owned());
            Ok(None)
        },
        false,
    );
    if projects.is_empty() {
        return probe;
    }
    if let Err(error) = probe
        && !error.is::<PrepareProjects>()
    {
        return Err(error);
    }
    // Multiple ticks can overlap. Take project leases in the same order.
    let mut ready = HashMap::new();
    for project in projects {
        if project != TASK_FOLDER {
            let prepared = folders::prepare(app, &project).await;
            ready.insert(project, prepared);
        }
    }
    tick(
        app,
        at,
        observe,
        |db, task| {
            let project = required(task, "project")?;
            let prepared = if project == TASK_FOLDER {
                None
            } else {
                match ready.get(project) {
                    Some(Ok(prepared)) => Some(prepared),
                    Some(Err(_)) => bail!(calendar::Blocked(
                        "Restore access to the original project folder."
                    )),
                    None => {
                        // Another schedule became due while copies were loading.
                        app.schedule.notify_one();
                        return Ok(None);
                    }
                }
            };
            enqueue(app, db, task, prepared)
        },
        true,
    )
}

#[derive(Debug)]
struct PrepareProjects;

impl std::fmt::Display for PrepareProjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Project folders need preparation")
    }
}
impl std::error::Error for PrepareProjects {}

fn tick(
    app: &App,
    at: i64,
    observe: impl FnOnce(&Connection) -> Result<()>,
    mut launch: impl FnMut(&Connection, &Value) -> Result<Option<String>>,
    prepared: bool,
) -> Result<()> {
    let mut cancel = vec![];
    let launched = app.transaction(|db| {
        observe(db)?;
        retire_at(db, &mut cancel, at)?;
        for row in rows(
            db,
            "SELECT json_array(id,wake_at) FROM runs WHERE status='waiting' AND wake_at<=?",
            [at],
        )? {
            let run = s(&row[0]);
            let due = row[1].as_i64().context("Missing timer deadline")?;
            notify(
                db,
                run,
                &format!("timer:{due}"),
                "timer",
                &json!({"deadline":due,"now":at,"late_by":at-due}),
            )?;
            event(
                db,
                run,
                "status",
                "Timer elapsed",
                json!({"phase":"timer","wake_at":due,"actual":at,"late_by":at-due}),
            )?;
            db.execute(
                "UPDATE runs SET status='ready',wake_at=NULL WHERE id=?",
                [run],
            )?;
        }
        let mut requested = false;
        let launched = calendar::reconcile(
            db,
            at,
            |db, id| {
                Ok(find(db, "SELECT status FROM runs WHERE id=?", [id])?
                    .unwrap_or_else(|| "cancelled".into()))
            },
            |db, task| {
                requested = true;
                launch(db, task)
            },
        )?;
        ensure!(!requested || prepared, PrepareProjects);
        Ok(launched)
    })?;
    for id in cancel {
        app.cancel_tasks(&id);
    }
    if !launched.is_empty() {
        app.changed();
    }
    app.dispatch.notify_one();
    Ok(())
}

fn enqueue(
    app: &App,
    db: &Connection,
    task: &Value,
    prepared: Option<&folders::Prepared>,
) -> Result<Option<String>> {
    if let Err(err) = commands::validate_accounts(app, task) {
        let reason = "Check this task’s ChatGPT profile, plan usage and model availability.";
        return Err(err.context(calendar::Blocked(reason)));
    }
    if task["arrived"]["type"] == "mail" && !triggers::connected(app, task["gmail"].as_str()) {
        bail!(calendar::Blocked(triggers::RECONNECT));
    }
    let project = required(task, "project")?;
    let mut args = task.clone();
    let title = required(task, "title")?;
    let thread = if project == TASK_FOLDER {
        args["project"] = Value::Null;
        chats::create(db, &Value::Null, title)?
    } else {
        commands::new_thread(db, project, title)?
    };
    args["thread"] = thread["id"].clone();
    args["text"] = task["prompt"].clone();
    let run = commands::send(
        app,
        db,
        &args,
        uploads::load(&args["files"]),
        true,
        prepared,
    )?;
    let id = required(&run, "run")?;
    let mut meta = json!({
        "schedule": task["id"], "revision": task["revision"], "first_due": task["first_due"],
        "latest_due": task["latest_due"], "actual": task["actual"], "late_by": task["late_by"],
        "count": task["count"], "zone": task["zone"], "manual": task["manual"]
    });
    if !task["arrived"].is_null() {
        meta["arrived"] = triggers::evidence(&task["arrived"]);
    }
    Run::get(db, id)?
        .history(db, &app.root)
        .signal("schedule", &meta)?;
    let label = if task["manual"] == true {
        "Started manually".to_owned()
    } else if !task["arrived"].is_null() {
        triggers::label(&task["arrived"])
    } else {
        format!(
            "Scheduled run · {} occurrence(s) · {}s late",
            task["count"], task["late_by"]
        )
    };
    event(db, id, "status", &label, meta)?;
    Ok(Some(id.to_owned()))
}

pub async fn refresh(app: &App) -> Result<Value> {
    let _guard = app.power_lock.lock().await;
    let plan = calendar::wake_plan(&app.db.lock(), now())?;
    app.power.hold(0);
    let status = match plan {
        Some(plan) => {
            if (0..=60).contains(&(plan.due - now())) {
                app.power.hold((plan.due - now() + 8).clamp(1, 70) as u32);
            }
            app.power.reconcile(&plan.id, plan.at).await
        }
        None => {
            if app.wake.lock()["status"] == "scheduled" {
                app.power.cancel().await
            } else {
                let observed = app.power.status().await;
                if observed["status"] == "scheduled" {
                    app.power.cancel().await
                } else {
                    observed
                }
            }
        }
    };
    let mut last = app.wake.lock();
    if *last != status {
        *last = status.clone();
        app.changed();
    }
    Ok(status)
}

fn delay(app: &App, at: i64) -> Result<Duration> {
    let db = app.db.lock();
    let scheduled = calendar::next_due(&db)?;
    let timer: Option<i64> = db.query_row(
        "SELECT min(wake_at) FROM runs WHERE status='waiting'",
        [],
        |r| r.get(0),
    )?;
    let prep = calendar::wake_plan(&db, at)?.map(|v| v.at);
    let due = scheduled
        .into_iter()
        .chain(timer)
        .chain(prep)
        .chain(availability::next_reset(app))
        .min()
        .unwrap_or(i64::MAX);
    Ok(Duration::from_secs(
        due.saturating_sub(at).clamp(1, 60) as u64
    ))
}

pub async fn run(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    let mut watch = app.power.subscribe();
    let mut last_plan = None;
    let mut last_sync = None;
    loop {
        if app.shutdown.is_cancelled() {
            break;
        }
        availability::refresh_if_due(&app);
        if let Err(e) = tick_at(&app, now()).await {
            app.wake.lock()["error"] = json!(e.to_string());
            app.changed();
        }
        let plan = calendar::wake_plan(&app.db.lock(), now()).ok().flatten();
        if last_sync.is_none_or(|t: i64| now().abs_diff(t) >= 300) || last_plan != plan {
            let _ = refresh(&app).await;
            last_sync = Some(now());
            last_plan = plan;
        }
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = app.schedule.notified() => {},
            changed = watch.changed() => {
                if changed.is_err() { break; }
                last_sync = None;
            }
            _ = tokio::time::sleep(delay(&app, now()).unwrap_or(Duration::from_secs(15))) => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(project: &Value) -> Value {
        json!({
            "project": project["id"], "account": "fixture", "title": "Briefing",
            "prompt": "Prepare a summary.", "date": "2026-12-21", "time": "09:00",
            "zone": "UTC", "repeat": "once"
        })
    }

    #[tokio::test]
    async fn manual_run_records_usage_once_and_deletion_keeps_its_chat_and_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = Service::open(root.clone(), true).await?;
        let mut request = schedule(&json!({"id":TASK_FOLDER}));
        request["date"] =
            json!((chrono::Utc::now().date_naive() + chrono::Days::new(1)).to_string());
        request["prompt"] = json!(r#"fixture:[["Briefing ready."]]"#);
        let task = commands::handle(&app, "schedule.create", &request, &uuid()).await?;
        let id = required(&task, "id")?;
        let args = json!({"id":id,"revision":task["revision"]});
        let key = uuid();
        let started = commands::handle(&app, "schedule.run_now", &args, &key).await?;
        assert_eq!(
            commands::handle(&app, "schedule.run_now", &args, &key).await?,
            started
        );
        assert!(
            commands::handle(&app, "schedule.run_now", &args, &uuid())
                .await
                .is_err()
        );
        let run = Run::get(&app.db.lock(), required(&started, "run")?)?;
        assert!(run.scheduled);
        assert_eq!(started["thread"], run.thread);
        assert_eq!(run.account, "fixture");
        assert_eq!(run.cwd, root.join("schedules").join(id).join("workspace"));
        std::fs::write(run.cwd.join("report.txt"), "saved")?;

        // Consume the command notification before dispatch, then wait for the
        // fixture's final turn to notify the same calendar.
        tokio::time::timeout(Duration::from_secs(10), app.schedule.notified()).await?;
        let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
        tokio::time::timeout(Duration::from_secs(10), app.schedule.notified()).await?;
        app.shutdown.cancel();
        dispatch.await?;
        drop(app);
        let app = Service::open(root, true).await?;
        tick_at(&app, now()).await?;
        let after = commands::handle(&app, "schedule.get", &args, &uuid()).await?;
        assert_eq!(after["next_due"], task["next_due"]);
        assert_eq!(after["revision"], task["revision"]);
        let history = commands::handle(&app, "schedule.history", &args, &uuid()).await?;
        assert_eq!(history.as_array().unwrap().len(), 1);
        assert_eq!(history[0]["manual"], true);
        assert_eq!(history[0]["status"], "completed");
        assert_eq!(history[0]["result"], "Briefing ready.");
        assert_eq!(
            history[0]["usage"],
            json!({"input":100,"cached":40,"output":22,"missing":0})
        );

        let cancelled = commands::handle(&app, "schedule.cancel", &args, &uuid()).await?;
        let args = json!({"id":id,"revision":cancelled["revision"]});
        assert!(
            commands::handle(&app, "schedule.run_now", &args, &uuid())
                .await
                .is_err()
        );
        let key = uuid();
        let removed = commands::handle(&app, "schedule.delete", &args, &key).await?;
        assert_eq!(removed, json!({"id":id}));
        assert_eq!(
            commands::handle(&app, "schedule.delete", &args, &key).await?,
            removed
        );
        assert!(
            commands::handle(&app, "schedule.get", &args, &uuid())
                .await
                .is_err()
        );
        assert_eq!(
            chats::list(&app.db.lock(), Some(&run.thread))?[0]["task_folder"],
            id
        );
        let send = json!({"thread":run.thread,"project":null,"text":"Review the report."});
        let sent = commands::handle(&app, "send", &send, &uuid()).await?;
        let follow = Run::get(&app.db.lock(), required(&sent, "run")?)?;
        assert_eq!(follow.cwd, run.cwd);
        assert_eq!(
            std::fs::read_to_string(follow.cwd.join("report.txt"))?,
            "saved"
        );
        Ok(())
    }

    #[tokio::test]
    async fn new_persistent_schedules_require_a_verified_profile_without_resetting_old_ones()
    -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let mut request = schedule(&json!({"id":TASK_FOLDER}));
        request["date"] =
            json!((chrono::Utc::now().date_naive() + chrono::Days::new(1)).to_string());
        request["mode"] = json!("persistent");
        let error = commands::handle(&app, "schedule.create", &request, &uuid())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Persistent"));
        app.profiles.lock()["provider"]["models"][0]["capabilities"]["persistent"] =
            json!("Verified");
        let mut task = commands::handle(&app, "schedule.create", &request, &uuid()).await?;
        *app.profiles.lock() = fixture::profiles();
        task["title"] = json!("Updated title");
        let updated = commands::handle(&app, "schedule.update", &task, &uuid()).await?;
        assert_eq!(updated["mode"], "persistent");
        Ok(())
    }

    #[tokio::test]
    async fn a_chat_timer_survives_restart_and_resumes_once_at_the_requested_time() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = Service::open(root.clone(), true).await?;
        let thread = uuid();
        let due = now() + 7_200;
        let until = chrono::DateTime::from_timestamp(due, 0)
            .unwrap()
            .to_rfc3339();
        let script = json!([
            ["The first check passed.", {"name":"wait","args":{"until":until,"note":"Check the report."}}],
            ["Done."]
        ]);
        let start = commands::handle(
            &app,
            "chat.start",
            &json!({"thread":thread,"text":format!("fixture:{script}")}),
            &uuid(),
        )
        .await?;
        let run = required(&start, "run")?;
        let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
        // A completed drive notifies the scheduler, which this test advances manually.
        tokio::time::timeout(Duration::from_secs(10), app.schedule.notified()).await?;
        app.shutdown.cancel();
        dispatch.await?;
        assert_eq!(Run::get(&app.db.lock(), run)?.status, "waiting");
        drop(app);

        let app = Service::open(root, true).await?;
        notify(&app.db.lock(), run, "job:other", "job", &json!({}))?;
        tick_at(&app, due - 1).await?;
        let args = json!({"thread":thread});
        let view = commands::handle(&app, "snapshot", &args, &uuid()).await?;
        let current = &view["runs"][0];
        assert_eq!(current["stage"], "wait_timer");
        assert_eq!(current["wake_at"], due);
        assert_eq!(current["wait_for"], "timer");
        assert_eq!(current["wait_note"], "Check the report.");
        assert_eq!(current["usage"]["requests"], 1);
        let updates = view["events"].as_array().unwrap();
        assert!(updates.iter().any(|item| item["kind"] == "commentary"
            && item["data"]["phase"] == "commentary"
            && item["text"] == "The first check passed."));
        assert!(!updates.iter().any(|item| item["kind"] == "assistant"));
        tick_at(&app, due + 7).await?;
        tick_at(&app, due + 8).await?;
        let dispatch = tokio::spawn(runtime::dispatch(app.clone()));
        tokio::time::timeout(Duration::from_secs(10), app.schedule.notified()).await?;
        app.shutdown.cancel();
        dispatch.await?;
        let view = commands::handle(&app, "snapshot", &args, &uuid()).await?;
        let current = &view["runs"][0];
        assert_eq!(current["status"], "completed");
        assert!(current["wake_at"].is_null() && current["wait_note"].is_null());
        assert_eq!(current["usage"]["requests"], 2);
        let answers = view["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "assistant")
            .map(|item| s(&item["text"]))
            .collect::<Vec<_>>();
        assert_eq!(answers, ["Done."]);
        let wakes = view["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["data"]["phase"] == "timer")
            .collect::<Vec<_>>();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0]["data"]["late_by"], 7);
        Ok(())
    }

    #[tokio::test]
    async fn a_schedule_without_a_project_reuses_only_its_own_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let app = Service::open(root.clone(), true).await?;
        let message = json!({"thread":uuid(),"text":"Prepare a daily briefing.",
            "model":"fixture-mini","effort":"minimal"});
        let sent = commands::handle(&app, "chat.start", &message, &uuid()).await?;
        let owner = app.transaction(|db| {
            let run = required(&sent, "run")?;
            db.execute("UPDATE runs SET status='running' WHERE id=?", [run])?;
            Run::get(db, run)
        })?;
        let mut request = schedule(&json!({"id":TASK_FOLDER}));
        request["date"] = json!(
            chrono::Utc::now()
                .date_naive()
                .succ_opt()
                .unwrap()
                .to_string()
        );
        request["repeat"] = json!("daily");
        let task = tools::execute(
            &app,
            &owner,
            &uuid(),
            "schedule",
            request.clone(),
            &CancellationToken::new(),
        )
        .await?;
        let id = required(&task, "schedule")?;
        let due = task["next_due"].as_i64().unwrap();
        let other = commands::handle(&app, "schedule.create", &request, &uuid()).await?;
        app.transaction(|db| finish(db, &owner.id, "completed", None))?;
        tick_at(&app, due).await?;
        let latest = |app: &App, key: &str| -> Result<Run> {
            let db = app.db.lock();
            let task = calendar::command(&db, "get", json!({"id":key}), due)?;
            Run::get(&db, required(&task["last"], "run_id")?)
        };
        let first = latest(&app, id)?;
        let separate = latest(&app, required(&other, "id")?)?;
        assert_eq!(first.model.as_deref(), Some("fixture-mini"));
        assert_eq!(first.effort.as_deref(), Some("minimal"));
        assert_eq!(separate.model.as_deref(), Some("gpt-6.3-astra"));
        assert_ne!(first.cwd, owner.cwd);
        assert_ne!(first.cwd, separate.cwd);
        std::fs::write(first.cwd.join("yesterday.txt"), "saved")?;
        app.transaction(|db| {
            finish(db, &first.id, "completed", None)?;
            finish(db, &separate.id, "completed", None)
        })?;
        drop(app);
        let app = Service::open(root, true).await?;
        tick_at(&app, due + 86_400).await?;
        let second = latest(&app, id)?;
        assert_eq!(second.model, first.model);
        assert_eq!(second.effort, first.effort);
        assert_ne!(first.thread, second.thread);
        assert_eq!(
            std::fs::read_to_string(second.cwd.join("yesterday.txt"))?,
            "saved"
        );
        let view = chats::list(&app.db.lock(), Some(&second.thread))?;
        assert_eq!(view[0]["task_folder"], id);
        assert!(view[0]["project"].is_null());
        let send = json!({"thread":first.thread,"project":null,"text":"Show the report."});
        let follow = commands::handle(&app, "send", &send, &uuid()).await?;
        let follow = Run::get(&app.db.lock(), required(&follow, "run")?)?;
        assert_eq!(follow.cwd, first.cwd);
        assert_eq!(follow.model, first.model);
        Ok(())
    }

    #[tokio::test]
    async fn moved_project_keeps_its_period_without_orphans_or_delaying_others() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let a =
            commands::handle(&app, "project.create", &json!({"name":"Movable"}), &uuid()).await?;
        let b = commands::handle(
            &app,
            "project.create",
            &json!({"name":"Available"}),
            &uuid(),
        )
        .await?;
        let path = Path::new(required(&a, "path")?);
        let moved = path.with_file_name("moved");
        let due = chrono::DateTime::parse_from_rfc3339("2026-12-21T09:00:00Z")?.timestamp();
        let (delayed, timer) = app.transaction(|db| {
            let mut task = schedule(&a);
            task["repeat"] = json!("daily");
            let delayed = calendar::command(db, "create", task, due)?;
            let mut other = schedule(&b);
            other["time"] = json!("09:01");
            calendar::command(db, "create", other, due)?;
            let thread = commands::new_thread(db, required(&b, "id")?, "Local timer")?;
            let timer = commands::new_run(
                &app,
                db,
                &json!({"thread":thread["id"],"text":"Wait"}),
                false,
            )?;
            let id = required(&timer, "run")?;
            db.execute(
                "UPDATE runs SET status='waiting', wait_for='timer', wake_at=? WHERE id=?",
                params![due + 55, id],
            )?;
            Ok((delayed, id.to_owned()))
        })?;
        std::fs::rename(path, &moved)?;
        tick_at(&app, due).await?;
        assert_eq!(delay(&app, due + 45)?, Duration::from_secs(10));
        tick_at(&app, due + 60).await?;
        let waiting = app.transaction(|db| {
            assert_eq!(Run::get(db, &timer)?.status, "ready");
            assert!(pending(db, &timer)?);
            assert_eq!(
                rows(
                    db,
                    "SELECT json_quote(id) FROM threads WHERE project=?",
                    [s(&a["id"])]
                )?
                .len(),
                0
            );
            assert_eq!(
                rows(db, "SELECT json_quote(id) FROM runs WHERE scheduled", [])?.len(),
                1
            );
            calendar::command(db, "get", delayed.clone(), due + 60)
        })?;
        assert_eq!(waiting["pending"]["count"], 1);
        assert!(
            s(&waiting["blocked"]).contains("project folder"),
            "{}",
            waiting["blocked"]
        );

        std::fs::rename(&moved, path)?;
        let late = due + 2 * 86_400 + 17 * 60;
        tick_at(&app, late).await?;
        tick_at(&app, late).await?;
        let db = app.db.lock();
        let history = calendar::command(&db, "history", delayed, late)?;
        assert_eq!(history.as_array().unwrap().len(), 1);
        assert_eq!(history[0]["count"], 3);
        assert_eq!(history[0]["late_by"], 17 * 60);
        assert_eq!(
            rows(
                &db,
                "SELECT json_quote(id) FROM threads WHERE project=?",
                [s(&a["id"])]
            )?
            .len(),
            1
        );
        Ok(())
    }

    #[tokio::test]
    async fn schedule_keeps_its_mailbox_while_unrelated_work_can_start() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let project =
            commands::handle(&app, "project.create", &json!({"name":"Mail"}), &uuid()).await?;
        let due = chrono::DateTime::parse_from_rfc3339("2026-12-21T09:00:00Z")?.timestamp();
        let mut task = schedule(&project);
        task["gmail"] = json!("test@example.invalid");
        let task = calendar::command(&app.db.lock(), "create", task, due)?;
        {
            let mut profiles = app.profiles.lock();
            profiles["provider"]["account"] = json!("other");
            profiles["provider"]["accounts"][0]["id"] = json!("other");
        }
        tick_at(&app, due + 120).await?;
        assert_eq!(delay(&app, due + 120)?, Duration::from_secs(60));
        let blocked = calendar::command(&app.db.lock(), "get", task.clone(), due + 120)?;
        assert!(s(&blocked["blocked"]).contains("ChatGPT"));
        assert!(blocked["last"].is_null());
        *app.profiles.lock() = fixture::profiles();
        app.profiles.lock()["gmail"]["account"] = json!("other@example.invalid");
        tick_at(&app, due + 180).await?;
        let run = app.transaction(|db| {
            let id = find(db, "SELECT id FROM runs", [])?.context("Missing scheduled run")?;
            db.execute("UPDATE runs SET status='running' WHERE id=?", [&id])?;
            Run::get(db, &id)
        })?;
        let request = json!({"action":"search","q":"subject:Morning"});
        let err = tools::execute(
            &app,
            &run,
            &uuid(),
            "gmail",
            request,
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Reconnect the Gmail account"));
        let db = app.db.lock();
        let after = calendar::command(&db, "get", task, due + 180)?;
        assert_eq!(after["last"]["late_by"], 180);
        assert!(after["blocked"].is_null());
        assert_eq!(
            find(&db, "SELECT gmail FROM runs", [])?.as_deref(),
            Some("test@example.invalid")
        );
        Ok(())
    }
}
