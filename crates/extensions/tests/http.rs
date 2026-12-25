use std::fs;

use anyhow::{Context, Result, ensure};
use helix_extensions::Pool;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Semaphore,
    time::{Duration, timeout},
};
use tokio_util::sync::CancellationToken;

// Simulate a stateful legacy server and a modern server accepting streamed replies.
// Only the final tools/call is allowed to perform the synthetic write.
async fn round_trip(legacy: bool, persistent: bool) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("data");
    let cwd = temp.path().join("project");
    fs::create_dir_all(root.join("extensions"))?;
    fs::create_dir_all(&cwd)?;
    // ${VAR} is accepted only in the user configuration.
    fs::write(
        root.join("extensions/mcp.json"),
        serde_json::to_vec(&json!({
            "mcpServers": {
                "local": {
                    "type":"http",
                    "persistent":persistent,
                    "url":format!("http://{}/mcp", listener.local_addr()?),
                    "headers":{"X-Client":"${HELIX_MCP_FIXTURE_CLIENT:-test}"}
                }
            }
        }))?,
    )?;

    let client = async {
        let mut pool = Pool::default();
        let sessions = pool.for_run("run", &root, &cwd);
        // HTTP never waits for a local process slot.
        let slots = Semaphore::new(0);
        let log = root.join("unused");
        let schema = sessions
            .execute(
                json!({"op":"schema", "server":"local", "tool":"save"}),
                CancellationToken::new(),
                &log,
                &slots,
            )
            .await?;
        let sessions = if persistent {
            pool.release("run");
            pool.for_run("next", &root, &cwd)
        } else {
            sessions
        };
        let output = sessions
            .execute(
                json!({
                    "op":"call","server":"local","tool":"save","version":schema["version"],
                    "arguments":{"name":"Каталог"}
                }),
                CancellationToken::new(),
                &log,
                &slots,
            )
            .await?;
        ensure!(output["text"] == json!(["Saved"]));
        pool.shutdown().await;
        Ok::<_, anyhow::Error>(())
    };
    let server = async {
        let mut steps = vec!["server/discover"];
        if legacy {
            steps.extend(["initialize", "notifications/initialized"]);
        }
        steps.push("tools/list");
        if !legacy {
            // Without `ttlMs` a 2026-07-28 list is read again for the call.
            steps.push("tools/list");
        }
        steps.push("tools/call");
        if legacy {
            steps.push("delete");
        }
        for step in steps {
            let (stream, _) = listener.accept().await?;
            let mut reader = BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                ensure!(reader.read_line(&mut headers).await? > 0);
            }
            let headers = headers.to_lowercase();
            ensure!(headers.contains("x-client: test"));
            if legacy && !matches!(step, "server/discover" | "initialize") {
                ensure!(headers.contains("mcp-session-id: test-session"));
                ensure!(headers.contains("mcp-protocol-version: 2025-11-25"));
            }
            if step == "delete" {
                ensure!(headers.starts_with("delete /mcp "));
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                    .await?;
                continue;
            }
            ensure!(headers.starts_with("post /mcp "));
            ensure!(headers.contains("text/event-stream") && headers.contains("application/json"));
            let len = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .context("missing content length")?
                .parse()?;
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await?;
            let msg: Value = serde_json::from_slice(&body)?;
            ensure!(msg["method"] == step);
            if !legacy || step == "server/discover" {
                ensure!(headers.contains("mcp-protocol-version: 2026-07-28"));
                ensure!(headers.contains(&format!("mcp-method: {step}")));
            }
            let result = match step {
                "server/discover" if legacy => {
                    reader
                        .get_mut()
                        .write_all(b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await?;
                    continue;
                }
                "server/discover" => {
                    json!({"supportedVersions":["2026-07-28"],"capabilities":{"tools":{}}})
                }
                "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}),
                "notifications/initialized" => {
                    reader
                        .get_mut()
                        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await?;
                    continue;
                }
                "tools/list" => json!({"tools":[{"name":"save","inputSchema":{
                    "type":"object", "properties":{"name":{"type":"string","x-mcp-header":"Name"}}
                }}]}),
                "tools/call" => {
                    ensure!(msg["params"]["arguments"]["name"] == "Каталог");
                    if !legacy {
                        ensure!(headers.contains("mcp-name: save"));
                        ensure!(headers.contains("mcp-param-name: =?base64?"));
                    }
                    json!({"content":[{"type":"text","text":"Saved"}]})
                }
                _ => unreachable!(),
            };
            let response = json!({"jsonrpc":"2.0", "id":msg["id"],"result":result});
            let stream = reader.get_mut();
            if step == "tools/call" {
                let progress = json!({"jsonrpc":"2.0","method":"notifications/progress"});
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n: heartbeat\r\n\r\n").await?;
                stream
                    .write_all(
                        format!("data: {progress}\r\n\r\nevent: message\ndata: {response}\n\n")
                            .as_bytes(),
                    )
                    .await?;
                // A valid response must not wait for the server to close the stream.
                let mut byte = [0];
                ensure!(reader.read(&mut byte).await? == 0);
            } else {
                let session = if step == "initialize" {
                    "Mcp-Session-Id: test-session\r\n"
                } else {
                    ""
                };
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{session}Connection: close\r\n\r\n{response}").as_bytes()).await?;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(8), async {
        tokio::try_join!(client, server)
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn http_headers_and_sse_are_bound_to_the_call() -> Result<()> {
    round_trip(false, false).await
}

#[tokio::test]
async fn legacy_http_session_is_negotiated_used_and_released() -> Result<()> {
    round_trip(true, false).await
}

#[tokio::test]
async fn persistent_http_session_keeps_its_id_between_runs_until_shutdown() -> Result<()> {
    round_trip(true, true).await
}

/// A restarted server knows neither the old session nor its tools.
#[tokio::test]
async fn a_restarted_http_server_gets_a_new_session_before_the_call() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("data");
    let cwd = temp.path().join("project");
    fs::create_dir_all(root.join("extensions"))?;
    fs::create_dir_all(&cwd)?;
    fs::write(
        root.join("extensions/mcp.json"),
        serde_json::to_vec(&json!({"mcpServers":{"local":{
            "type":"http","persistent":true,
            "url":format!("http://{}/mcp", listener.local_addr()?)
        }}}))?,
    )?;
    let server = async {
        let mut started = 0;
        let mut calls = Vec::new();
        loop {
            let (stream, _) = listener.accept().await?;
            let mut reader = BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                ensure!(reader.read_line(&mut headers).await? > 0);
            }
            let headers = headers.to_lowercase();
            let mut body = vec![
                0;
                headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(Ok(0), str::parse)?
            ];
            reader.read_exact(&mut body).await?;
            let msg: Value = serde_json::from_slice(&body).unwrap_or_default();
            let method = msg["method"].as_str().unwrap_or("delete").to_owned();
            // The first session ends after its first call.
            let lost = !calls.is_empty() && headers.contains("mcp-session-id: session-1");
            let mut session = String::new();
            let (status, result) = match method.as_str() {
                "server/discover" => ("501 Not Implemented", Value::Null),
                _ if lost => ("404 Not Found", Value::Null),
                "initialize" => {
                    started += 1;
                    session = format!("Mcp-Session-Id: session-{started}\r\n");
                    (
                        "200 OK",
                        json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}),
                    )
                }
                "tools/list" => (
                    "200 OK",
                    json!({"tools":[{"name":"save","inputSchema":{"type":"object"}}]}),
                ),
                "tools/call" => {
                    calls.push(started);
                    (
                        "200 OK",
                        json!({"content":[{"type":"text","text":"Saved"}]}),
                    )
                }
                _ => ("202 Accepted", Value::Null),
            };
            let reply = if result.is_null() {
                String::new()
            } else {
                json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string()
            };
            reader
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{session}Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                )
                .await?;
            if calls.len() == 2 {
                return Ok::<_, anyhow::Error>(calls);
            }
        }
    };
    let client = async {
        let mut pool = Pool::default();
        for run in ["first", "second"] {
            let output = pool
                .for_run(run, &root, &cwd)
                .execute(
                    json!({"op":"call","server":"local","tool":"save"}),
                    CancellationToken::new(),
                    &root.join("unused"),
                    &Semaphore::new(0),
                )
                .await?;
            ensure!(output["text"] == json!(["Saved"]));
            pool.release(run);
        }
        Ok(())
    };
    let (calls, ()) = timeout(Duration::from_secs(8), async {
        tokio::try_join!(server, client)
    })
    .await??;
    assert_eq!(calls, [1, 2]);
    Ok(())
}
