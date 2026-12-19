//! Only a user interface command can authorize install. The monitor can stage bytes,
//! never restart the app. Dispatch pauses at durable boundaries while draining.
use crate::*;
use helix_updater::Updater;
use std::sync::atomic::{AtomicBool, AtomicUsize};

pub struct Updates {
    engine: Option<Updater>,
    error: Option<String>,
    requested: AtomicBool,
    last_poll: AtomicI64,
    switching: AtomicBool,
    busy: AtomicUsize,
    installing: tokio::sync::Mutex<()>,
    check: Notify,
    activated: CancellationToken,
    startup: Mutex<Option<store::Startup>>,
}

pub struct Activity<'a>(&'a AtomicUsize);
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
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
            last_poll: AtomicI64::new(now()),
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
        let guard = Activity(&self.busy);
        ensure!(!self.restarting(), "Helix is restarting to update.");
        Ok(guard)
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
                self.requested.store(false, Ordering::Release);
                app.changed();
                app.dispatch.notify_one();
            }
            "install" => {
                ensure!(
                    updater.status()["state"] == "ready",
                    "No verified update is ready."
                );
                self.requested.store(true, Ordering::Release);
                self.last_poll.store(now(), Ordering::Release);
                app.changed();
            }
            "poll" => {
                self.last_poll.store(now(), Ordering::Release);
            }
            _ => bail!("Unknown update action"),
        }
        if !self.draining() || self.restarting() {
            return Ok(self.state());
        }
        {
            let db = app.db.lock();
            if !app.active.lock().is_empty()
                || !app.jobs.lock().is_empty()
                || find(
                    &db,
                    "SELECT id FROM runs WHERE status='running' LIMIT 1",
                    [],
                )?
                .is_some()
                || self.busy.load(Ordering::Acquire) > 0
            {
                return Ok(self.state());
            }
            // Close admission before releasing the writer lock, including OAuth and job control.
            self.switching.store(true, Ordering::Release);
            if self.busy.load(Ordering::Acquire) > 0 {
                self.switching.store(false, Ordering::Release);
                return Ok(self.state());
            }
        }
        if let Err(e) = updater.install().await {
            self.switching.store(false, Ordering::Release);
            self.requested.store(false, Ordering::Release);
            app.changed();
            app.dispatch.notify_one();
            return Err(e);
        }
        app.changed();
        Ok(self.state())
    }
}

pub async fn monitor(app: App) {
    if !app.updates.wait_for_window(&app.shutdown).await {
        return;
    }
    let updates = &app.updates;
    let Some(engine) = &updates.engine else {
        return;
    };
    let mut force = false;
    loop {
        if app.shutdown.is_cancelled() {
            return;
        }
        if !updates.draining() {
            let before = engine.status();
            let check = async {
                if force {
                    engine.refresh().await
                } else {
                    engine.poll().await
                }
            };
            tokio::pin!(check);
            let mut shown = before.clone();
            loop {
                tokio::select! {
                    _ = app.shutdown.cancelled() => return,
                    _ = &mut check => break,
                    _ = tokio::time::sleep(Duration::from_millis(150)) => {
                        let current = engine.status();
                        if current != shown {
                            app.changed();
                            shown = current;
                        }
                    }
                }
            }
            if force || engine.status() != shown || engine.status() != before {
                app.changed();
            }
        } else if !updates.restarting()
            && now().abs_diff(updates.last_poll.load(Ordering::Acquire)) > 15
        {
            // Quitting the interface while busy must not freeze work indefinitely.
            let _ = updates.command(&app, "cancel").await;
        }
        force = tokio::select! {
            _ = app.shutdown.cancelled() => return,
            _ = updates.check.notified() => true,
            _ = tokio::time::sleep(Duration::from_secs(7)) => false,
        };
    }
}
