//! Diagnostics contain only counters, code locations and fixed operation names.
//! Do not format an error chain or panic payload. Either can contain a request.
use crate::*;
use std::{
    backtrace::Backtrace,
    collections::VecDeque,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    panic::Location,
    sync::atomic::AtomicU64,
    time::Instant,
};

pub(crate) mod turns;

const SLOW: Duration = Duration::from_millis(10);
const HISTORY: usize = 64;
const LOG_BYTES: u64 = 1024 * 1024;

// One service owns the root. Serialize rotation with startup and the panic hook.
static LOG: parking_lot::ReentrantMutex<()> = parking_lot::ReentrantMutex::new(());

/// Cleanup can run before the service and its in-memory ring exist.
pub fn startup_error(root: &Path, operation: &'static str, error: &anyhow::Error) {
    let _ = append(root, &failure(operation, error));
}

pub struct Diagnostics {
    root: PathBuf,
    recent: Mutex<VecDeque<Value>>,
    peak_wait: AtomicU64,
    peak_transaction: AtomicU64,
    peak_ipc: AtomicU64,
    log_failures: AtomicU64,
    pub(super) turns: turns::Turns,
}

pub struct Database {
    inner: Mutex<Connection>,
    diagnostics: Arc<Diagnostics>,
}

impl Database {
    pub fn new(db: Connection, diagnostics: Arc<Diagnostics>) -> Self {
        Self {
            inner: Mutex::new(db),
            diagnostics,
        }
    }

    #[track_caller]
    pub fn lock(&self) -> parking_lot::MutexGuard<'_, Connection> {
        let start = Instant::now();
        let guard = self.inner.lock();
        self.diagnostics.timing(
            "db_wait",
            &self.diagnostics.peak_wait,
            start.elapsed(),
            Location::caller(),
        );
        guard
    }
}

pub struct Transaction<'a> {
    diagnostics: &'a Diagnostics,
    location: &'static Location<'static>,
    started: Instant,
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        self.diagnostics.timing(
            "transaction",
            &self.diagnostics.peak_transaction,
            self.started.elapsed(),
            self.location,
        );
    }
}

fn location(at: &Location<'_>) -> String {
    format!(
        "{}:{}",
        at.file().rsplit('/').next().unwrap_or_default(),
        at.line()
    )
}

fn timestamp() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn failure(operation: &'static str, error: &anyhow::Error) -> Value {
    let mut data = json!({"at_ms":timestamp(),"kind":"error","operation":operation});
    if let Some(interruption) = helix_provider::interruption(error) {
        data["provider"] = json!(match interruption {
            helix_provider::Interruption::BeforeWork => "before_work",
            helix_provider::Interruption::Midway => "mid_stream",
        });
    }
    for cause in error.chain() {
        if let Some(error) = cause.downcast_ref::<io::Error>() {
            data["io"] = json!(format!("{:?}", error.kind()));
            data["os_code"] = json!(error.raw_os_error());
            break;
        }
        if let Some(error) = cause.downcast_ref::<rusqlite::Error>() {
            data["sqlite_code"] = json!(error.sqlite_error().map(|e| e.extended_code));
            break;
        }
    }
    data
}

