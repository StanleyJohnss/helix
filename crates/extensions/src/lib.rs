//! User and project skills and MCP servers for the current working directory.

#[cfg(test)]
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

mod config;
mod http;
mod mcp;
pub mod oauth;
mod pool;
mod wire;

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result, ensure};
use oauth::Authorization;
pub use oauth::SignIns;
pub use pool::{Pool, RunSessions};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{OwnedMutexGuard, Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;

// These locks guard the registries, never an in-progress call or a Keychain
// write. Keep each entry after an unwind so the next request and shutdown
// still see the same session slots, sign-in epochs and renewal queues.
fn lock_map<K, V>(map: &Mutex<HashMap<K, V>>) -> MutexGuard<'_, HashMap<K, V>> {
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn help() -> Value {
    json!({
        "operations": [
            {"op":"catalog"},
            {"op":"skill","name":"from catalog","version":"from catalog","path":"optional text file in references/, assets/ or scripts/"},
            {"op":"tools","server":"from catalog"},
            {"op":"schema","server":"server name","tool":"tool name"},
            {"op":"call","server":"server name","tool":"tool name","version":"optional tool version from tools or schema","arguments":{}}
        ],
        "skills":"Project skills in .helix/skills override user skills in ~/.helix/skills with the same name. Omit path to read SKILL.md.",
        "sessions":"Each run shares a session with Code Mode. With persistent:true in mcp.json, runs and agents in the same canonical working directory share that server's state. Forks have separate sessions. The catalog shows idle_timeout_secs (default 1800). Calls to one session run in order.",
        "recovery":"Configuration and tool schemas are checked before each operation. Persistent servers restart on changes or loss of connection. Cancellation targets the current request. Check its outcome before retrying.",
        "scope":"User and project skills and MCP servers over stdio or HTTP. Tools may write files or perform external actions. Follow the user's instructions."
    })
}

/// Metadata only. Listing extensions never starts an executable.
pub fn catalog(root: &Path, cwd: &Path) -> Result<Value> {
    config::Directory::new(root, cwd)?.catalog(&root.join(".helix"))
}

/// Catalog skills with their load problems, for the interface.
pub fn skills(root: &Path, cwd: Option<&Path>, home: &Path) -> Result<(Vec<Value>, Vec<String>)> {
    match cwd {
        Some(cwd) => config::Directory::new(root, cwd)?,
        None => config::Directory::unbound(root, home)?,
    }
    .skills(home)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Catalog,
    Skill {
        name: String,
        version: String,
        path: Option<String>,
    },
    Tools {
        server: String,
    },
    Schema {
        server: String,
        tool: String,
    },
    Call {
        server: String,
        tool: String,
        version: Option<String>,
        arguments: Option<Value>,
    },
}

/// Standalone one-shot request. The service uses [Pool] to retain run state.
pub async fn execute(
    root: &Path,
    cwd: &Path,
    args: Value,
    cancel: CancellationToken,
) -> Result<Value> {
    request(root, cwd, args, cancel, None, None, None).await
}

/// Save stderr from a local server in the caller's output spool. Only a stdio
/// request creates the file. Its contents are separate from protocol messages.
pub async fn execute_with_stderr(
    root: &Path,
    cwd: &Path,
    args: Value,
    cancel: CancellationToken,
    stderr: &Path,
) -> Result<Value> {
    request(root, cwd, args, cancel, Some(stderr), None, None).await
}

/// Charge a process slot only after resolving the requested transport.
pub async fn execute_with_slots(
    root: &Path,
    cwd: &Path,
    args: Value,
    cancel: CancellationToken,
    stderr: &Path,
    slots: &Semaphore,
) -> Result<Value> {
    request(root, cwd, args, cancel, Some(stderr), Some(slots), None).await
}

async fn request(
    root: &Path,
    cwd: &Path,
    args: Value,
    cancel: CancellationToken,
    stderr: Option<&Path>,
    slots: Option<&Semaphore>,
    service: Option<(&RunSessions, Option<&Arc<SignIns>>)>,
) -> Result<Value> {
    let (sessions, sign_ins) = service.unzip();
    ensure!(!cancel.is_cancelled(), "Extension request cancelled");
    let request: Request = serde_json::from_value(args).map_err(|_| {
        anyhow::anyhow!("Invalid extension request. Check the operation and fields.")
    })?;
    let name = match request {
        Request::Catalog => {
            return local(root, cwd, sessions, cancel, |dir, home| dir.catalog(home)).await;
        }
        Request::Skill {
            name,
            version,
            path,
        } => {
            return local(root, cwd, sessions, cancel, move |dir, home| {
                dir.skill(home, &name, &version, path.as_deref())
            })
            .await;
        }
        Request::Tools { ref server }
        | Request::Schema { ref server, .. }
        | Request::Call { ref server, .. } => server,
    };
    let mut prepared = tokio::select! {
        biased;
        _ = cancel.cancelled() => anyhow::bail!("Extension request cancelled"),
        result = prepare(root, cwd, name, slots, sessions) => result?,
    };
    let server = &prepared.server;
    let authorization = match sign_ins.flatten() {
        Some(_) if server.project_defined() => Authorization::Project,
        Some(sign_ins) if server.url.is_some() && !server.own_authorization() => {
            Authorization::User(sign_ins.access(name))
        }
        _ => Authorization::None,
    };
    let name = name.to_owned();
    let operation = cancel.child_token();
    let run = mcp::run(
        &prepared.directory,
        server,
        request,
        operation.clone(),
        stderr,
        prepared.session.as_deref_mut(),
        &authorization,
    );
    let Authorization::User(access) = &authorization else {
        return run.await;
    };
    tokio::pin!(run);
    tokio::select! {
        biased;
        result = &mut run => result,
        _ = access.epoch().cancelled() => {
            operation.cancel();
            run.await.with_context(|| {
                format!("The sign-in for {name} changed during this request. Check its outcome before retrying")
            })
        }
    }
}

async fn local(
    root: &Path,
    cwd: &Path,
    sessions: Option<&RunSessions>,
    cancel: CancellationToken,
    read: impl FnOnce(config::Directory, &Path) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    let home = sessions.map_or_else(|| root.join(".helix"), |s| s.home.clone());
    let root = root.to_owned();
    let cwd = cwd.to_owned();
    tokio::select! {
        biased;
        _ = cancel.cancelled() => anyhow::bail!("Extension request cancelled"),
        result = tokio::task::spawn_blocking(move || read(config::Directory::new(&root, &cwd)?, &home)) =>
            result.context("Could not load extensions")?,
    }
}

struct Prepared<'a> {
    directory: config::Directory,
    server: config::Server,
    // Drop the session lock before waking the idle monitor.
    session: Option<OwnedMutexGuard<Option<mcp::Session>>>,
    _reservation: Option<pool::Reservation<'a>>,
    _permit: Option<SemaphorePermit<'a>>,
}

