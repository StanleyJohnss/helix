use std::{collections::BTreeMap, process::Stdio, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use jsonschema::{PatternOptions, Validator};
use serde_json::{Value, json};
use tokio::{
    io::BufReader,
    process::{ChildStdin, ChildStdout},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Request,
    config::{Directory, Server},
    digest,
    wire::Wire,
};

type Client = Wire<BufReader<ChildStdout>, ChildStdin>;

pub async fn run(
    dir: &Directory,
    server: &Server,
    request: Request,
    cancel: CancellationToken,
) -> Result<Value> {
    if let Request::Call { tool, .. } | Request::Schema { tool, .. } = &request {
        ensure!(
            server.tools.contains(tool),
            "MCP tool is not approved for this project"
        );
    }
    let mut cmd = helix_worker::sandbox_read_only_command(
        &dir.cwd,
        &dir.root,
        &server.command,
        &server.args,
    )?;
    ensure!(!cancel.is_cancelled(), "MCP request cancelled");
    // Never pass through server diagnostics. They may contain file contents or secrets.
    let mut process = cmd
        .stderr(Stdio::null())
        .spawn()
        .context("MCP server unavailable")?;
    let reader = BufReader::new(process.stdout.take().context("No MCP stdout")?);
    let writer = process.stdin.take().context("No MCP stdin")?;
    let mut wire = Wire::new(
        reader,
        writer,
        server.timeout_secs.unwrap_or(30),
        cancel.clone(),
    );
    let result = dispatch(&mut wire, server, request).await;
    drop(wire); // Closing stdin asks a well-behaved stdio server to stop.
    if timeout(Duration::from_millis(300), process.wait())
        .await
        .is_err()
    {
        process.kill().await.context("Could not stop MCP server")?;
    }
    ensure!(!cancel.is_cancelled(), "MCP request cancelled");
    result
}

async fn dispatch(wire: &mut Client, server: &Server, request: Request) -> Result<Value> {
    let identity = wire.discover().await?;
    let configuration = server.version()?;
    let tools = list(wire, server).await?;
    let summary = |tool: &Value| -> Result<Value> {
        let version = digest(&serde_json::to_vec(&(&configuration, &identity, tool))?);
        Ok(json!({
            "name":tool["name"],"description":tool["description"].as_str()
                .map(|s| s.chars().take(512).collect::<String>()),
            "scope":"current project, read-only", "version":version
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
    ensure!(
        tool["inputSchema"]["type"] == "object",
        "MCP tool arguments must be an object"
    );
    let input = validator(&tool["inputSchema"])?;
    let output = tool.get("outputSchema").map(validator).transpose()?;
    let Request::Call {
        version, arguments, ..
    } = &request
    else {
        selected["inputSchema"] = tool["inputSchema"].clone();
        if output.is_some() {
            selected["outputSchema"] = tool["outputSchema"].clone();
        }
        return Ok(selected);
    };
    ensure!(
        selected["version"] == version.as_str(),
        "MCP tool changed. Check its schema again."
    );
    ensure!(
        arguments.is_object()
            && serde_json::to_vec(arguments)?.len() <= 64 * 1024
            && input.is_valid(arguments),
        "MCP arguments do not match the tool schema or size limit"
    );
    let result = wire
        .rpc(
            "tools/call",
            json!({"name":tool_name,"arguments":arguments}),
        )
        .await?;
    let success = match result.get("isError") {
        None => true,
        Some(flag) => !flag.as_bool().context("Invalid MCP tool status")?,
    };
    if success && let Some(validator) = output {
        ensure!(
            result
                .get("structuredContent")
                .is_some_and(|value| validator.is_valid(value)),
            "MCP output failed validation"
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
    // Do not forward binary payloads, credentials in _meta, or load resource links.
    selected["ok"] = json!(success);
    selected["omitted"] = json!(content.len() - text.len());
    selected["text"] = json!(text);
    if let Some(data) = result.get("structuredContent") {
        selected["structuredContent"] = data.clone();
    }
    ensure!(
        serde_json::to_vec(&selected)?.len() <= 256 * 1024,
        "MCP result exceeds 256 KiB"
    );
    Ok(selected)
}

async fn list(wire: &mut Client, server: &Server) -> Result<BTreeMap<String, Value>> {
    let mut tools = BTreeMap::new();
    let mut params = json!({});
    for _ in 0..16 {
        let page = wire.rpc("tools/list", params).await?;
        for tool in page["tools"].as_array().context("Invalid MCP tool list")? {
            let name = tool["name"].as_str().context("Missing MCP tool name")?;
            if server.tools.contains(name) {
                ensure!(
                    tools.insert(name.to_owned(), tool.clone()).is_none(),
                    "Ambiguous MCP tool name"
                );
            }
        }
        let Some(cursor) = page.get("nextCursor").filter(|v| !v.is_null()) else {
            return Ok(tools);
        };
        ensure!(
            cursor.as_str().is_some_and(|s| s.len() <= 4096),
            "Invalid MCP cursor"
        );
        params = json!({"cursor":cursor});
    }
    bail!("MCP catalog exceeds the page limit")
}

fn validator(schema: &Value) -> Result<Validator> {
    ensure!(
        schema.is_object() && serde_json::to_vec(schema)?.len() <= 64 * 1024,
        "MCP schema must be a JSON object up to 64 KiB"
    );
    check_schema(schema, 0, &mut 2048)?;
    jsonschema::options()
        .offline()
        .with_pattern_options(
            PatternOptions::regex()
                .size_limit(512 * 1024)
                .dfa_size_limit(512 * 1024),
        )
        .build(schema)
        .map_err(|_| anyhow!("Unsupported or invalid MCP tool schema"))
}

fn check_schema(node: &Value, depth: usize, remaining: &mut usize) -> Result<()> {
    ensure!(depth <= 24 && *remaining > 0, "MCP schema is too complex");
    *remaining -= 1;
    match node {
        Value::Array(items) => {
            for item in items {
                check_schema(item, depth + 1, remaining)?;
            }
        }
        Value::Object(map) => {
            for (name, item) in map {
                if matches!(name.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef") {
                    ensure!(
                        item.as_str().is_some_and(|s| s.starts_with('#')),
                        "MCP schemas may only reference local definitions"
                    );
                }
                check_schema(item, depth + 1, remaining)?;
            }
        }
        _ => {}
    }
    Ok(())
}
