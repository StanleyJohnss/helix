use std::{
    collections::{BTreeMap, HashSet},
    fs::{File, OpenOptions},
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

pub async fn run(
    dir: &Directory,
    server: &Server,
    request: Request,
    cancel: CancellationToken,
    stderr: Option<&Path>,
) -> Result<Value> {
    if let Some(url) = &server.url {
        let http = Http::new(url, &server.headers).await?;
        let mut wire = Wire::http(http, server.timeout_secs, cancel);
        let result = match wire.discover().await {
            Ok(identity) => dispatch(&mut wire, server, request, identity).await,
            Err(error) => Err(error),
        };
        wire.close().await;
        return result;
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
    ensure!(!cancel.is_cancelled(), "MCP request cancelled");
    // GUI launches have no terminal. Spool directly to disk so a verbose MCP
    // server cannot block stdout on a full pipe or fill the service's memory.
    let diagnostics = match stderr {
        Some(path) => OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?,
        None => tempfile::tempfile()?,
    };
    let deadline = deadline(server.timeout_secs);
    let mut initialize_first = false;
    let result = loop {
        ensure!(!cancel.is_cancelled(), "MCP request cancelled");
        let process = cmd
            .stderr(diagnostics.try_clone()?)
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
        let result = match handshake {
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
            Err(error) => Err(error),
            Ok(identity) => dispatch(&mut wire, server, request, identity).await,
        };
        drop(wire);
        process
            .finish(result.is_ok() && !cancel.is_cancelled())
            .await?;
        break result;
    };
    ensure!(!cancel.is_cancelled(), "MCP request cancelled");
    attach_diagnostics(result, &diagnostics)
}

fn attach_diagnostics(result: Result<Value>, diagnostics: &File) -> Result<Value> {
    let length = diagnostics.metadata()?.len();
    if length == 0 {
        return result;
    }
    let size = length.min(if result.is_ok() { 8192 } else { 1500 });
    let mut tail = vec![0; size as usize];
    diagnostics.read_exact_at(&mut tail, length - size)?;
    let text = String::from_utf8_lossy(&tail);
    let mut value = result.map_err(|e| anyhow!("{e}\n{text}"))?;
    value["stderr"] = json!(text);
    value["stderr_bytes"] = json!(length);
    Ok(value)
}

async fn dispatch(
    wire: &mut Wire,
    server: &Server,
    request: Request,
    identity: Value,
) -> Result<Value> {
    let configuration = server.version()?;
    let tools = list(wire).await?;
    let summary = |tool: &Value| -> Result<Value> {
        let version = digest(&serde_json::to_vec(&(&configuration, &identity, tool))?);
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
    selected["source"] = identity;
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