impl Diagnostics {
    pub fn new(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            root: root.to_owned(),
            recent: Mutex::new(VecDeque::with_capacity(HISTORY)),
            peak_wait: AtomicU64::default(),
            peak_transaction: AtomicU64::default(),
            peak_ipc: AtomicU64::default(),
            log_failures: AtomicU64::default(),
            turns: turns::Turns::default(),
        })
    }

    pub fn install(self: &Arc<Self>) {
        let diagnostics = self.clone();
        std::panic::set_hook(Box::new(move |info| {
            let trace = Backtrace::force_capture().to_string();
            let mut event = json!({"at_ms":timestamp(),"kind":"panic","location":info.location().map(location),
                "backtrace":clip(&trace, 64 * 1024)});
            // A panic can occur while this same thread holds a diagnostics lock.
            diagnostics.write(&event);
            if let Some(fields) = event.as_object_mut() {
                fields.remove("backtrace");
            }
            if let Some(mut recent) = diagnostics.recent.try_lock() {
                push(&mut recent, event);
            }
        }));
    }

    #[track_caller]
    pub fn error(&self, operation: &'static str, error: &anyhow::Error) {
        let mut data = failure(operation, error);
        data["location"] = json!(location(Location::caller()));
        self.write(&data);
        push(&mut self.recent.lock(), data);
    }

    fn write(&self, event: &Value) {
        if append(&self.root, event).is_err() {
            self.log_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[track_caller]
    pub fn transaction(&self) -> Transaction<'_> {
        Transaction {
            diagnostics: self,
            location: Location::caller(),
            started: Instant::now(),
        }
    }

    fn timing(
        &self,
        kind: &'static str,
        peak: &AtomicU64,
        elapsed: Duration,
        caller: &Location<'_>,
    ) {
        let us = elapsed.as_micros() as u64;
        peak.fetch_max(us, Ordering::Relaxed);
        if elapsed > SLOW {
            push(
                &mut self.recent.lock(),
                json!({"kind":kind,"at_ms":timestamp(),"us":us,"location":location(caller)}),
            );
        }
    }

    // A closed window can drop a poll or leave a reply unread.
    pub fn transport(&self, error: &anyhow::Error) {
        if error.downcast_ref::<io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::UnexpectedEof
            )
        }) {
            return;
        }
        push(&mut self.recent.lock(), failure("socket.request", error));
    }

    pub fn ipc(&self, cmd: &str, elapsed: Duration, result: &Result<Value>) {
        // Long polls intentionally wait for work. An error is still useful.
        let poll = matches!(
            cmd,
            "snapshot.wait" | "broker.next" | "thread.wait" | "remote.wait"
        );
        let us = elapsed.as_micros() as u64;
        if !poll {
            self.peak_ipc.fetch_max(us, Ordering::Relaxed);
        }
        if result.is_ok() && (poll || elapsed <= SLOW) {
            return;
        }
        let op = command(cmd);
        let mut data = match result {
            Err(error) => failure(op, error),
            Ok(_) => json!({"kind":"ipc","at_ms":timestamp(),"operation":op}),
        };
        data["us"] = json!(us);
        push(&mut self.recent.lock(), data);
    }

    pub fn snapshot(&self, app: &Service) -> Value {
        let slots = |pool: &Semaphore, capacity: usize| json!({"capacity":capacity,"in_use":capacity.saturating_sub(pool.available_permits())});
        json!({
            "slow_ms":SLOW.as_millis(),
            "peak_us":{"db_wait":self.peak_wait.load(Ordering::Relaxed),
                "transaction":self.peak_transaction.load(Ordering::Relaxed),"ipc":self.peak_ipc.load(Ordering::Relaxed)},
            "log_failures":self.log_failures.load(Ordering::Relaxed),
            "recent":*self.recent.lock(),
            "turns":self.turns.snapshot(),
            "slots":{"models":slots(&app.models, MODELS),"cpu":slots(&app.cpu, CPU),
                "processes":slots(&app.processes, PROCESSES),
                "background_cpu":slots(&app.background_cpu, BACKGROUND_CPU),
                "background_processes":slots(&app.background_processes, BACKGROUND_PROCESSES)}
        })
    }
}

fn push(recent: &mut VecDeque<Value>, event: Value) {
    if recent.len() == HISTORY {
        recent.pop_front();
    }
    recent.push_back(event);
}

// Never echo an arbitrary command, even when it starts with a known name.
fn command(cmd: &str) -> &'static str {
    const KNOWN: &[&str] = &[
        "snapshot",
        "snapshot.wait",
        "thread.wait",
        "remote.wait",
        "broker.next",
        "broker.reply",
        "send",
        "steer",
        "cancel",
        "pause",
        "resume",
        "answer",
        "wake",
        "chat.start",
        "chat.search",
        "chat.export",
        "attachment.image",
        "history.before",
        "history.after",
        "history.around",
        "thread.create",
        "thread.rename",
        "thread.assign",
        "thread.delete",
        "project.create",
        "project.delete",
        "project.folders",
        "project.apply",
        "project.changes",
        "project.discard",
        "project.trust",
        "source",
        "command.full",
        "context.compact",
        "activity.transcript",
        "usage.breakdown",
        "followup.queue",
        "followup.edit",
        "followup.retract",
        "service.status",
        "stop",
    ];
    KNOWN
        .iter()
        .copied()
        .find(|name| *name == cmd)
        .unwrap_or_else(|| match cmd.split_once('.').map(|(family, _)| family) {
            Some("schedule") => "schedule",
            Some("document") => "document",
            Some("memory") => "memory",
            Some("rewind") => "rewind",
            Some("turn") => "turn",
            Some("git") => "git",
            Some("mcp") => "mcp",
            Some("provider") => "provider",
            Some("gmail") => "gmail",
            Some("update") => "update",
            _ => "other",
        })
}

fn append(root: &Path, event: &Value) -> io::Result<()> {
    let _guard = LOG.lock();
    let dir = root.join("logs");
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = dir.join("service.log");
    let open = || {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if meta.mode() & 0o777 != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        Ok((file, meta.len()))
    };
    let mut line = event.to_string();
    line.push('\n');
    let (mut file, bytes) = open()?;
    if bytes + line.len() as u64 > LOG_BYTES {
        fs::rename(&path, dir.join("service.log.1"))?;
        file = open()?.0;
    }
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests;
