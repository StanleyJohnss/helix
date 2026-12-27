//! Only a user interface command can authorize install. The monitor can stage bytes,
//! never restart the app. Dispatch pauses at durable boundaries while draining.
use crate::*;
use helix_updater::Updater;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use tokio::time::Instant;

struct Contact {
    connections: usize,
    last_seen: Instant,
    waiting_for_idle: bool,
}

pub struct Updates {
    engine: Option<Updater>,
    error: Option<String>,
    requested: AtomicBool,
    contact: Mutex<Contact>,
    recheck: Notify,
    switching: AtomicBool,
    busy: AtomicUsize,
    installing: tokio::sync::Mutex<()>,
    check: Notify,
    activated: CancellationToken,
    startup: Mutex<Option<store::Startup>>,
}

pub struct Activity<'a>(&'a Updates);
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if self.0.busy.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.recheck_deferred();
        }
    }
}

/// A quiet push connection is still a live interface. Give the last one a
/// reconnect window before unblocking dispatch after a deferred restart.
pub struct Interface<'a>(&'a Updates);
impl Drop for Interface<'_> {
    fn drop(&mut self) {
        let mut contact = self.0.contact.lock();
        contact.connections -= 1;
        if contact.connections == 0 {
            contact.last_seen = Instant::now();
            self.0.recheck_deferred();
        }
    }
}

