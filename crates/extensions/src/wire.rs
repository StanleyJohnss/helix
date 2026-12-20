//! One sequential JSON-RPC client for stdio and Streamable HTTP.
use std::{future::pending, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::http::Http;

pub const MODERN: &str = "2026-07-28";
const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub struct Wire {
    transport: Transport,
    id: u64,
    protocol: Option<&'static str>,
    cancel: CancellationToken,
    deadline: Option<Instant>,
}

enum Transport {
    Stdio {
        reader: Box<dyn AsyncBufRead + Unpin + Send>,
        writer: Box<dyn AsyncWrite + Unpin + Send>,
    },
    Http(Box<Http>),
}

enum Response {
    Ok(Value),
    Fault(i64),
    Timeout,
}

impl Wire {
    pub fn stdio(
        reader: impl AsyncBufRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
        seconds: Option<u64>,
        cancel: CancellationToken,
    ) -> Self {
        Self::new(
            Transport::Stdio {
                reader: Box::new(reader),
                writer: Box::new(writer),
            },
            seconds,
            cancel,
        )
    }

    pub fn http(http: Http, seconds: Option<u64>, cancel: CancellationToken) -> Self {
        Self::new(Transport::Http(Box::new(http)), seconds, cancel)
    }

    fn new(transport: Transport, seconds: Option<u64>, cancel: CancellationToken) -> Self {
        Self {
            transport,
            id: 0,
            protocol: Some(MODERN),
            cancel,
            deadline: seconds
                .filter(|s| *s > 0)
                .and_then(|s| Instant::now().checked_add(Duration::from_secs(s))),
        }
    }

    pub async fn close(&mut self) {
        if let Transport::Http(http) = &mut self.transport {
            let _ = timeout(Duration::from_secs(1), http.close(self.protocol)).await;
        }
    }

    pub async fn discover(&mut self) -> Result<Value> {
        let result = match self.request("server/discover", json!({}), None).await? {
            Response::Ok(result) => {
                ensure!(
                    result["supportedVersions"]
                        .as_array()
                        .is_some_and(|versions| versions.iter().any(|version| version == MODERN)),
                    "Incompatible MCP protocol"
                );
                result
            }
            Response::Fault(code @ -32099..=-32020) => {
                bail!("MCP discovery failed with protocol error {code}");
            }
            Response::Fault(_) | Response::Timeout => {
                self.protocol = None;
                let init = self.rpc("initialize", json!({
                    "protocolVersion":LEGACY[0], "capabilities":{}, "clientInfo":client_info()
                })).await?;
                let protocol = LEGACY
                    .iter()
                    .copied()
                    .find(|s| init["protocolVersion"] == *s)
                    .context("Incompatible MCP handshake")?;
                self.protocol = Some(protocol);
                let cancel = self.cancel.clone();
                let initialized = json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => bail!("MCP request cancelled"),
                    _ = expired(self.deadline) => bail!("MCP initialization timed out"),
                    result = self.send(&initialized, None) => result?,
                };
                init
            }
        };
        ensure!(
            result["capabilities"]["tools"].is_object(),
            "MCP server has no tools capability"
        );
        let info = if self.protocol == Some(MODERN) {
            &result["_meta"]["io.modelcontextprotocol/serverInfo"]
        } else {
            &result["serverInfo"]
        };
        Ok(
            json!({"protocol":self.protocol, "name":label(&info["name"]), "release":label(&info["version"])}),
        )
    }

    pub fn valid_tool(&self, tool: &Value) -> bool {
        self.protocol != Some(MODERN)
            || !matches!(self.transport, Transport::Http(_))
            || crate::http::valid_headers(&tool["inputSchema"])
    }

    pub async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.result(method, params, None).await
    }

    pub async fn call(&mut self, tool: &str, arguments: &Value, schema: &Value) -> Result<Value> {
        self.result(
            "tools/call",
            json!({"name":tool, "arguments": arguments}),
            Some(schema),
        )
        .await
    }

    async fn result(
        &mut self,
        method: &str,
        params: Value,
        schema: Option<&Value>,
    ) -> Result<Value> {
        match self.request(method, params, schema).await? {
            Response::Ok(result) => Ok(result),
            Response::Fault(code) => bail!("MCP {method} returned an error ({code})"),
            Response::Timeout => bail!("MCP {method} timed out"),
        }
    }

    async fn request(
        &mut self,
        method: &str,
        mut params: Value,
        schema: Option<&Value>,
    ) -> Result<Response> {
        let modern = self.protocol == Some(MODERN);
        if modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":MODERN,
                "io.modelcontextprotocol/clientInfo":client_info(),
                "io.modelcontextprotocol/clientCapabilities":{}
            });
        }
        self.id += 1;
        let request = json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params});
        let mut deadline = self.deadline;
        // Older stdio servers can ignore unknown methods before initialize.
        if method == "server/discover" && matches!(self.transport, Transport::Stdio { .. }) {
            let probe = Instant::now() + Duration::from_secs(3);
            deadline = Some(deadline.map_or(probe, |at| at.min(probe)));
        }
        let cancel = self.cancel.clone();
        let cancelled = tokio::select! {
            biased;
            _ = cancel.cancelled() => true,
            _ = expired(deadline) => false,
            result = async {
                self.send(&request, schema).await?;
                self.receive().await
            } => return result,
        };
        // Modern HTTP cancellation closes the original response stream.
        if method != "initialize" && (!modern || matches!(self.transport, Transport::Stdio { .. }))
        {
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":self.id}});
            let _ = timeout(Duration::from_millis(250), self.send(&notification, None)).await;
        }
        ensure!(!cancelled, "MCP request cancelled");
        Ok(Response::Timeout)
    }

    async fn send(&mut self, message: &Value, schema: Option<&Value>) -> Result<()> {
        match &mut self.transport {
            Transport::Http(http) => http.send(message, self.protocol, schema).await,
            Transport::Stdio { writer, .. } => {
                let mut frame = serde_json::to_vec(message)?;
                frame.push(b'\n');
                writer.write_all(&frame).await?;
                writer.flush().await?;
                Ok(())
            }
        }
    }

    async fn receive(&mut self) -> Result<Response> {
        loop {
            let message: Value = match &mut self.transport {
                Transport::Http(http) => http.receive().await?,
                Transport::Stdio { reader, .. } => {
                    let mut line = Vec::new();
                    reader.read_until(b'\n', &mut line).await?;
                    ensure!(!line.is_empty(), "MCP server closed its output");
                    serde_json::from_slice(&line)
                        .map_err(|_| anyhow!("Invalid JSON from MCP server"))?
                }
            };
            ensure!(message["jsonrpc"] == "2.0", "Invalid MCP envelope");
            if let Some(method) = message.get("method") {
                if let Some(id) = message.get("id") {
                    ensure!(
                        self.protocol != Some(MODERN) && (id.is_i64() || id.is_string()),
                        "Unexpected MCP request"
                    );
                    let reply = if method == "ping" {
                        json!({"jsonrpc":"2.0","id":id,"result":{}})
                    } else {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                    };
                    self.send(&reply, None).await?;
                }
                continue;
            }
            if self.protocol != Some(MODERN) && message["id"] == 1 {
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
    }
}

async fn expired(deadline: Option<Instant>) {
    match deadline {
        Some(at) => sleep_until(at).await,
        None => pending().await,
    }
}

fn client_info() -> Value {
    json!({"name":"Helix", "version":env!("CARGO_PKG_VERSION")})
}

fn label(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.chars().take(128).collect())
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
        let mut wire = Wire::stdio(BufReader::new(reader), writer, Some(2), cancel.clone());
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
