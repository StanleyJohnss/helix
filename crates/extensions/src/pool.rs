use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as MapLock},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::{
    sync::{Mutex, Notify, OwnedMutexGuard, Semaphore, SemaphorePermit, watch},
    task::JoinSet,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{config::Directory, lock_map, mcp::Session, oauth::SignIns, wire::expired};

type ServerSlot = Arc<Mutex<Option<Session>>>;
type ServerKey = (PathBuf, String);
const NO_RESERVATION: &str = "The MCP session reservation ended";

/// Owned by the service. One run may use Code Mode in several working folders.
/// Closing a run never holds the service's database lock across an await.
#[derive(Default)]
pub struct Pool {
    runs: HashMap<(String, PathBuf), Arc<RunSessions>>,
    projects: Arc<Projects>,
    closing: JoinSet<()>,
    draining: HashMap<PathBuf, watch::Sender<()>>,
}

impl Pool {
    pub fn for_run(&mut self, run: &str, root: &Path, cwd: &Path) -> Arc<RunSessions> {
        self.for_run_with_home(run, root, cwd, &root.join(".helix"))
    }

    pub fn for_run_with_home(
        &mut self,
        run: &str,
        root: &Path,
        cwd: &Path,
        home: &Path,
    ) -> Arc<RunSessions> {
        // The idle monitor stays in this set until shutdown.
        if self.closing.is_empty() {
            self.closing.spawn(self.projects.clone().monitor());
        }
        let key = (run.to_owned(), cwd.to_owned());
        if self
            .runs
            .get(&key)
            .is_some_and(|s| s.root != root || s.home != home)
        {
            self.release(run);
        }
        self.runs
            .entry(key)
            .or_insert_with(|| {
                Arc::new(RunSessions {
                    id: run.to_owned(),
                    root: root.to_owned(),
                    home: home.to_owned(),
                    cwd: cwd.to_owned(),
                    projects: self.projects.clone(),
                    queues: Mutex::default(),
                    closed: CancellationToken::new(),
                })
            })
            .clone()
    }

    pub fn release(&mut self, run: &str) {
        self.release_matching(|owner, _| owner == Some(run));
    }

    /// Detach every server in a canonical working folder. Wait outside the
    /// pool lock for exit handlers to finish before deleting the fork.
    pub fn release_project(&mut self, cwd: &Path) -> impl Future<Output = ()> + Send + use<> {
        let closing = self.drain_project(cwd);
        async move {
            if let Some(closing) = closing {
                closing.await;
            }
        }
    }

    /// Close every session of a user server, whose name no project can take.
    /// Called after a sign-out, so calls in progress are already ending.
    pub fn release_server(&mut self, name: &str) -> impl Future<Output = ()> + Send + use<> {
        let mut retired = Vec::new();
        for ((cwd, _), server) in lock_map(&self.projects.servers)
            .iter_mut()
            .filter(|((_, server), _)| server == name)
        {
            retired.extend(server.sessions.drain().map(|(_, slot)| (cwd.clone(), slot)));
        }
        let (done, closed) = watch::channel(());
        self.retire(retired, Some(closed));
        async move { done.closed().await }
    }

    /// None means the folder can be replaced under the caller's current lock.
    /// After an asynchronous shutdown the caller must check for new runs again.
    pub fn drain_project(&mut self, cwd: &Path) -> Option<impl Future<Output = ()> + Send + use<>> {
        self.release_matching(|_, path| path == cwd);
        let pending = self.draining.get(cwd)?.clone();
        Some(async move { pending.closed().await })
    }

    pub async fn shutdown(mut self) {
        self.release_matching(|_, _| true);
        self.projects.stop.cancel();
        while self.closing.join_next().await.is_some() {}
    }

    fn release_matching(&mut self, matches: impl Fn(Option<&str>, &Path) -> bool) {
        while self.closing.try_join_next().is_some() {}
        self.draining.retain(|_, pending| !pending.is_closed());
        for (_, sessions) in self.runs.extract_if(|(id, cwd), _| matches(Some(id), cwd)) {
            sessions.closed.cancel();
        }
        // Use the resolved directory of each actual server. A link supplied
        // to for_run can point at different folders on subsequent requests.
        let mut retired = Vec::new();
        for ((cwd, _), server) in lock_map(&self.projects.servers).iter_mut() {
            for (_, slot) in server
                .sessions
                .extract_if(|owner, _| matches(owner.as_deref(), cwd))
            {
                retired.push((cwd.clone(), slot));
            }
        }
        self.retire(retired, None);
    }

    fn retire(&mut self, retired: Vec<(PathBuf, ServerSlot)>, done: Option<watch::Receiver<()>>) {
        for (cwd, slot) in retired {
            let done = done.clone();
            // Each closing task holds a receiver. Discard also waits for
            // run-scoped servers already shutting down after release(run).
            let active = self
                .draining
                .entry(cwd)
                .or_insert_with(|| watch::channel(()).0)
                .subscribe();
            self.closing.spawn(async move {
                let _active = (active, done);
                let _ = close(slot).await;
            });
        }
        self.projects.changed.notify_one();
    }
}

async fn close(slot: ServerSlot) -> Result<()> {
    if let Some(session) = slot.lock().await.take() {
        session.close(true).await?;
    }
    Ok(())
}

#[derive(Default)]
struct ServerSessions {
    // Admission orders configuration changes and persistent calls. Never
    // hold this lock while waiting for an unrelated command to finish.
    admission: Arc<Mutex<()>>,
    configuration: Option<String>,
    // None is the project session. Named entries belong to individual runs.
    sessions: HashMap<Option<String>, ServerSlot>,
}

#[derive(Default)]
struct Projects {
    // Only map access is synchronous. Process I/O and queueing use per-server locks.
    servers: MapLock<HashMap<ServerKey, ServerSessions>>,
    changed: Notify,
    stop: CancellationToken,
}

impl Projects {
    async fn monitor(self: Arc<Self>) {
        let mut closing = JoinSet::new();
        loop {
            let mut next: Option<Instant> = None;
            let now = Instant::now();
            lock_map(&self.servers).retain(|_, server| {
                if let Some(slot) = server.sessions.get(&None)
                    && let Ok(mut idle) = slot.clone().try_lock_owned()
                    && let Some(at) = idle.as_ref().and_then(|s| s.idle_until)
                {
                    if at <= now {
                        // Hold the slot until the old process releases its index.
                        closing.spawn(async move {
                            if let Some(expired) = idle.take() {
                                let _ = expired.close(true).await;
                            }
                        });
                    } else {
                        next = Some(next.map_or(at, |other| other.min(at)));
                    }
                }
                server.sessions.retain(|_, slot| {
                    Arc::get_mut(slot).is_none_or(|slot| slot.get_mut().is_some())
                });
                !server.sessions.is_empty() || Arc::strong_count(&server.admission) > 1
            });
            tokio::select! {
                _ = self.stop.cancelled() => break,
                _ = self.changed.notified() => (),
                _ = expired(next) => (),
                Some(_) = closing.join_next(), if !closing.is_empty() => (),
            }
        }
        while closing.join_next().await.is_some() {}
    }
}

pub struct RunSessions {
    id: String,
    root: PathBuf,
    pub(super) home: PathBuf,
    cwd: PathBuf,
    queues: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    projects: Arc<Projects>,
    closed: CancellationToken,
}

impl RunSessions {
    pub async fn execute(
        &self,
        args: Value,
        cancel: CancellationToken,
        stderr: &Path,
        slots: &Semaphore,
    ) -> Result<Value> {
        self.run(args, cancel, stderr, slots, None).await
    }

    /// Requests to the user's own HTTP servers carry the owner's sign-ins.
    pub async fn execute_signed_in(
        &self,
        args: Value,
        cancel: CancellationToken,
        stderr: &Path,
        slots: &Semaphore,
        sign_ins: &Arc<SignIns>,
    ) -> Result<Value> {
        self.run(args, cancel, stderr, slots, Some(sign_ins)).await
    }

    async fn run(
        &self,
        args: Value,
        cancel: CancellationToken,
        stderr: &Path,
        slots: &Semaphore,
        sign_ins: Option<&Arc<SignIns>>,
    ) -> Result<Value> {
        let operation = cancel.child_token();
        let request = super::request(
            &self.root,
            &self.cwd,
            args,
            operation.clone(),
            Some(stderr),
            Some(slots),
            Some((self, sign_ins)),
        );
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = self.closed.cancelled() => {
                // Give an in-flight request a chance to send notifications/cancelled.
                operation.cancel();
                request.await
            }
            result = &mut request => result,
        }
    }

    pub(super) async fn reserve(&self, name: &str) -> Reservation<'_> {
        // Enter the run's FIFO before resolving paths on a blocking thread.
        // Otherwise concurrent filesystem tasks could reorder two calls.
        let queue = self
            .queues
            .lock()
            .await
            .entry(name.to_owned())
            .or_default()
            .clone();
        Reservation {
            owner: self,
            key: (self.cwd.clone(), name.to_owned()),
            _order: queue.lock_owned().await,
            admission: None,
        }
    }
}

