//! Per-user Helix service. The UI never opens the database or account stores.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

#[cfg(all(feature = "eval", not(feature = "fixture")))]
#[path = "../scripts/eval/app_server.rs"]
mod app_server_eval;

#[cfg(all(feature = "eval", not(feature = "fixture")))]
#[path = "../scripts/eval/visual.rs"]
mod visual;

mod activity;
mod agents;
#[path = "../macos/Artifacts/validate.rs"]
mod artifact;
mod availability;
mod broker;
mod calendar;
mod chats;
mod commands;
mod config;
mod connections;
mod context_samples;
mod copies;
mod diagnostics;
mod documents;
mod export;
mod find;
mod fit;
#[cfg(any(feature = "fixture", test))]
mod fixture;
mod folders;
mod followups;
mod git;
mod guidance;
mod history;
mod hooks;
mod inference;
mod ipc;
mod maintenance;
mod media;
mod notes;
mod policy;
#[path = "../macos/System/power.rs"]
mod power;
mod prompts;
mod push;
mod remote;
mod research;
mod rewind;
#[cfg(test)]
mod rewind_tests;
mod runtime;
mod scratch;
mod snapshot;
mod sources;
mod store;
mod tips;
mod titles;
mod tools;
mod triggers;
mod updates;
mod uploads;
mod usage;
mod waits;
mod workflow;
mod workspace;

use store::*;
type App = Arc<Service>;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|x| !x.trim().is_empty())
        .with_context(|| format!("Missing {key}"))
}
fn clip(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_owned();
    }
    format!("{}…", &text[..text.floor_char_boundary(bytes)])
}
fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

const MODELS: usize = 5;
const PROCESSES: usize = 8;
const CPU: usize = 3;
const BACKGROUND_PROCESSES: usize = 32;
const BACKGROUND_CPU: usize = 3;

struct Service {
    root: PathBuf,
    home: PathBuf,
    db: diagnostics::Database,
    diagnostics: Arc<diagnostics::Diagnostics>,
    cursor: AtomicI64,
    push: push::Hub,
    /// Signalled after each cursor step.
    moved: Notify,
    #[cfg(test)]
    retrying_storage: Notify,
    record_sync: Notify,
    instruction_writer: guidance::Writer,
    archive_io: Mutex<()>,
    instance: i64,
    updates: updates::Updates,
    shutdown: CancellationToken,
    provider: Option<helix_provider::Provider>,
    gmail: Option<helix_gmail::Gmail>,
    profiles: Mutex<Value>,
    login: Mutex<HashMap<String, CancellationToken>>,
    worker: helix_worker::Worker,
    workspaces: workspace::Workspaces,
    remote: remote::Remote,
    /// Chats being rewound. New work waits until the move is done.
    rewinding: Mutex<std::collections::HashSet<String>>,
    /// Cursor of the last rewind. Older clients reload the whole window.
    rewound: AtomicI64,
    extensions: Mutex<helix_extensions::Pool>,
    sign_ins: Arc<helix_extensions::SignIns>,
    power: power::Power,
    wake: Mutex<Value>,
    broker: broker::Broker,
    active: Mutex<HashMap<String, CancellationToken>>,
    jobs: Mutex<HashMap<String, CancellationToken>>,
    tips: tips::Tips,
    documents: documents::Documents,
    snapshots: Mutex<snapshot::Reader>,
    searches: find::Searches,
    schedule: Notify,
    triggers: triggers::Changes,
    dispatch: Notify,
    followup_changed: Notify,
    job_events: waits::Listeners,
    models: Semaphore,
    processes: Semaphore,
    cpu: Semaphore,
    background_processes: Semaphore,
    background_cpu: Semaphore,
    power_lock: tokio::sync::Mutex<()>,
    fixture: bool,
}