async fn prepare<'a>(
    root: &Path,
    cwd: &Path,
    name: &str,
    slots: Option<&'a Semaphore>,
    sessions: Option<&'a RunSessions>,
) -> Result<Prepared<'a>> {
    let mut permit = None;
    let (mut directory, mut reservation) = if let Some(sessions) = sessions {
        let mut reservation = sessions.reserve(name).await;
        let directory = reservation.enter(&mut permit).await?;
        (directory, Some(reservation))
    } else {
        let root = root.to_owned();
        let cwd = cwd.to_owned();
        let directory =
            tokio::task::spawn_blocking(move || config::Directory::new(&root, &cwd)).await??;
        (directory, None)
    };
    // Resolve the configuration after each wait, including a queue for
    // command slots. Never restore an old endpoint or disabled command.
    let server = loop {
        let name = name.to_owned();
        let (current, loaded) = tokio::task::spawn_blocking(move || {
            let loaded = directory.server(&name);
            (directory, loaded)
        })
        .await
        .context("Could not load MCP configuration")?;
        directory = current;
        if let Some(slot) = &reservation {
            let version = loaded
                .as_ref()
                .ok()
                .map(config::Server::version)
                .transpose()?;
            if slot.configure(version, &mut permit).await? && loaded.is_ok() {
                continue;
            }
        }
        let server = loaded?;
        if server.command.is_none() {
            permit.take();
        } else if let Some(slots) = slots
            && permit.is_none()
        {
            if let Ok(available) = slots.try_acquire() {
                permit = Some(available);
            } else {
                if let Some(slot) = &mut reservation {
                    slot.leave();
                }
                permit = Some(slots.acquire().await?);
                if let Some(slot) = &mut reservation {
                    directory = slot.enter(&mut permit).await?;
                }
                continue;
            }
        }
        break server;
    };
    let session = match &mut reservation {
        Some(slot) => Some(slot.select(server.persistent).await?),
        None => None,
    };
    Ok(Prepared {
        directory,
        server,
        session,
        _reservation: reservation,
        _permit: permit,
    })
}

fn identifier(name: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)),
        "Invalid extension identifier"
    );
    Ok(())
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}
