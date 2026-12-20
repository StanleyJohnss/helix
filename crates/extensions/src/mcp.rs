use std::{
    collections::{BTreeMap, HashSet},
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use jsonschema::Validator;
use serde_json::{Value, json};
use tokio::{
    io::BufReader,
    process::Child,
    time::{Instant, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    Request,
    config::{Directory, Server, expand},
    digest,
    http::Http,
    wire::{Wire, deadline},
};

// user_command starts a private process group. Dropping a request before the
// process has exited must also stop any helpers started by a wrapper like npx.
struct ServerProcess(Child);

impl ServerProcess {
    fn stop(&self) {
        if let Some(id) = self.0.id() {
            // SAFETY: the unreaped child still owns this process group ID.
            unsafe {
                libc::killpg(id as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    async fn finish(mut self, graceful: bool) -> Result<()> {
        if !graceful
            || timeout(Duration::from_millis(500), self.0.wait())
                .await
                .is_err()
        {
            self.stop();
            self.0.wait().await.context("Could not stop MCP server")?;
        }
        Ok(())
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) struct Session {
    configuration: String,
    wire: Wire,
    identity: Value,
    process: Option<ServerProcess>,
    diagnostics: Option<Diagnostics>,
}

impl Session {
    pub(super) async fn close(mut self, graceful: bool) -> Result<()> {
        self.wire.close().await;
        drop(self.wire); // EOF asks a well-behaved stdio server to stop.
        if let Some(process) = self.process {
            process.finish(graceful).await?;
        }
        Ok(())
    }

    fn current(&mut self, configuration: &str) -> bool {
        self.configuration == configuration
            && self
                .process
                .as_mut()
                .is_none_or(|p| matches!(p.0.try_wait(), Ok(None)))
    }
}

pub(super) async fn run(
    dir: &Directory,
    server: &Server,
    request: Request,
    cancel: CancellationToken,
    stderr: Option<&Path>,
    mut slot: Option<&mut Option<Session>>,
) -> Result<Value> {
    let configuration = server.version()?;
    let spool = match (stderr, &server.command) {
        (Some(path), Some(_)) => Some(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?,
        ),
        _ => None,
    };
    // Taking ownership also keeps a dropped future from returning a
    // half-read response to a later request.
    let mut previous = slot.as_deref_mut().and_then(Option::take);
    if let Some(stale) = previous.take_if(|s| !s.current(&configuration)) {
        stale.close(true).await?;
    }
    let mut session = if let Some(mut session) = previous {
        session.wire.begin(cancel.clone(), server.timeout_secs);
        session
    } else {
        let mut diagnostics = server
            .command
            .as_ref()
            .map(|_| Diagnostics::new())
            .transpose()?;
        let connected = connect(dir, server, cancel.clone(), diagnostics.as_ref()).await;
        let (wire, identity, process) = match connected {
            Ok(connected) => connected,
            Err(error) => return attach_diagnostics(&mut diagnostics, spool, Err(error)).await,
        };
        Session {
            configuration,
            wire,
            identity,
            process,
            diagnostics,
        }
    };
    let result = dispatch(
        &mut session.wire,
        &session.configuration,
        request,
        &session.identity,
    )
    .await;
    let mut diagnostics = session.diagnostics.take();
    if let Some(slot) = slot
        && session.wire.reusable()
        && !cancel.is_cancelled()
    {
        let result = attach_diagnostics(&mut diagnostics, spool, result).await;
        session.diagnostics = diagnostics;
        *slot = Some(session);
        return result;
    }
    session
        .close(result.is_ok() && !cancel.is_cancelled())
        .await?;
    let result = if cancel.is_cancelled() {
        Err(anyhow!("MCP request cancelled"))
    } else {
        result
    };
    attach_diagnostics(&mut diagnostics, spool, result).await
}

async fn connect(
    dir: &Directory,
    server: &Server,
    cancel: CancellationToken,
    diagnostics: Option<&Diagnostics>,
) -> Result<(Wire, Value, Option<ServerProcess>)> {
    if let Some(url) = &server.url {
        let http = Http::new(url, &server.headers).await?;
        let mut wire = Wire::http(http, server.timeout_secs, cancel);
        return match wire.discover().await {
            Ok(identity) => Ok((wire, identity, None)),
            Err(error) => {
                wire.close().await;
                Err(error)
            }
        };
    }

    let command = expand(server.command.as_deref().context("Missing MCP command")?).await?;
    let mut cwd = dir.cwd.clone();
    if let Some(path) = &server.cwd {
        cwd.push(expand(path).await?);
    }
    let mut cmd = helix_worker::user_command(&cwd, Path::new(&command)).await?;
    for arg in &server.args {
        cmd.arg(expand(arg).await?);
    }
    for (key, value) in &server.env {
        cmd.env(key, expand(value).await?);
    }
    let diagnostics = diagnostics.context("Missing MCP diagnostics file")?;
    let deadline = deadline(server.timeout_secs);
    let mut initialize_first = false;
    loop {
        ensure!(!cancel.is_cancelled(), "MCP request cancelled");
        let process = cmd
            .stderr(diagnostics.file.try_clone()?)
            .spawn()
            .map_err(|e| anyhow!("MCP server unavailable: {e}"))?;
        let mut process = ServerProcess(process);
        let reader = BufReader::new(process.0.stdout.take().context("No MCP stdout")?);
        let writer = process.0.stdin.take().context("No MCP stdin")?;
        let mut wire = Wire::stdio(reader, writer, deadline, cancel.clone());
        let handshake = if initialize_first {
            wire.initialize().await
        } else {
            wire.discover().await
        };
        // A strict server may quit on any method before initialize. Start
        // fresh once, before dispatching a tool, with the same time budget.
        match handshake {
            Err(error)
                if !initialize_first
                    && error.is::<std::io::Error>()
                    && deadline.is_none_or(|at| at > Instant::now()) =>
            {
                drop(wire);
                process.finish(false).await?;
                initialize_first = true;
                continue;
            }
            Err(error) => {
                drop(wire);
                process.finish(false).await?;
                return Err(error);
            }
            Ok(identity) => return Ok((wire, identity, Some(process))),
        }
    }
}

// Keep stderr off the protocol pipe. Each operation archives only new bytes.
// Positional reads leave the server's shared write offset alone.
struct Diagnostics {
    file: File,
    offset: u64,
}

impl Diagnostics {
    fn new() -> Result<Self> {
        Ok(Self {
            file: tempfile::tempfile()?,
            offset: 0,
        })
    }
}

async fn attach_diagnostics(
    diagnostics: &mut Option<Diagnostics>,
    spool: Option<File>,
    result: Result<Value>,
) -> Result<Value> {
    let Some(diagnostics) = diagnostics else {
        return result;
    };
    let end = diagnostics.file.metadata()?.len();
    let start = std::mem::replace(&mut diagnostics.offset, end);
    let length = end.saturating_sub(start);
    if length == 0 {
        return result;
    }
    if let Some(mut spool) = spool {
        let file = diagnostics.file.try_clone()?;
        tokio::task::spawn_blocking(move || {
            let mut buffer = [0u8; 64 * 1024];
            let mut offset = start;
            while offset < end {
                let size = (end - offset).min(buffer.len() as u64) as usize;
                file.read_exact_at(&mut buffer[..size], offset)?;
                spool.write_all(&buffer[..size])?;
                offset += size as u64;
            }
            Ok::<_, std::io::Error>(())
        })
        .await??;
    }
    let size = length.min(if result.is_ok() { 8192 } else { 1500 });
    let mut tail = vec![0; size as usize];
    diagnostics.file.read_exact_at(&mut tail, end - size)?;
    let text = String::from_utf8_lossy(&tail);
    let mut value = result.map_err(|e| anyhow!("{e}\n{text}"))?;
    value["stderr"] = json!(text);
    value["stderr_bytes"] = json!(length);
    Ok(value)
}

async fn dispatch(
    wire: &mut Wire,
    configuration: &str,
    request: Request,
    identity: &Value,
) -> Result<Value> {
    let tools = list(wire).await?;
    let summary = |tool: &Value| -> Result<Value> {
        let version = digest(&serde_json::to_vec(&(configuration, identity, tool))?);
        Ok(json!({
            "name":tool["name"],"description":tool["description"],
            "annotations":tool["annotations"], "version":version
        }))
    };
    let (server_name, tool_name) = match &request {
        Request::Tools { server } => {
            let entries = tools.values().map(summary).collect::<Result<Vec<_>>>()?;
            return Ok(json!({"server":server, "source":identity,"tools":entries}));
        }
        Request::Schema { server, tool } | Request::Call { server, tool, .. } => (server, tool),
        _ => bail!("Invalid MCP operation"),
    };
    let tool = tools
        .get(tool_name)
        .context("MCP tool is no longer available")?;
    let mut selected = summary(tool)?;
    selected["server"] = json!(server_name);
    selected["source"] = identity.clone();
    let Request::Call {
        version, arguments, ..
    } = &request
    else {
        selected["inputSchema"] = tool["inputSchema"].clone();
        if let Some(output) = tool.get("outputSchema") {
            selected["outputSchema"] = output.clone();
        }
        return Ok(selected);
    };
    if let Some(expected) = version {
        ensure!(
            selected["version"] == expected.as_str(),
            "MCP tool changed. Check its schema again."
        );
    }
    let schema = &tool["inputSchema"];
    let empty = json!({});
    let arguments = arguments.as_ref().unwrap_or(&empty);
    ensure!(
        arguments.is_object() && validator(schema)?.is_valid(arguments),
        "MCP arguments do not match the tool schema"
    );
    let output = tool.get("outputSchema").map(validator).transpose()?;
    let result = wire.call(tool_name, arguments, schema).await?;
    let success = match result.get("isError") {
        None => true,
        Some(flag) => !flag.as_bool().context("Invalid MCP tool status")?,
    };
    if success && let Some(validator) = output {
        ensure!(
            result
                .get("structuredContent")
                .is_some_and(|value| validator.is_valid(value)),
            "MCP output failed validation after the tool ran. Check the outcome before retrying."
        );
    }
    let content = result["content"]
        .as_array()
        .context("Missing MCP tool content")?;
    let text: Vec<&str> = content
        .iter()
        .filter_map(|item| match item["type"].as_str()? {
            "text" => item["text"].as_str(),
            "resource" => item["resource"]["text"].as_str(),
            _ => None,
        })
        .collect();
    // Binary payloads and server-private _meta are not part of the text result.
    selected["ok"] = json!(success);
    selected["omitted"] = json!(content.len() - text.len());
    selected["text"] = json!(text);
    if let Some(data) = result.get("structuredContent") {
        selected["structuredContent"] = data.clone();
    }
    Ok(selected)
}

async fn list(wire: &mut Wire) -> Result<BTreeMap<String, Value>> {
    let mut tools = BTreeMap::new();
    let mut cursors = HashSet::new();
    let mut params = json!({});
    loop {
        let page = wire.rpc("tools/list", params).await?;
        for tool in page["tools"].as_array().context("Invalid MCP tool list")? {
            let name = tool["name"].as_str().context("Missing MCP tool name")?;
            if wire.valid_tool(tool) {
                ensure!(
                    tools.insert(name.to_owned(), tool.clone()).is_none(),
                    "Ambiguous MCP tool name"
                );
            }
        }
        let Some(cursor) = page.get("nextCursor").filter(|v| !v.is_null()) else {
            return Ok(tools);
        };
        let cursor = cursor.as_str().context("Invalid MCP cursor")?;
        ensure!(cursors.insert(cursor.to_owned()), "Repeated MCP cursor");
        params = json!({"cursor":cursor});
    }
}

fn validator(schema: &Value) -> Result<Validator> {
    jsonschema::options()
        .offline()
        .build(schema)
        .map_err(|_| anyhow!("Unsupported or invalid MCP tool schema"))
}
