use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use serde_json::Value;
use tokio::{
    sync::{Mutex, OwnedMutexGuard, Semaphore},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::mcp::Session;

/// Owned by the service. A run keeps its sessions while waiting or paused.
/// Closing a run never holds the service's database lock across an await.
#[derive(Default)]
pub struct Pool {
    runs: HashMap<String, Arc<RunSessions>>,
    closing: JoinSet<()>,
}

impl Pool {
    pub fn for_run(&mut self, run: &str, root: &Path, cwd: &Path) -> Arc<RunSessions> {
        if self
            .runs
            .get(run)
            .is_some_and(|s| s.root != root || s.cwd != cwd)
        {
            self.release(run);
        }
        self.runs
            .entry(run.to_owned())
            .or_insert_with(|| Arc::new(RunSessions::new(root, cwd)))
            .clone()
    }

    pub fn release(&mut self, run: &str) {
        while self.closing.try_join_next().is_some() {}
        if let Some(sessions) = self.runs.remove(run) {
            sessions.closed.cancel();
            self.closing.spawn(async move { sessions.close().await });
        }
    }

    pub async fn shutdown(mut self) {
        for sessions in self.runs.into_values() {
            sessions.closed.cancel();
            self.closing.spawn(async move { sessions.close().await });
        }
        while self.closing.join_next().await.is_some() {}
    }
}

type ServerSlot = Arc<Mutex<Option<Session>>>;

pub struct RunSessions {
    root: PathBuf,
    cwd: PathBuf,
    servers: Mutex<HashMap<String, ServerSlot>>,
    closed: CancellationToken,
}

impl RunSessions {
    fn new(root: &Path, cwd: &Path) -> Self {
        Self {
            root: root.to_owned(),
            cwd: cwd.to_owned(),
            servers: Mutex::default(),
            closed: CancellationToken::new(),
        }
    }

    pub async fn execute(
        &self,
        args: Value,
        cancel: CancellationToken,
        stderr: &Path,
        slots: &Semaphore,
    ) -> Result<Value> {
        let operation = cancel.child_token();
        let request = super::request(
            &self.root,
            &self.cwd,
            args,
            operation.clone(),
            Some(stderr),
            Some(slots),
            Some(self),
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

    pub(super) async fn acquire(&self, name: &str) -> OwnedMutexGuard<Option<Session>> {
        let slot = self
            .servers
            .lock()
            .await
            .entry(name.to_owned())
            .or_default()
            .clone();
        slot.lock_owned().await
    }

    async fn close(&self) {
        let mut closing = JoinSet::new();
        for (_, slot) in self.servers.lock().await.drain() {
            closing.spawn(async move {
                if let Some(session) = slot.lock().await.take() {
                    let _ = session.close(true).await;
                }
            });
        }
        while closing.join_next().await.is_some() {}
    }
}
