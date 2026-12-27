//! Bind Code Mode callbacks to the same run and tool dispatcher as the model.
use crate::{
    App, CancellationToken, HashMap, Result, Run, Value, bail, clip, ensure, followups, hooks,
    json, params, runtime, sources, uuid, waits, workspace,
};
use helix_worker::ToolReply;
use std::{pin::Pin, time::Instant};
use tokio::sync::SemaphorePermit;

type Slots<'a> = (Option<SemaphorePermit<'a>>, SemaphorePermit<'a>);

#[derive(Default)]
struct Snapshots {
    // Keep the source ID and geometry without retaining every bitmap.
    captured: HashMap<String, Value>,
    printed: Vec<String>,
}

pub(super) struct Job<'a> {
    app: &'a App,
    run: &'a Run,
    id: &'a str,
    background: bool,
    slots: Option<Slots<'a>>,
    wait: Option<Value>,
    snapshots: Option<Snapshots>,
    observation: Option<workspace::Observation>,
    /// What the observations of this call could not cover.
    unseen: Option<String>,
    cursor: i64,
}

impl<'a> Job<'a> {
    pub async fn start(
        app: &'a App,
        run: &'a Run,
        id: &'a str,
        background: bool,
        code: bool,
        model_output: bool,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let cursor = if code && (background || run.job.is_some()) {
            app.db.lock().query_row(
                "SELECT coalesce(max(seq),0) FROM inbox WHERE run=?",
                [&run.id],
                |row| row.get(0),
            )?
        } else {
            0
        };
        let mut job = Self {
            app,
            run,
            id,
            background,
            slots: None,
            wait: None,
            snapshots: (code && !background && model_output).then(Snapshots::default),
            observation: None,
            unseen: None,
            cursor,
        };
        job.acquire(code, cancel).await?;
        Ok(job)
    }

