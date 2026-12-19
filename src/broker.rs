use crate::*;
use std::collections::{HashSet, VecDeque};
use tokio::sync::oneshot;

#[derive(Default)]
struct Queue {
    messages: VecDeque<Value>,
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
    pub async fn next(&self) -> Value {
        let message = self.ready.notified();
        if let Some(v) = self.queue.lock().messages.pop_front() {
            return v;
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), message).await;
        self.queue.lock().messages.pop_front().unwrap_or(json!({}))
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
            q.messages.retain(|m| m["request"]["owner"] != owner);
            q.messages.push_front(json!({"cancel":owner}));
            self.ready.notify_one();
        }
    }
    pub async fn execute(
        &self,
        r: &Run,
        mut request: Value,
        cancel: &CancellationToken,
        app: &App,
    ) -> Result<Value> {
        let _input = tokio::select! {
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
            queue.messages.push_back(json!({"id":id,"request":request}));
            queue.replies.insert(id.clone(), tx);
        }
        self.ready.notify_one();
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(anyhow::anyhow!("Input cancelled")),
            res = tokio::time::timeout(Duration::from_secs(120), rx) => match res {
                Ok(Ok(reply)) => Ok(reply),
                _ => Err(anyhow::anyhow!("No visible session confirmed this action. Check the page or app before retrying."))
            }
        };
        if result.is_err() {
            self.queue.lock().replies.remove(&id);
            self.release(&r.id);
        }
        result
    }
}
