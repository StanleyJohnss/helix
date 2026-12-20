//! Bind Code Mode callbacks to the same run and tool dispatcher as the model.
use super::*;
use helix_worker::ToolReply;
use std::pin::Pin;
use tokio::sync::SemaphorePermit;

type Slots<'a> = (Option<SemaphorePermit<'a>>, SemaphorePermit<'a>);

pub(super) struct Job<'a> {
    app: &'a App,
    run: &'a Run,
    id: &'a str,
    background: bool,
    slots: Option<Slots<'a>>,
    wait: Option<Value>,
    cursor: i64,
}

impl<'a> Job<'a> {
    pub async fn start(
        app: &'a App,
        run: &'a Run,
        id: &'a str,
        background: bool,
        code: bool,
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

    pub fn finish(self, data: &mut Value) {
        if let Some(wait) = self.wait {
            for key in ["waiting_for", "until", "wait_note"] {
                data[key] = wait[key].clone();
            }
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
        let run = app.transaction(|db| {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            let mut current = Run::get(db, &self.run.id)?;
            ensure!(
                current.revision == self.run.revision,
                "Task changed during Code Mode"
            );
            current.job = if self.background {
                Some(self.id.to_owned())
            } else {
                self.run.job.clone()
            };
            current.check(db)?;
            // A callback has its own durable identity. It never becomes a
            // provider call or a pending operation that recovery could replay.
            db.execute(
                "INSERT INTO calls(id,run,turn,call_id,name,args,revision,status,started)
                 VALUES(?1,?2,'code:'||?3,'code:'||?1,?4,json_object('op',?5),?6,'executing',?7)",
                params![
                    id,
                    current.id,
                    self.id,
                    name,
                    args["op"].as_str(),
                    current.revision,
                    chrono::Utc::now().timestamp_millis()
                ],
            )?;
            runtime::tool_started(db, &current, &app.root, id, &name, &args)?;
            Ok(current)
        })?;
        let topic = json!({"name":args["name"]});
        let result = if run.job.is_some() && name == "wait" {
            waits::background(app, &run, &args, &mut self.cursor, cancel).await
        } else {
            super::execute(app, &run, id, &name, args, cancel).await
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
            db.execute(
                "UPDATE calls SET status=?,args='{}' WHERE id=?",
                params![status, id],
            )?;
            runtime::tool_finished(
                db,
                &run,
                id,
                (&name, &topic),
                data,
                started.elapsed().as_millis() as i64,
                cancel.is_cancelled(),
            )
        })?;
        if run.job.is_none()
            && matches!(name.as_str(), "wait" | "workspace" | "screen")
            && data["waiting_for"].is_string()
        {
            self.wait = Some(
                json!({"waiting_for":data["waiting_for"],"wait_note":data["wait_note"],"until":data["until"]}),
            );
        }
        result
    }
}

impl helix_worker::CodeTools for Job<'_> {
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
            let result = self.dispatch(&operation_id, name, args, cancel).await;
            ToolReply {
                operation_id,
                result: self.acquire(true, cancel).await.and(result),
            }
        })
    }
}
