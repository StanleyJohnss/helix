use crate::*;
use std::collections::{HashSet, VecDeque};
use tokio::sync::oneshot;

enum Pending {
    Cancel(String),
    Action {
        id: String,
        request: Value,
        revision: i64,
        job: Option<String>,
        operation: Option<String>,
        token: CancellationToken,
    },
}

#[derive(Default)]
struct Queue {
    messages: VecDeque<Pending>,
    owners: HashSet<String>,
    replies: HashMap<String, oneshot::Sender<Value>>,
}

#[derive(Default)]
pub struct Broker {
    queue: Mutex<Queue>,
    last_connection: Mutex<Option<std::time::Instant>>,
    ready: Notify,
    input: tokio::sync::Mutex<()>,
}

impl Broker {
    pub fn available(&self) -> bool {
        self.last_connection
            .lock()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(4))
    }
    pub fn arrived(&self, app: &App) -> Result<()> {
        *self.last_connection.lock() = Some(std::time::Instant::now());
        let resumed = app.transaction(|db| {
            let rows = rows(
                db,
                "SELECT json_array(w.run,w.operation) FROM interface_waits w JOIN runs r ON w.run=r.id
                WHERE w.revision=r.revision AND r.status IN ('ready','waiting','running','paused')",
                [],
            )?;
            for row in &rows {
                notify(db, s(&row[0]), &format!("interface:{}", s(&row[1])), "interface", &json!({"event":"The interface is connected. Recheck the target before any input."}))?;
            }
            if !rows.is_empty() {
                db.execute("DELETE FROM interface_waits", [])?;
            }
            Ok(!rows.is_empty())
        })?;
        if resumed {
            app.dispatch.notify_one();
        }
        Ok(())
    }
    pub async fn next(&self, app: &App) -> Value {
        let ready = self.ready.notified();
        if self.queue.lock().messages.is_empty() {
            let _ = tokio::time::timeout(Duration::from_secs(2), ready).await;
        }
        // Match release()'s lock order. Waiting for the input lease or an
        // interface never creates a durable intent. Only dispatch does.
        let db = app.db.lock();
        let mut q = self.queue.lock();
        match q.messages.pop_front() {
            None => json!({}),
            Some(Pending::Cancel(owner)) => json!({"cancel":owner}),
            Some(Pending::Action {
                id,
                request,
                revision,
                job,
                operation,
                token,
            }) => {
                let start = || -> Result<()> {
                    ensure!(
                        !token.is_cancelled() && q.replies.contains_key(&id),
                        "Input cancelled"
                    );
                    let mut run = Run::get(&db, required(&request, "owner")?)?;
                    run.job = job;
                    ensure!(run.revision == revision, "The task changed before input.");
                    if let Some(operation) = operation {
                        tools::intent(
                            &db,
                            &run,
                            &operation,
                            required(&request, "surface")?,
                            &request,
                        )
                    } else {
                        run.check_effect(&db)
                    }
                };
                if let Err(error) = start() {
                    if let Some(tx) = q.replies.remove(&id) {
                        let _ = tx.send(json!({"ok":false,"error":error.to_string()}));
                    }
                    return json!({});
                }
                json!({"id":id,"request":request})
            }
        }
    }
    pub fn reply(&self, a: &Value) -> Result<Value> {
        let id = required(a, "id")?;
        if let Some(send) = self.queue.lock().replies.remove(id) {
            let _ = send.send(a["result"].clone());
        }
        Ok(json!({}))
    }
    pub fn release(&self, owner: &str) {
        let mut q = self.queue.lock();
        if q.owners.remove(owner) {
            q.messages.retain(
                |m| !matches!(m, Pending::Action{request, ..} if request["owner"] == owner),
            );
            q.messages.push_front(Pending::Cancel(owner.to_owned()));
            self.ready.notify_one();
        }
    }
    pub async fn execute(
        &self,
        r: &Run,
        mut request: Value,
        operation: Option<&str>,
        cancel: &CancellationToken,
        app: &App,
    ) -> Result<Value> {
        let _input = tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("Cancelled"),
            lease = self.input.lock() => lease,
        };
        let id = uuid();
        let (tx, rx) = oneshot::channel();
        request["owner"] = json!(r.id);
        {
            let db = app.db.lock();
            r.check_effect(&db)?;
            let mut queue = self.queue.lock();
            queue.owners.insert(r.id.clone());
            queue.messages.push_back(Pending::Action {
                id: id.clone(),
                request,
                revision: r.revision,
                job: r.job.clone(),
                operation: operation.map(str::to_owned),
                token: cancel.clone(),
            });
            queue.replies.insert(id.clone(), tx);
        }
        self.ready.notify_one();
        let result = tokio::select! {
            biased;
            res = tokio::time::timeout(Duration::from_secs(120), rx) => match res {
                Ok(Ok(reply)) => Ok(reply),
                _ => Err(anyhow::anyhow!("No visible session confirmed this action. Check the page or app before retrying."))
            },
            _ = cancel.cancelled() => Err(anyhow::anyhow!("Input cancelled")),
        };
        if result.is_err() {
            self.queue.lock().replies.remove(&id);
            self.release(&r.id);
        }
        result
    }
}
