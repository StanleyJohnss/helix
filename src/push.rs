//! A live preview is disposable. A committed cursor always names SQLite state.
//! Readers which fall behind reconnect with a fresh window instead of replaying
//! an unbounded backlog on the service or on the main thread.
use crate::*;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::broadcast;

const FRAMES: usize = 256;
const CHUNK: usize = 8 * 1024;

#[derive(Clone)]
pub struct Checkpoint {
    pub thread: String,
    pub run: String,
    pub event: i64,
    pub bytes: usize,
}

#[derive(Clone)]
enum Frame {
    Changed(i64, Option<Checkpoint>),
    Delta {
        thread: Arc<str>,
        run: Arc<str>,
        event: i64,
        offset: usize,
        text: Arc<str>,
    },
}

pub struct Hub {
    // Serialize registration and cursor assignment, including changes which
    // do not take the database lock (profiles, updates and power).
    sender: Mutex<broadcast::Sender<Frame>>,
    slots: Semaphore,
    pub state: Notify,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            sender: Mutex::new(broadcast::channel(FRAMES).0),
            // Leave the service's other socket slots available for commands.
            slots: Semaphore::new(8),
            state: Notify::new(),
        }
    }
}

impl Hub {
    pub fn advance(&self, cursor: &AtomicI64, checkpoint: Option<Checkpoint>) {
        let sender = self.sender.lock();
        let next = cursor.fetch_add(1, Ordering::Release) + 1;
        if checkpoint.is_none() {
            self.state.notify_waiters();
        }
        let _ = sender.send(Frame::Changed(next, checkpoint));
    }

    pub fn delta(&self, run: &Run, event: i64, mut offset: usize, mut text: &str) {
        let sender = self.sender.lock().clone();
        if sender.receiver_count() == 0 || text.is_empty() {
            return;
        }
        let thread: Arc<str> = run.thread.as_str().into();
        let run: Arc<str> = run.id.as_str().into();
        while !text.is_empty() {
            let (part, rest) = text.split_at(text.floor_char_boundary(CHUNK));
            let _ = sender.send(Frame::Delta {
                thread: thread.clone(),
                run: run.clone(),
                event,
                offset,
                text: part.into(),
            });
            offset += part.len();
            text = rest;
        }
    }
}

async fn send(socket: &mut UnixStream, frame: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&frame)?;
    bytes.push(b'\n');
    tokio::time::timeout(Duration::from_secs(2), socket.write_all(&bytes)).await??;
    Ok(())
}

pub async fn subscribe(app: &App, socket: &mut UnixStream, args: &Value) -> Result<()> {
    let Ok(_slot) = app.push.slots.try_acquire() else {
        return Ok(());
    };
    let selected = args["thread"].as_str();
    let mut clock = app.power.subscribe();
    let (mut frames, cursor) = {
        let sender = app.push.sender.lock();
        (sender.subscribe(), app.cursor.load(Ordering::Acquire))
    };
    let _interface = app.updates.interface();
    let ready = json!({"type":"ready","instance":app.instance,"cursor":cursor});
    send(socket, ready).await?;
    let mut reset = availability::next_reset(app);
    loop {
        let until = reset.map(|at| at.saturating_sub(now()).max(0) as u64);
        let frame = tokio::select! {
            _ = app.shutdown.cancelled() => return Ok(()),
            _ = ipc::closed(socket) => return Ok(()),
            _ = clock.changed() => {
                availability::refresh_if_due(app);
                reset = availability::next_reset(app);
                json!({"type":"clock"})
            }
            _ = tokio::time::sleep(Duration::from_secs(until.unwrap_or_default())), if until.is_some() => {
                availability::refresh_if_due(app);
                reset = availability::next_reset(app).filter(|at| *at > now());
                json!({"type":"clock"})
            }
            frame = frames.recv() => match frame {
                // Lag is equivalent to losing the socket. Never send a suffix
                // after a gap, even when it belongs to another conversation.
                Err(_) => return Ok(()),
                Ok(Frame::Changed(cursor, None)) => {
                    reset = availability::next_reset(app).filter(|at| *at > now());
                    json!({"type":"changed","cursor":cursor})
                }
                Ok(Frame::Changed(cursor, Some(mark))) => {
                    if selected == Some(&mark.thread) {
                        json!({"type":"checkpoint","cursor":cursor,"event":mark.event,"run":mark.run,"bytes":mark.bytes})
                    } else {
                        json!({"type":"checkpoint","cursor":cursor})
                    }
                }
                Ok(Frame::Delta { thread, run, event, offset, text }) => {
                    if selected != Some(thread.as_ref()) {
                        continue;
                    }
                    json!({"type":"delta","run":run.as_ref(),"event":event,"offset":offset,"text":text.as_ref()})
                }
            }
        };
        send(socket, frame).await?;
    }
}