impl Updates {
    pub fn new(root: &Path, db: &Connection, startup: store::Startup) -> Result<Self> {
        let init = Updater::new(root);
        let activated = CancellationToken::new();
        let pending = std::env::var("HELIX_UPDATE_PENDING").as_deref() == Ok("1");
        if !pending {
            startup.commit(db, root)?;
            activated.cancel();
        }
        let error = init.as_ref().err().map(|e| e.to_string());
        Ok(Self {
            engine: init.ok(),
            error,
            requested: AtomicBool::default(),
            contact: Mutex::new(Contact {
                connections: 0,
                last_seen: Instant::now(),
                waiting_for_idle: false,
            }),
            recheck: Notify::new(),
            switching: AtomicBool::default(),
            busy: AtomicUsize::default(),
            installing: tokio::sync::Mutex::default(),
            check: Notify::new(),
            activated,
            startup: Mutex::new(pending.then_some(startup)),
        })
    }
    pub fn draining(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
    pub fn restarting(&self) -> bool {
        self.switching.load(Ordering::Acquire)
    }
    pub fn activity(&self) -> Result<Activity<'_>> {
        self.busy.fetch_add(1, Ordering::AcqRel);
        let guard = Activity(self);
        ensure!(!self.restarting(), "Helix is restarting to update.");
        Ok(guard)
    }
    pub fn interface(&self) -> Interface<'_> {
        self.contact.lock().connections += 1;
        Interface(self)
    }

    pub fn recheck_deferred(&self) {
        if self.draining() {
            self.recheck.notify_one();
        }
    }

    fn defer(&self) -> Value {
        // Arm exactly one retry per blocked request. A hook reacting to a
        // cursor change must not cause another cursor change when it exits.
        let mut contact = self.contact.lock();
        if !contact.waiting_for_idle {
            contact.waiting_for_idle = true;
            self.recheck.notify_one();
        }
        drop(contact);
        self.state()
    }

    fn busy(&self, app: &App) -> bool {
        self.busy.load(Ordering::Acquire) > 0
            || !app.active.lock().is_empty()
            || !app.jobs.lock().is_empty()
    }

    fn deadline(&self) -> Option<Instant> {
        let contact = self.contact.lock();
        (self.draining() && !self.restarting() && contact.connections == 0)
            .then_some(contact.last_seen + Duration::from_secs(16))
    }

    fn cancel(&self, app: &App) {
        self.requested.store(false, Ordering::Release);
        self.contact.lock().waiting_for_idle = false;
        self.recheck.notify_one();
        app.changed();
        app.dispatch.notify_one();
        app.triggers.notify();
    }

    pub fn state(&self) -> Value {
        let Some(updater) = &self.engine else {
            return json!({"status":"error","message":self.error});
        };
        let mut v = updater.status();
        let status = if self.restarting() {
            "installing"
        } else if self.draining() {
            "deferred"
        } else {
            match s(&v["state"]) {
                "preparing" => "downloading",
                "restarting" => "installing",
                name => name,
            }
        };
        v["status"] = json!(status);
        if v["error"].is_string() {
            v["message"] = v["error"].clone();
        }
        if self.draining() && !self.restarting() {
            v["message"] = json!("Helix will restart when the current work is safe to pause.");
        }
        v
    }
    pub async fn wait_for_window(&self, stop: &CancellationToken) -> bool {
        tokio::select! {
            _ = self.activated.cancelled() => true,
            _ = stop.cancelled() => false,
        }
    }

    pub fn healthy(&self, app: &Service, ui: u32) -> Result<()> {
        let mut startup = self.startup.lock();
        if self.activated.is_cancelled() {
            return Ok(());
        }
        let root = &app.root;
        let engine = self
            .engine
            .as_ref()
            .context("Replacement could not verify its update channel")?;
        let build = engine.status()["build"]
            .as_i64()
            .context("Missing replacement build")?;
        let marker = root.join(format!("update-ready-{build}"));
        let temp = root.join(format!("health-{}", uuid()));
        std::fs::write(&temp, format!("{ui}\n{}\n", std::process::id()))?;
        if let Some(history) = startup.as_ref() {
            if let Err(error) = history.commit(&app.db.lock(), root) {
                let _ = std::fs::remove_file(temp);
                return Err(error);
            }
            *startup = None;
        }
        std::fs::rename(temp, marker)?;
        self.activated.cancel();
        Ok(())
    }
    pub async fn command(&self, app: &App, op: &str) -> Result<Value> {
        let _guard = self.installing.lock().await;
        let updater = self
            .engine
            .as_ref()
            .context("This copy cannot update in place.")?;
        match op {
            "check" => {
                ensure!(!self.draining(), "An update is already pending.");
                self.check.notify_one();
                return Ok(json!({"status":"checking"}));
            }
            "cancel" => {
                ensure!(!self.restarting(), "The installer is already running.");
                self.cancel(app);
            }
            "install" => {
                ensure!(
                    updater.status()["state"] == "ready",
                    "No verified update is ready."
                );
                self.requested.store(true, Ordering::Release);
                app.job_events.wake_for_update();
                self.contact.lock().last_seen = Instant::now();
                self.recheck.notify_one();
                app.changed();
                app.triggers.notify();
            }
            "poll" => {
                self.contact.lock().last_seen = Instant::now();
            }
            _ => bail!("Unknown update action"),
        }
        if !self.draining() || self.restarting() {
            return Ok(self.state());
        }
        {
            let db = app.db.lock();
            if self.busy(app) {
                return Ok(self.defer());
            }
            if find(
                &db,
                "SELECT id FROM runs WHERE status='running' LIMIT 1",
                [],
            )?
            .is_some()
            {
                return Ok(self.state());
            }
            // Close admission before releasing the writer lock, including OAuth and job control.
            self.switching.store(true, Ordering::Release);
            if self.busy.load(Ordering::Acquire) > 0 {
                self.switching.store(false, Ordering::Release);
                return Ok(self.defer());
            }
        }
        if let Err(e) = updater.install().await {
            self.switching.store(false, Ordering::Release);
            self.cancel(app);
            return Err(e);
        }
        app.changed();
        Ok(self.state())
    }

    async fn next_check(&self, app: &App, feed: &Notify, interval: Duration) -> bool {
        let next = tokio::time::sleep(interval);
        tokio::pin!(next);
        loop {
            let paused = self.draining();
            let disconnected = async {
                match self.deadline() {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = app.shutdown.cancelled() => return false,
                _ = self.check.notified() => return true,
                _ = feed.notified(), if !paused => return false,
                _ = &mut next, if !paused => return false,
                _ = self.recheck.notified() => {
                    // The final activity can finish after its database change.
                    // Wake the interface to retry through the normal snapshot
                    // request, which sends the install acknowledgment before exit.
                    if self.draining() && !self.restarting() && !self.busy(app)
                        && std::mem::take(&mut self.contact.lock().waiting_for_idle)
                    {
                        app.changed();
                    }
                }
                _ = disconnected => {
                    // A snapshot or reconnect may have renewed the lease.
                    let _guard = self.installing.lock().await;
                    if self.deadline().is_some_and(|due| due <= Instant::now()) {
                        self.cancel(app);
                    }
                }
            }
        }
    }
}

