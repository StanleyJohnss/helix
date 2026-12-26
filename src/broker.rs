use crate::*;
use std::{collections::VecDeque, time::Instant};
use tokio::sync::oneshot;

enum Pending {
    Cancel(String),
    /// Changes nothing on the Mac, so it takes no input lease or intent.
    Show {
        id: String,
        request: Value,
    },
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
    // Only one action holds the input lock. Remember its ID with the owner
    // so that revoking control can also wake the task awaiting that reply.
    owners: HashMap<String, String>,
    replies: HashMap<String, oneshot::Sender<Value>>,
    connection: Option<(String, Instant)>,
    polls: usize,
}

impl Queue {
    fn available(&self) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|(_, seen)| self.polls > 0 || seen.elapsed() < Duration::from_secs(4))
    }
}

#[derive(Default)]
pub struct Broker {
    queue: Mutex<Queue>,
    /// Registrations since the last drain. A cancelled wait can leave a
    /// positive hint, but no reconnect may miss an outstanding wait.
    waiting: std::sync::atomic::AtomicUsize,
    pub connected: Notify,
    // A hidden menu-bar client can still deliver actions. Only the balance
    // monitor uses this hint. Order it by Mac uptime across UI restarts.
    visibility: Mutex<Option<(u64, bool)>>,
    ready: Notify,
    input: tokio::sync::Mutex<()>,
}

struct Poll<'a>(&'a Broker);
impl Drop for Poll<'_> {
    fn drop(&mut self) {
        self.0.queue.lock().polls -= 1;
    }
}

impl Broker {
    pub fn restore(db: &Connection) -> Result<Self> {
        let waiting: usize =
            db.query_row("SELECT count(*) FROM interface_waits", [], |r| r.get(0))?;
        Ok(Self {
            waiting: waiting.into(),
            ..Self::default()
        })
    }

    /// Called under the writer lock. Publish the registration before an
    /// arrival can update the connection and decide to skip the database.
    pub fn arm_wait(&self) -> bool {
        let queue = self.queue.lock();
        if queue.available() {
            return false;
        }
        self.waiting.fetch_add(1, Ordering::Release);
        true
    }

    pub fn visibility(&self, args: &Value) {
        if let (Some(stamp), Some(visible)) =
            (args["uptime_ns"].as_u64(), args["visible"].as_bool())
        {
            let mut last = self.visibility.lock();
            if last.is_none_or(|(old, _)| stamp >= old) {
                *last = Some((stamp, visible));
                self.connected.notify_waiters();
            }
        }
    }

    pub fn visible(&self) -> bool {
        self.available() && self.visibility.lock().is_none_or(|(_, visible)| visible)
    }

    pub fn available(&self) -> bool {
        self.queue.lock().available()
    }

    pub fn disconnected(&self, poll: &str) {
        let mut queue = self.queue.lock();
        // A late close of an older socket cannot revoke a new interface.
        if queue.connection.as_ref().is_none_or(|(id, _)| id != poll) {
            return;
        }
        queue.connection = None;
        // Wake dispatched actions with an unknown outcome. Never deliver
        // queued input to the next interface when the user reopens Helix.
        queue.replies.clear();
        queue.messages.retain(|m| matches!(m, Pending::Cancel(_)));
    }