impl Service {
    async fn open(root: PathBuf, fixture: bool) -> Result<App> {
        let diagnostics = diagnostics::Diagnostics::new(&root);
        #[cfg(not(test))]
        diagnostics.install();
        let mut db = Connection::open(root.join("history.sqlite3"))?;
        // First-run config sync is independent of schema creation. Always
        // join it before allowing the startup transaction to commit.
        let directory = root.clone();
        let settings = tokio::task::spawn_blocking(move || config::init(&directory));
        let startup = store::init(&mut db, &root);
        settings.await??;
        let startup = startup?;
        let home = guidance::init(&db, &root, fixture || cfg!(feature = "eval"))?;
        let updates = updates::Updates::new(&root, &db, startup)?;
        let shutdown = CancellationToken::new();
        let (provider, gmail, power, profiles) = if !fixture {
            let storage = root.clone();
            let p = tokio::task::spawn_blocking(move || helix_provider::Provider::new(&storage))
                .await??;
            let g = helix_gmail::Gmail::new(&root)?;
            let ps = p.status();
            let gs = json!({"loading":true,"connected":false});
            (
                Some(p),
                Some(g),
                power::Power::new(shutdown.clone()),
                json!({"provider":ps,"gmail":gs}),
            )
        } else {
            #[cfg(any(feature = "fixture", test))]
            {
                (
                    None,
                    None,
                    power::Power::fixture(shutdown.clone()),
                    fixture::profiles(),
                )
            }
            #[cfg(not(any(feature = "fixture", test)))]
            bail!("This build does not contain a test provider")
        };
        #[cfg(any(feature = "fixture", test))]
        let sign_ins = if fixture {
            fixture::sign_ins(&root)
        } else {
            helix_extensions::SignIns::new(&root)
        };
        #[cfg(not(any(feature = "fixture", test)))]
        let sign_ins = helix_extensions::SignIns::new(&root);
        let worker = helix_worker::Worker::with_private_root(&root)?;
        let broker = broker::Broker::restore(&db)?;
        let instance = chrono::Utc::now().timestamp_micros();
        let app = Arc::new(Self {
            root,
            home,
            db: diagnostics::Database::new(db, diagnostics.clone()),
            diagnostics,
            cursor: AtomicI64::new(instance),
            push: push::Hub::default(),
            moved: Notify::new(),
            #[cfg(test)]
            retrying_storage: Notify::new(),
            record_sync: Notify::new(),
            instruction_writer: Default::default(),
            archive_io: Mutex::new(()),
            instance,
            updates,
            shutdown,
            provider,
            gmail,
            profiles: Mutex::new(profiles),
            login: Mutex::default(),
            worker,
            workspaces: workspace::Workspaces::default(),
            remote: remote::Remote::default(),
            rewinding: Default::default(),
            rewound: AtomicI64::new(0),
            extensions: Mutex::default(),
            sign_ins,
            power,
            wake: Mutex::new(json!({"ok":false,"status":"unavailable"})),
            broker,
            active: Mutex::default(),
            jobs: Mutex::default(),
            tips: tips::Tips::default(),
            documents: documents::Documents::default(),
            snapshots: Default::default(),
            searches: find::Searches::default(),
            schedule: Notify::new(),
            triggers: triggers::Changes::default(),
            dispatch: Notify::new(),
            followup_changed: Notify::new(),
            job_events: waits::Listeners::default(),
            models: Semaphore::new(MODELS),
            processes: Semaphore::new(PROCESSES),
            cpu: Semaphore::new(CPU),
            background_processes: Semaphore::new(BACKGROUND_PROCESSES),
            background_cpu: Semaphore::new(BACKGROUND_CPU),
            power_lock: tokio::sync::Mutex::default(),
            fixture,
        });
        if !fixture {
            // A Keychain prompt must not block startup or an update health handshake.
            let service = app.clone();
            tokio::spawn(async move {
                if !service.updates.wait_for_window(&service.shutdown).await {
                    return;
                }
                if let Some(gmail) = &service.gmail {
                    let status = gmail
                        .command("status", json!({}))
                        .await
                        .unwrap_or_else(|err| json!({"connected":false,"notice":err.to_string()}));
                    let mut profiles = service.profiles.lock();
                    if profiles["gmail"]["loading"] == true {
                        profiles["gmail"] = status;
                        service.changed();
                        service.schedule.notify_one();
                        service.triggers.notify();
                    }
                }
            });
        }
        remote::restore(&app).await;
        Ok(app)
    }
    fn changed(&self) {
        self.publish(None);
    }
    fn publish(&self, checkpoint: Option<push::Checkpoint>) {
        self.push.advance(&self.cursor, checkpoint);
        self.moved.notify_waiters();
    }
    #[track_caller]
    fn transaction<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.commit(None, f)
    }
    #[track_caller]
    fn commit<T>(
        &self,
        checkpoint: Option<push::Checkpoint>,
        f: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        let mut db = self.db.lock();
        let _timer = self.diagnostics.transaction();
        let before = db.total_changes();
        let tx = db.transaction()?;
        let inbox = self.job_events.before(&tx)?;
        let result = f(&tx)?;
        let mut signals = vec![];
        let mut sync_records = false;
        if before != tx.total_changes() {
            sync_records = helix_memory::RecordSync::pending(&tx)?;
            if let Some(after) = inbox {
                signals = self.job_events.changed(&tx, after)?;
            }
            let cursor = self.cursor.load(Ordering::Relaxed) + 1;
            tx.prepare_cached("UPDATE event_edits SET cursor=? WHERE cursor=-1")?
                .execute([cursor])?;
            tx.prepare_cached("UPDATE run_edits SET cursor=? WHERE cursor=-1")?
                .execute([cursor])?;
            for kind in ["thread", "project"] {
                tx.prepare_cached("UPDATE list_edits SET cursor=? WHERE kind=? AND cursor=-1")?
                    .execute(params![cursor, kind])?;
            }
        }
        tx.commit()?;
        if sync_records {
            self.record_sync.notify_one();
        }
        if before != db.total_changes() {
            self.publish(checkpoint);
            for signal in signals {
                signal.notify_waiters();
            }
        }
        Ok(result)
    }
    fn release_run(&self, run: &str) {
        if let Some(token) = self.active.lock().get(run) {
            token.cancel();
        }
        self.broker.release(run);
        self.extensions.lock().release(run);
    }

    fn cancel_tasks(&self, run: &str) {
        self.release_run(run);
        // Waiting runs have no active dispatcher to close a parked socket.
        if let Some(provider) = &self.provider {
            provider.finish_run(run);
        }
        let jobs = self.jobs.lock();
        let prefix = format!("{run}:");
        for (key, job) in jobs.iter() {
            if key.starts_with(&prefix) {
                job.cancel();
            }
        }
    }
}

