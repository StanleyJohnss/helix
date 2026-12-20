//! User and project skills and MCP servers for the current working directory.

mod config;
mod http;
mod mcp;
mod pool;
mod wire;

use std::path::Path;

use anyhow::{Context, Result, ensure};
pub use pool::{Pool, RunSessions};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub fn help() -> Value {
    json!({
        "operations": [
            {"op":"catalog"},
            {"op":"skill","name":"from catalog","version":"from catalog","path":"optional text file in references/, assets/ or scripts/"},
            {"op":"tools","server":"from catalog"},
            {"op":"schema","server":"server name","tool":"tool name"},
            {"op":"call","server":"server name","tool":"tool name","version":"optional tool version from tools or schema","arguments":{}}
        ],
        "skills":"A project skill in .helix/skills overrides the user skill with the same name. Omit path to read SKILL.md.",
        "sessions":"Calls to each server in this run share a session, including calls from Code Mode. Other runs and agents have their own sessions. Check the outcome of interrupted calls before retrying.",
        "scope":"User and project skills and MCP servers over stdio or HTTP. Tools may write files or perform external actions. Follow the user's instructions."
    })
}

/// Metadata only. Listing extensions never starts an executable.
pub fn catalog(root: &Path, cwd: &Path) -> Result<Value> {
    config::Directory::new(root, cwd)?.catalog()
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
    slots: &tokio::sync::Semaphore,
) -> Result<Value> {
    request(root, cwd, args, cancel, Some(stderr), Some(slots), None).await
}

async fn request(
    root: &Path,
    cwd: &Path,
    args: Value,
    cancel: CancellationToken,
    stderr: Option<&Path>,
    slots: Option<&tokio::sync::Semaphore>,
    sessions: Option<&RunSessions>,
) -> Result<Value> {
    ensure!(!cancel.is_cancelled(), "Extension request cancelled");
    let request: Request = serde_json::from_value(args).map_err(|_| {
        anyhow::anyhow!("Invalid extension request. Check the operation and fields.")
    })?;
    // Serialize calls only to the same server. Resolve configuration after
    // waiting so a queued call cannot restore an old endpoint or credentials.
    let mut session = match (&request, sessions) {
        (
            Request::Tools { server }
            | Request::Schema { server, .. }
            | Request::Call { server, .. },
            Some(sessions),
        ) => Some(tokio::select! {
            biased;
            _ = cancel.cancelled() => anyhow::bail!("Extension request cancelled"),
            slot = sessions.acquire(server) => slot,
        }),
        _ => None,
    };
    let root = root.to_owned();
    let cwd = cwd.to_owned();
    let preparation = tokio::task::spawn_blocking(move || {
        let directory = config::Directory::new(&root, &cwd)?;
        match &request {
            Request::Catalog => directory.catalog().map(Prepared::Local),
            Request::Skill {
                name,
                version,
                path,
            } => directory
                .skill(name, version, path.as_deref())
                .map(Prepared::Local),
            Request::Tools { server }
            | Request::Schema { server, .. }
            | Request::Call { server, .. } => {
                let configuration = directory.server(server)?;
                Ok(Prepared::Mcp(directory, Box::new(configuration), request))
            }
        }
    });
    let prepared = tokio::select! {
        biased;
        _ = cancel.cancelled() => anyhow::bail!("Extension request cancelled"),
        result = preparation => result.context("Could not load extensions")?,
    };
    match prepared {
        Err(error) => {
            if let Some(previous) = session.as_deref_mut().and_then(Option::take) {
                previous.close(true).await?;
            }
            Err(error)
        }
        Ok(Prepared::Local(value)) => Ok(value),
        Ok(Prepared::Mcp(directory, server, request)) => {
            let _slot = match slots {
                Some(slots) if server.command.is_some() => Some(tokio::select! {
                    biased;
                    _ = cancel.cancelled() => anyhow::bail!("Extension request cancelled"),
                    slot = slots.acquire() => slot?,
                }),
                _ => None,
            };
            mcp::run(
                &directory,
                &server,
                request,
                cancel,
                stderr,
                session.as_deref_mut(),
            )
            .await
        }
    }
}

enum Prepared {
    Local(Value),
    Mcp(config::Directory, Box<config::Server>, Request),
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