pub(super) struct Reservation<'a> {
    owner: &'a RunSessions,
    key: ServerKey,
    _order: OwnedMutexGuard<()>,
    admission: Option<OwnedMutexGuard<()>>,
}

impl Reservation<'_> {
    pub(super) async fn enter(
        &mut self,
        permit: &mut Option<SemaphorePermit<'_>>,
    ) -> Result<Directory> {
        let root = self.owner.root.clone();
        let cwd = self.owner.cwd.clone();
        let directory = tokio::task::spawn_blocking(move || Directory::new(&root, &cwd)).await??;
        self.key.0 = directory.cwd.clone();
        let admission = {
            let mut projects = lock_map(&self.owner.projects.servers);
            ensure!(
                !self.owner.closed.is_cancelled(),
                "Extension request cancelled"
            );
            projects
                .entry(self.key.clone())
                .or_default()
                .admission
                .clone()
        };
        self.admission = Some(match admission.clone().try_lock_owned() {
            Ok(guard) => guard,
            Err(_) => {
                // Another run got here while this call was waiting on its
                // command budget. Leave that budget free for other servers.
                permit.take();
                admission.lock_owned().await
            }
        });
        Ok(directory)
    }

    pub(super) fn leave(&mut self) {
        self.admission.take();
        self.owner.projects.changed.notify_one();
    }

    /// An observed configuration change retires every session for this
    /// server. Restoring an earlier config must never resurrect old state.
    /// Return true if the caller must reread the configuration after waiting.
    pub(super) async fn configure(
        &self,
        version: Option<String>,
        permit: &mut Option<SemaphorePermit<'_>>,
    ) -> Result<bool> {
        let stale: Vec<_> = {
            let mut servers = lock_map(&self.owner.projects.servers);
            let server = servers.get_mut(&self.key).context(NO_RESERVATION)?;
            if server.configuration == version {
                return Ok(false);
            }
            if server.sessions.is_empty() {
                server.configuration = version;
                return Ok(false);
            }
            server.sessions.values().cloned().collect()
        };
        // Another run may still be using the old configuration.
        permit.take();
        // Leave the entries visible to shutdown until all processes exit.
        for slot in stale {
            close(slot).await?;
        }
        let mut servers = lock_map(&self.owner.projects.servers);
        let server = servers.get_mut(&self.key).context(NO_RESERVATION)?;
        server.sessions.clear();
        server.configuration = version;
        Ok(true)
    }

    pub(super) async fn select(
        &mut self,
        persistent: bool,
    ) -> Result<OwnedMutexGuard<Option<Session>>> {
        let slot = {
            let mut servers = lock_map(&self.owner.projects.servers);
            ensure!(
                !self.owner.closed.is_cancelled(),
                "Extension request cancelled"
            );
            let owner = (!persistent).then(|| self.owner.id.clone());
            servers
                .get_mut(&self.key)
                .context(NO_RESERVATION)?
                .sessions
                .entry(owner)
                .or_default()
                .clone()
        };
        let session = slot.lock_owned().await;
        if !persistent {
            // Independent run sessions need not wait on each other's I/O.
            self.admission.take();
        }
        Ok(session)
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.leave();
    }
}