/// Too many open files or connections, or a client that left early.
fn passing(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(
            libc::EMFILE
                | libc::ENFILE
                | libc::ENOBUFS
                | libc::ENOMEM
                | libc::ECONNABORTED
                | libc::EINTR
        )
    )
}

fn main() -> Result<()> {
    // An unattended evaluation must get an error if Keychain needs the user.
    // Keep the guard for the lifetime of this service, including startup polls.
    #[cfg(all(feature = "eval", not(feature = "fixture"), target_os = "macos"))]
    let _no_keychain_ui = std::env::var_os("HELIX_EVAL_NO_KEYCHAIN_UI")
        .map(|_| security_framework::os::macos::keychain::SecKeychain::disable_user_interaction())
        .transpose()?;

    // Keep service data private. User commands set their own creation mask on launch.
    // SAFETY: these pointer-free calls affect only this process. Set the
    // mask and detach the service before creating runtime threads.
    unsafe {
        libc::umask(0o077);
        libc::setsid();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let end = runtime.block_on(serve());
    let window = std::time::Instant::now() + STOP_WINDOW;
    wind_down(
        runtime,
        end.as_ref().map_or(window, |end| end.unwrap_or(window)),
    );
    end.map(|_| ())
}

/// A Keychain prompt can block a thread for as long as nobody answers. Other
/// blocking work gets the rest of the window, or a last second.
fn stop_budget(now: std::time::Instant, end: std::time::Instant) -> Duration {
    end.saturating_duration_since(now)
        .max(Duration::from_secs(1))
}

fn wind_down(runtime: tokio::runtime::Runtime, end: std::time::Instant) {
    runtime.shutdown_timeout(stop_budget(std::time::Instant::now(), end));
}

const STOP_WINDOW: Duration = Duration::from_secs(7);

/// Runs until the service is told to stop. Returns the end of its window for
/// finishing work.
async fn serve() -> Result<Option<std::time::Instant>> {
    let (root, fixture) = ipc::storage()?;
    let Some((listener, _lease)) = ipc::listen(&root)? else {
        return Ok(None);
    };
    #[cfg(all(feature = "eval", not(feature = "fixture")))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--eval-app-server")) {
        app_server_eval::run(&root).await?;
        return Ok(None);
    }
    #[cfg(all(feature = "eval", not(feature = "fixture")))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--eval-visual")) {
        visual::measure(&root).await?;
        return Ok(None);
    }
    let app = Service::open(root.clone(), fixture)
        .await
        .inspect_err(|error| diagnostics::startup_error(&root, "service.open", error))?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let calendar = tokio::spawn(calendar::run(app.clone()));
    tokio::spawn(triggers::run(app.clone()));
    tokio::spawn(updates::monitor(app.clone()));
    tokio::spawn(scratch::monitor(app.clone()));
    tokio::spawn(store::sync_records(app.clone()));
    tokio::spawn(hooks::monitor(app.clone()));
    tokio::spawn(availability::monitor(app.clone()));
    let runtime = tokio::spawn(runtime::dispatch(app.clone()));
    let slots = Arc::new(Semaphore::new(64));
    loop {
        tokio::select! {
            _ = app.shutdown.cancelled() => break,
            _ = terminate.recv() => break,
            _ = interrupt.recv() => break,
            next = listener.accept() => {
                let stream = match next {
                    Ok((stream, _)) => stream,
                    // These pass, and running tasks go on. After any other
                    // error launchd starts the service again.
                    Err(error) if passing(&error) => {
                        app.diagnostics.error("socket.accept", &error.into());
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                    Err(error) => {
                        let error = error.into();
                        app.diagnostics.error("socket.accept", &error);
                        return Err(error);
                    }
                };
                if !ipc::authorized(&stream, app.fixture) {
                    continue;
                }
                let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                let app = app.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Err(error) = ipc::serve(app.clone(), stream).await {
                        app.diagnostics.transport(&error);
                    }
                });
            }
        }
    }
    app.shutdown.cancel();
    drop(listener);
    let end = std::time::Instant::now() + STOP_WINDOW;
    let work = async {
        let _ = tokio::join!(calendar, runtime);
        // Once the dispatcher exits, shutdown is the sole consumer of the
        // permit left by each run or job after removing its active entry.
        while !app.active.lock().is_empty() || !app.jobs.lock().is_empty() {
            app.dispatch.notified().await;
        }
        git::settle().await;
        let extensions = std::mem::take(&mut *app.extensions.lock());
        extensions.shutdown().await;
    };
    // A renewed MCP sign-in is lost if its new refresh token is not stored.
    let _ = tokio::time::timeout(STOP_WINDOW, async {
        tokio::join!(work, app.sign_ins.settle())
    })
    .await;
    Ok(Some(end))
}
#[cfg(test)]
mod attacks;
#[cfg(test)]
mod tests;