fn watch_feed(path: &Path, changed: Arc<Notify>) -> Option<triggers::fsevents::Stream> {
    // Coalesce the ZIP write and atomic manifest replacement in the native stream.
    triggers::fsevents::Stream::with_latency(path.to_str()?, Duration::from_millis(50), move || {
        changed.notify_one();
    })
}

pub async fn monitor(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    let updates = &app.updates;
    let Some(engine) = &updates.engine else {
        return;
    };
    // Register before reading the manifest so a concurrent write isn't lost.
    let feed = Arc::new(Notify::new());
    let local = engine.local_feed();
    let mut events = None;
    let mut force = false;
    while !app.shutdown.is_cancelled() {
        if events.is_none() {
            events = local.and_then(|path| watch_feed(path, feed.clone()));
        }
        if !updates.draining() {
            let mut status = engine.subscribe();
            let check = async {
                if force {
                    engine.refresh().await
                } else {
                    engine.poll().await
                }
            };
            tokio::pin!(check);
            loop {
                tokio::select! {
                    _ = app.shutdown.cancelled() => return,
                    _ = &mut check => {
                        // Synchronous checks can finish in the same turn as
                        // the last write. An explicit check also clears the
                        // interface's pending state on an unchanged feed.
                        if force || status.has_changed().unwrap_or(false) {
                            app.changed();
                        }
                        break;
                    }
                    Ok(()) = status.changed() => app.changed(),
                }
            }
        }
        let interval = if local.is_some() && events.is_none() {
            // Preserve discovery and retry if macOS refused the stream.
            Duration::from_secs(7)
        } else {
            // HTTPS checks and reconciliation after missed file system events.
            Duration::from_secs(3600)
        };
        force = updates.next_check(&app, &feed, interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn staging_a_first_local_build_wakes_an_idle_monitor() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let feed = tmp.path().canonicalize()?.join("Updates");
        let changed = Arc::new(Notify::new());
        let _stream = watch_feed(&feed, changed.clone()).context("No feed event stream")?;
        std::fs::create_dir(&feed)?;
        std::fs::write(feed.join("next"), b"{}")?;
        std::fs::rename(feed.join("next"), feed.join("latest.json"))?;
        tokio::time::timeout(Duration::from_secs(30), changed.notified()).await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_deferred_restart_wakes_the_interface_after_the_last_activity() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let updates = &app.updates;
        let _interface = updates.interface();
        let first = updates.activity()?;
        let last = updates.activity()?;
        updates.requested.store(true, Ordering::Release);
        updates.defer();
        let cursor = app.cursor.load(Ordering::Acquire);
        let feed = Notify::new();
        let next = updates.next_check(&app, &feed, Duration::from_secs(3600));
        tokio::pin!(next);
        drop(first);
        assert!(futures_util::poll!(&mut next).is_pending());
        assert_eq!(app.cursor.load(Ordering::Acquire), cursor);
        drop(last);
        assert!(futures_util::poll!(&mut next).is_pending());
        assert_eq!(app.cursor.load(Ordering::Acquire), cursor + 1);
        drop(updates.activity()?);
        assert!(futures_util::poll!(&mut next).is_pending());
        assert_eq!(app.cursor.load(Ordering::Acquire), cursor + 1);
        assert!(updates.draining() && !updates.restarting());
        Ok(())
    }

    #[tokio::test]
    async fn only_a_disconnected_interface_times_out_a_deferred_restart() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = Service::open(tmp.path().canonicalize()?, true).await?;
        let updates = &app.updates;
        updates.requested.store(true, Ordering::Release);
        let first = updates.interface();
        let second = updates.interface();
        drop(first);
        assert!(updates.deadline().is_none());
        drop(second);
        assert!(updates.deadline().is_some_and(|when| when > Instant::now()));
        let reconnected = updates.interface();
        assert!(updates.deadline().is_none());
        drop(reconnected);
        updates.contact.lock().last_seen -= Duration::from_secs(60);
        let feed = Notify::new();
        feed.notify_one();
        // The feed notice remains pending across the pause. Expiring the
        // disconnected interface resumes dispatch and delivers that notice.
        let force = tokio::time::timeout(
            Duration::from_secs(5),
            updates.next_check(&app, &feed, Duration::from_secs(3600)),
        )
        .await?;
        assert!(!force && !updates.draining());
        Ok(())
    }
}