    async fn acquire(&mut self, code: bool, cancel: &CancellationToken) -> Result<()> {
        // A foreground command may be needed to complete a background job.
        // Keep all processes started by that job in the background pool.
        let (processes, cpu) = if self.background || self.run.job.is_some() {
            (&self.app.background_processes, &self.app.background_cpu)
        } else {
            (&self.app.processes, &self.app.cpu)
        };
        self.slots = Some(tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("Cancelled"),
            slots = async {
                let script = if code { Some(cpu.acquire().await?) } else { None };
                Ok::<_, tokio::sync::AcquireError>((script, processes.acquire().await?))
            } => slots?,
        });
        Ok(())
    }

    pub async fn observe(&mut self, cancel: &CancellationToken) -> Result<()> {
        // A background job can span arbitrary owner edits, including
        // interactive sessions. Never treat those as command output.
        if !self.background && self.run.job.is_none() && self.observation.is_none() {
            self.observation = workspace::Observation::start(self.app, self.run, cancel).await?;
        }
        Ok(())
    }

    async fn record_edits(&mut self) -> Result<()> {
        if let Some(before) = self.observation.take() {
            let unseen = before.finish(self.app, self.run).await?;
            self.unseen = unseen.or(self.unseen.take());
        }
        Ok(())
    }

    pub async fn finish(mut self, data: &mut Value, cancel: &CancellationToken) {
        self.slots = None;
        if let Err(e) = self.record_edits().await {
            data["workspace_error"] = json!(format!("Could not record command edits. {e}"));
        } else if let Some(note) = self.unseen.take() {
            data["workspace_error"] = json!(note);
        }
        if let Some(wait) = self.wait {
            for key in ["waiting_for", "until", "wait_note"] {
                data[key] = wait[key].clone();
            }
        }
        if let Some(mut snapshots) = self.snapshots.filter(|s| !s.printed.is_empty()) {
            let mut frames = Vec::with_capacity(snapshots.printed.len());
            for id in snapshots.printed {
                if cancel.is_cancelled() {
                    break;
                }
                // Ignore duplicates and references from outside this script.
                let Some(mut frame) = snapshots.captured.remove(&id) else {
                    continue;
                };
                let request = json!({"op":"image","id":id});
                // A failed read cannot erase a completed script's result.
                match sources::tool(self.app, self.run, &request, cancel).await {
                    Ok(mut image) => {
                        frame["image_base64"] = image["image_base64"].take();
                        frame["mime_type"] = image["mime_type"].take();
                    }
                    Err(e) => frame["error"] = json!(e.to_string()),
                }
                frames.push(frame);
            }
            data["frames"] = Value::Array(frames);
        }
    }

    async fn dispatch(
        &mut self,
        id: &str,
        name: String,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        let app = self.app;
        let started = Instant::now();
        ensure!(!cancel.is_cancelled(), "Cancelled");
        let command = runtime::prepare_command(app, self.run, &args).await?;
        let run = app.transaction(|db| {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            let mut current = Run::get(db, &self.run.id)?;
            ensure!(
                current.revision == self.run.revision,
                "Task changed during Code Mode"
            );
            // Preserve the selected directory across nested calls without
            // replacing the saved run, revision, account or job ownership.
            current.cwd.clone_from(&self.run.cwd);
            current.folder.clone_from(&self.run.folder);
            current.fork.clone_from(&self.run.fork);
            current.job = if self.background {
                Some(self.id.to_owned())
            } else {
                self.run.job.clone()
            };
            current.check(db)?;
            // A callback has its own durable identity. It never becomes a
            // provider call or a pending operation that recovery could replay.
            db.prepare_cached(
                "INSERT INTO calls(id,run,turn,call_id,name,args,revision,status,started)
                 VALUES(?1,?2,'code:'||?3,'code:'||?1,?4,json_object('op',?5),?6,'executing',?7)",
            )?
            .execute(params![
                id,
                current.id,
                self.id,
                name,
                args["op"].as_str(),
                current.revision,
                chrono::Utc::now().timestamp_millis()
            ])?;
            runtime::tool_started(db, &current, &app.root, id, &name, &args, command)?;
            Ok(current)
        })?;
        let topic = json!({"name":args["name"]});
        let mut after = hooks::select_after(app, &run, id, &name)?;
        let hooked = (!after.is_empty()).then(|| args.clone());
        let mut result = match hooks::before(app, &run, id, &name, &args, cancel).await {
            Err(blocked) => {
                after.clear();
                Err(blocked)
            }
            Ok(()) if run.job.is_some() && name == "wait" => {
                waits::background(app, &run, &args, &mut self.cursor, cancel).await
            }
            Ok(()) => super::execute(app, &run, id, &name, args, cancel).await,
        };
        let error;
        let data = match &result {
            Ok(value) => value,
            Err(e) => {
                error = json!({"error":clip(&e.to_string(),2048),"operation_id":id});
                &error
            }
        };
        app.transaction(|db| {
            let status = if data.get("error").is_some() {
                "error"
            } else {
                "done"
            };
            db.prepare_cached("UPDATE calls SET status=?,args='{}' WHERE id=?")?
                .execute(params![status, id])?;
            runtime::tool_finished(
                db,
                &run,
                id,
                (&name, &topic),
                data,
                started.elapsed().as_millis() as i64,
                cancel.is_cancelled(),
            )?;
            hooks::queue_after(db, &run, id, &after)
        })?;
        let waiting = data["waiting_for"].is_string();
        if name == "screen"
            && data["image_base64"].is_string()
            && let Some(snapshots) = &mut self.snapshots
            && let Some(id) = data["source_id"].as_str()
        {
            // A long command preview can omit the coordinates of a crop.
            let mut frame = json!({"source_id":id});
            for key in [
                "rect",
                "scale_x",
                "scale_y",
                "width",
                "height",
                "snapshot_id",
            ] {
                if let Some(value) = data.get(key) {
                    frame[key] = value.clone();
                }
            }
            snapshots.captured.insert(id.to_owned(), frame);
        }
        if let Some(args) = hooked {
            hooks::after(app, &run, id, (&name, &args, data), &after, cancel).await;
            if let Some(note) = hooks::note(&app.db.lock(), id)? {
                match &mut result {
                    Ok(Value::Object(fields)) => {
                        fields.insert("hook".into(), json!(note));
                    }
                    Ok(_) => (),
                    Err(error) => result = Err(anyhow::anyhow!("{error}\nHook: {note}")),
                }
            }
        }
        if run.job.is_none()
            && matches!(name.as_str(), "wait" | "workspace" | "screen")
            && waiting
            && let Ok(data) = &result
        {
            self.wait = Some(
                json!({"waiting_for":data["waiting_for"],"wait_note":data["wait_note"],"until":data["until"]}),
            );
        }
        // Cooperative yield only. A foreground script chooses whether to
        // return now or finish its remaining work. Jobs never inherit this flag.
        if run.job.is_none()
            && let Ok(Value::Object(fields)) = &mut result
            && followups::pending_safe(&app.db.lock(), &run.id)?
        {
            fields.insert("_user_message_pending".into(), json!(true));
        }
        result
    }
}

impl helix_worker::CodeTools for Job<'_> {
    fn printed_snapshots(&mut self) -> Option<&mut Vec<String>> {
        self.snapshots.as_mut().map(|frames| &mut frames.printed)
    }

    fn before_local<'a>(
        &'a mut self,
        name: &'a str,
        input: &'a str,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.observe(cancel).await?;
            let mut run = self.run.clone();
            if self.background {
                run.job = Some(self.id.to_owned());
            }
            // The worker runs these itself, so they have no call of their own.
            let field = if name == "bash" { "command" } else { name };
            let args = json!({"op":name,field:input});
            hooks::before(self.app, &run, &uuid(), "workspace", &args, cancel).await
        })
    }

    fn call<'a>(
        &'a mut self,
        name: String,
        args: Value,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = ToolReply> + Send + 'a>> {
        Box::pin(async move {
            // The script is blocked on its socket. A child command, MCP
            // request or nested script must be able to use these slots.
            self.slots = None;
            let operation_id = uuid();
            let result = match self.record_edits().await {
                Ok(()) => self.dispatch(&operation_id, name, args, cancel).await,
                Err(e) => Err(e),
            };
            ToolReply {
                operation_id,
                result: self.acquire(true, cancel).await.and(result),
            }
        })
    }
}
