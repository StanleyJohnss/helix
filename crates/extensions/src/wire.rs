//! Sequential, bounded JSON-RPC over stdio. No callback execution or reverse RPC.
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;

const MODERN: &str = "2026-07-28";
const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const FRAME_LIMIT: usize = 1024 * 1024;

pub struct Wire<R, W> {
    reader: R,
    writer: W,
    id: u64,
    bytes_left: usize,
    modern: bool,
    cancel: CancellationToken,
    deadline: Instant,
}

enum Response {
    Ok(Value),
    Fault(i64),
    Timeout,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Wire<R, W> {
    pub fn new(reader: R, writer: W, seconds: u64, cancel: CancellationToken) -> Self {
        Self {
            reader,
            writer,
            id: 0,
            bytes_left: 4 * FRAME_LIMIT,
            modern: true,
            cancel,
            deadline: Instant::now() + Duration::from_secs(seconds),
        }
    }

    pub async fn discover(&mut self) -> Result<Value> {
        let (protocol, result) = match self.request("server/discover", json!({})).await? {
            Response::Ok(result) => {
                ensure!(
                    result["supportedVersions"]
                        .as_array()
                        .is_some_and(|versions| versions.iter().any(|version| version == MODERN)),
                    "Incompatible MCP protocol"
                );
                (MODERN, result)
            }
            Response::Fault(code @ -32099..=-32020) => {
                bail!("MCP discovery failed with protocol error {code}");
            }
            Response::Fault(_) | Response::Timeout => {
                self.modern = false;
                let init = self.rpc("initialize", json!({
                    "protocolVersion":LEGACY[0], "capabilities":{}, "clientInfo":client_info()
                })).await?;
                let protocol = LEGACY
                    .iter()
                    .copied()
                    .find(|s| init["protocolVersion"] == *s)
                    .context("Incompatible MCP handshake")?;
                self.send(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}))
                    .await?;
                (protocol, init)
            }
        };
        ensure!(
            result["capabilities"]["tools"].is_object(),
            "MCP server has no tools capability"
        );
        let info = if self.modern {
            &result["_meta"]["io.modelcontextprotocol/serverInfo"]
        } else {
            &result["serverInfo"]
        };
        Ok(json!({"protocol":protocol, "name":label(&info["name"]),
            "release":label(&info["version"])}))
    }

    pub async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        match self.request(method, params).await? {
            Response::Ok(result) => Ok(result),
            Response::Fault(code) => bail!("MCP {method} returned an error ({code})"),
            Response::Timeout => bail!("MCP {method} timed out"),
        }
    }

    async fn request(&mut self, method: &str, mut params: Value) -> Result<Response> {
        if self.modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":MODERN,
                "io.modelcontextprotocol/clientInfo":client_info(),
                "io.modelcontextprotocol/clientCapabilities":{}
            });
        }
        self.id += 1;
        self.send(json!({
            "jsonrpc":"2.0", "id":self.id, "method":method, "params":params
        }))
        .await?;
        let deadline = if method == "server/discover" {
            self.deadline.min(Instant::now() + Duration::from_secs(2))
        } else {
            self.deadline
        };
        let cancel = self.cancel.clone();
        let cancelled = tokio::select! {
            biased;
            _ = cancel.cancelled() => true,
            result = timeout_at(deadline, self.receive()) => match result {
                Ok(response) => return response,
                Err(_) => false,
            },
        };
        // The legacy initialization handshake is the sole non-cancellable request.
        if method != "initialize" {
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":self.id}});
            let _ = timeout(
                Duration::from_millis(100),
                write(&mut self.writer, notification),
            )
            .await;
        }
        ensure!(!cancelled, "MCP request cancelled");
        Ok(Response::Timeout)
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        ensure!(Instant::now() < self.deadline, "MCP request timed out");
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => bail!("MCP request cancelled"),
            result = timeout_at(self.deadline, write(&mut self.writer, message)) =>
                result.context("MCP server stopped accepting requests")?,
        }
    }

    async fn receive(&mut self) -> Result<Response> {
        // A busy server cannot extend its deadline with logs or progress notifications.
        for _ in 0..128 {
            let mut line = Vec::new();
            let cap = self.bytes_left.min(FRAME_LIMIT);
            let read = (&mut self.reader)
                .take(cap as u64)
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(
                read != 0,
                "MCP server closed its output or exceeded the response budget"
            );
            ensure!(
                line.ends_with(b"\n"),
                "MCP response is incomplete or too large"
            );
            self.bytes_left -= read;
            let message: Value = serde_json::from_slice(&line)
                .map_err(|_| anyhow!("Invalid JSON from MCP server"))?;
            ensure!(message["jsonrpc"] == "2.0", "Invalid MCP envelope");
            if let Some(method) = message.get("method") {
                if let Some(id) = message.get("id") {
                    ensure!(
                        !self.modern && (id.is_i64() || id.is_string()),
                        "Unexpected MCP request"
                    );
                    let reply = if method == "ping" {
                        json!({"jsonrpc":"2.0","id":id,"result":{}})
                    } else {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                    };
                    self.send(reply).await?;
                }
                continue;
            }
            if !self.modern && message["id"] == 1 {
                continue; // Late result of a timed-out discovery probe.
            }
            ensure!(message["id"] == self.id, "MCP response ID mismatch");
            ensure!(
                message.get("result").is_some() ^ message.get("error").is_some(),
                "Ambiguous MCP response"
            );
            if let Some(error) = message.get("error") {
                return Ok(Response::Fault(
                    error["code"].as_i64().context("Invalid MCP error")?,
                ));
            }
            let result = &message["result"];
            ensure!(result.is_object(), "Invalid MCP result");
            ensure!(
                result.get("resultType").is_none_or(|v| v == "complete"),
                "MCP server requested an unsupported continuation"
            );
            return Ok(Response::Ok(result.clone()));
        }
        bail!("Too many notifications from MCP server")
    }
}

fn client_info() -> Value {
    json!({"name":"Helix", "version":env!("CARGO_PKG_VERSION")})
}

fn label(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.chars().take(128).collect())
}

async fn write(writer: &mut (impl AsyncWrite + Unpin), message: Value) -> Result<()> {
    let mut frame = serde_json::to_vec(&message)?;
    ensure!(frame.len() < FRAME_LIMIT, "MCP request is too large");
    frame.push(b'\n');
    writer.write_all(&frame).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{BufReader, duplex, split};

    #[tokio::test]
    async fn cancelling_an_inflight_call_notifies_the_correct_request() -> Result<()> {
        let cancel = CancellationToken::new();
        let (client, server) = duplex(2048);
        let (reader, writer) = split(client);
        let mut wire = Wire::new(BufReader::new(reader), writer, 2, cancel.clone());
        let mut server = BufReader::new(server).lines();
        let peer = async {
            let request: Value = serde_json::from_str(&server.next_line().await?.unwrap())?;
            cancel.cancel();
            let event: Value = serde_json::from_str(&server.next_line().await?.unwrap())?;
            assert_eq!(event["method"], "notifications/cancelled");
            assert_eq!(event["params"]["requestId"], request["id"]);
            Ok::<_, anyhow::Error>(())
        };
        let (reply, received) = timeout(Duration::from_secs(4), async {
            tokio::join!(wire.rpc("tools/call", json!({})), peer)
        })
        .await?;
        received?;
        assert!(reply.unwrap_err().to_string().contains("cancelled"));
        Ok(())
    }
}