    pub fn arrived(&self, app: &App, poll: &str) -> Result<()> {
        self.queue.lock().connection = Some((poll.to_owned(), Instant::now()));
        self.connected.notify_waiters();
        let waiting = self.waiting.swap(0, Ordering::AcqRel);
        if waiting == 0 {
            return Ok(());
        }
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
        }).inspect_err(|_| {
            self.waiting.fetch_add(waiting, Ordering::Release);
        })?;
        if resumed {
            app.dispatch.notify_one();
        }
        Ok(())
    }
    /// Hold the poll until there is work. The connection reports an interface
    /// that quits meanwhile, so a longer hold than the default is safe.
    pub async fn next(&self, app: &App, hold_ms: Option<u64>) -> Value {
        let hold = Duration::from_millis(hold_ms.unwrap_or(2250).clamp(100, 3_600_000));
        // Subscribe before checking the queue. notify_waiters wakes this poll
        // without leaving a permit for the next one when work is already queued.
        let ready = self.ready.notified();
        let empty = {
            let mut queue = self.queue.lock();
            queue.polls += 1;
            queue.messages.is_empty()
        };
        let _poll = Poll(self);
        if empty {
            let idle = tokio::select! {
                _ = app.shutdown.cancelled() => return json!({}),
                result = tokio::time::timeout(hold, ready) => result.is_err(),
            };
            // The interface needs a moment to connect again.
            if let Some((_, seen)) = self.queue.lock().connection.as_mut() {
                *seen = Instant::now();
            }
            if idle {
                return json!({});
            }
        }
        // Match release()'s lock order. Waiting for the input lease or an
        // interface never creates a durable intent. Only dispatch does.
        let db = app.db.lock();
        let mut q = self.queue.lock();
        match q.messages.pop_front() {
            None => json!({}),
            Some(Pending::Cancel(owner)) => json!({"cancel":owner}),
            Some(Pending::Show { id, request }) => json!({"id":id,"request":request}),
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
    pub fn reply(&self, mut args: Value) -> Result<Value> {
        let id = required(&args, "id")?;
        let sender = self.queue.lock().replies.remove(id);
        if let Some(send) = sender {
            let _ = send.send(args["result"].take());
        }
        Ok(json!({}))
    }
    pub fn release(&self, owner: &str) {
        let mut q = self.queue.lock();
        if let Some(id) = q.owners.remove(owner) {
            q.replies.remove(&id);
            q.messages.retain(
                |m| !matches!(m, Pending::Action{request, ..} if request["owner"] == owner),
            );
            q.messages.push_front(Pending::Cancel(owner.to_owned()));
            self.ready.notify_waiters();
        }
    }
    /// Ask a connected interface to present something. `None` when there is
    /// no interface or it does not answer in time.
    pub async fn notify(
        &self,
        request: Value,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Option<Value> {
        let id = uuid();
        let (tx, rx) = oneshot::channel();
        {
            let mut queue = self.queue.lock();
            if !queue.available() {
                return None;
            }
            queue.messages.push_back(Pending::Show {
                id: id.clone(),
                request,
            });
            queue.replies.insert(id.clone(), tx);
            self.ready.notify_waiters();
        }
        let reply = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            reply = tokio::time::timeout(timeout, rx) => reply.ok().and_then(Result::ok),
        };
        if reply.is_none() {
            let mut queue = self.queue.lock();
            queue.replies.remove(&id);
            queue
                .messages
                .retain(|m| !matches!(m, Pending::Show { id: queued, .. } if *queued == id));
        }
        reply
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
            // Another action may have held the lock when we last checked.
            ensure!(
                queue.available(),
                "The interface disconnected before input."
            );
            queue.owners.insert(r.id.clone(), id.clone());
            queue.messages.push_back(Pending::Action {
                id: id.clone(),
                request,
                revision: r.revision,
                job: r.job.clone(),
                operation: operation.map(str::to_owned),
                token: cancel.clone(),
            });
            queue.replies.insert(id, tx);
            self.ready.notify_waiters();
        }
        let reply = tokio::select! {
            biased;
            result = tokio::time::timeout(Duration::from_secs(120), rx) => result.ok().and_then(Result::ok),
            _ = cancel.cancelled() => None,
        };
        if let Some(reply) = reply {
            return Ok(reply);
        }
        self.release(&r.id);
        ensure!(!cancel.is_cancelled(), "Input cancelled");
        bail!("The interface did not confirm this action. Check the page or app before retrying.")
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_restored_interface_wait_survives_a_failed_arrival_and_resumes_once() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let operation = uuid();
    app.transaction(|db| {
        assert!(app.broker.arm_wait());
        db.execute(
            "INSERT INTO interface_waits VALUES(?,?,?)",
            params![run.id, run.revision, operation],
        )?;
        Ok(())
    })?;
    let broker = Broker::restore(&app.db.lock())?;
    app.db.lock().execute_batch(
        "CREATE TEMP TRIGGER refuse BEFORE DELETE ON interface_waits
         BEGIN SELECT raise(ABORT,'disk full'); END;",
    )?;
    assert!(broker.arrived(&app, &uuid()).is_err());
    app.db.lock().execute_batch("DROP TRIGGER refuse")?;
    broker.arrived(&app, &uuid())?;
    assert_eq!(
        app.db.lock().query_row(
            "SELECT count(*) FROM inbox WHERE run=? AND source=?",
            params![run.id, format!("interface:{operation}")],
            |row| row.get::<_, usize>(0)
        )?,
        1
    );
    // A nested transaction would fail here if an empty arrival opened one.
    app.db.lock().execute_batch("BEGIN")?;
    broker.arrived(&app, &uuid())?;
    app.db.lock().execute_batch("ROLLBACK")?;
    Ok(())
}
