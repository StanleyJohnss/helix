//! One sequential JSON-RPC client for stdio and Streamable HTTP.
use std::{collections::HashSet, future::pending, io, time::Duration};

use anyhow::{Context, Result, bail, ensure};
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
    late: HashSet<u64>,
    protocol: Option<&'static str>,
    cancel: CancellationToken,
    deadline: Option<Instant>,
    reusable: bool,
    pub(super) persistent: bool,
    // The server said that its tools changed since the last `take_changed`.
    changed: bool,
}

enum Transport {
    Stdio {
        reader: Box<dyn AsyncBufRead + Unpin + Send>,
        writer: Box<dyn AsyncWrite + Unpin + Send>,
        frame: Vec<u8>,
    },
    Http(Box<Http>),
}

enum Response {
    Ok(Value),
    Fault(String),
    Timeout,
}

pub fn fault(error: &Value) -> String {
    let message = error["message"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Server error");
    match error["code"].as_i64() {
        Some(code) => format!("{message} ({code})"),
        None => message.to_owned(),
    }
}

fn supports_modern(result: &Value) -> bool {
    result["supportedVersions"]
        .as_array()
        .is_some_and(|versions| versions.iter().any(|v| v == MODERN))
}

/// One line from a stdio server. `read` is what the last read returned.
fn parse(read: usize, frame: &mut Vec<u8>) -> Result<Value> {
    if read == 0 {
        bail!(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "MCP server closed its output"
        ));
    }
    let value = serde_json::from_slice(frame)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid JSON from MCP server"))?;
    frame.clear();
    Ok(value)
}

pub fn deadline(seconds: Option<u64>) -> Option<Instant> {
    seconds
        .filter(|s| *s > 0)
        .and_then(|s| Instant::now().checked_add(Duration::from_secs(s)))
}

impl Wire {
    pub fn stdio(
        reader: impl AsyncBufRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
        deadline: Option<Instant>,
        cancel: CancellationToken,
    ) -> Self {
        Self::new(
            Transport::Stdio {
                reader: Box::new(reader),
                writer: Box::new(writer),
                frame: Vec::new(),
            },
            deadline,
            cancel,
        )
    }

    pub fn http(http: Http, until: Option<Instant>, cancel: CancellationToken) -> Self {
        Self::new(Transport::Http(Box::new(http)), until, cancel)
    }

    fn new(transport: Transport, deadline: Option<Instant>, cancel: CancellationToken) -> Self {
        Self {
            transport,
            id: 0,
            late: HashSet::new(),
            protocol: Some(MODERN),
            cancel,
            deadline,
            reusable: true,
            persistent: false,
            changed: false,
        }
    }

    pub fn begin(&mut self, cancel: CancellationToken, until: Option<Instant>) {
        self.cancel = cancel;
        self.deadline = until;
    }

    pub fn reusable(&self) -> bool {
        self.reusable
    }

    pub fn modern(&self) -> bool {
        self.protocol == Some(MODERN)
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Read what a stdio server sent while no request was open. HTTP servers
    /// can only speak in reply to one.
    pub async fn drain(&mut self) -> Result<()> {
        // A server that never pauses must not hold up the call.
        let until = Instant::now() + Duration::from_millis(50);
        while Instant::now() < until {
            let Transport::Stdio { reader, frame, .. } = &mut self.transport else {
                break;
            };
            // What has not fully arrived stays in the frame.
            let Ok(read) = timeout(Duration::from_millis(1), reader.read_until(b'\n', frame)).await
            else {
                break;
            };
            let message = parse(read?, frame)?;
            if message.get("method").is_some() {
                self.unprompted(&message).await?;
            } else if let Some(id) = message["id"].as_u64() {
                self.late.remove(&id);
            }
        }
        Ok(())
    }

    /// A request or notification from the server.
    async fn unprompted(&mut self, message: &Value) -> Result<()> {
        ensure!(message["jsonrpc"] == "2.0", "Invalid MCP envelope");
        let method = &message["method"];
        let Some(id) = message.get("id") else {
            self.changed |= method == "notifications/tools/list_changed";
            return Ok(());
        };
        ensure!(
            self.protocol != Some(MODERN) && (id.is_i64() || id.is_string()),
            "Unexpected MCP request"
        );
        let reply = if method == "ping" {
            json!({"jsonrpc":"2.0","id":id,"result":{}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
        };
        self.send(&reply, None).await
    }

    pub fn challenge(&self) -> Option<crate::oauth::Challenge> {
        match &self.transport {
            Transport::Http(http) => http.challenge(),
            Transport::Stdio { .. } => None,
        }
    }

    /// Whether the last request lacked a sign-in because of the Keychain.
    pub fn unread(&self) -> bool {
        matches!(&self.transport, Transport::Http(http) if http.unread())
    }

    pub async fn close(&mut self) {
        if let Transport::Http(http) = &mut self.transport {
            let _ = timeout(Duration::from_secs(1), http.close(self.protocol)).await;
        }
    }

    pub async fn discover(&mut self) -> Result<Value> {
        match self.request("server/discover", json!({}), None).await? {
            Response::Ok(result) if supports_modern(&result) => self.identity(&result),
            _ => self.initialize().await,
        }
    }

    pub async fn initialize(&mut self) -> Result<Value> {
        self.protocol = None;
        let init = self
            .rpc(
                "initialize",
                json!({
                    "protocolVersion":LEGACY[0], "capabilities":{}, "clientInfo":client_info()
                }),
            )
            .await?;
        if self.protocol != Some(MODERN) {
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
        }
        self.identity(&init)
    }

    fn identity(&self, result: &Value) -> Result<Value> {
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
            Response::Fault(problem) => bail!("MCP {method} failed: {problem}"),
            Response::Timeout => bail!("MCP {method} timed out"),
        }
    }

    fn envelope(&mut self, method: &str, mut params: Value) -> Value {
        if self.protocol == Some(MODERN) {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":MODERN,
                "io.modelcontextprotocol/clientInfo":client_info(),
                "io.modelcontextprotocol/clientCapabilities":{}
            });
        }
        self.id += 1;
        json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params})
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        schema: Option<&Value>,
    ) -> Result<Response> {
        ensure!(!self.cancel.is_cancelled(), "MCP request cancelled");
        if self.deadline.is_some_and(|until| until <= Instant::now()) {
            // Validation may have used up the remaining time between RPCs.
            // No request is outstanding, so the connection is still clean.
            return Ok(Response::Timeout);
        }
        let modern = self.protocol == Some(MODERN);
        let request = self.envelope(method, params);
        let mut deadline = self.deadline;
        // Older stdio servers can ignore unknown methods before initialize.
        if method == "server/discover" && matches!(self.transport, Transport::Stdio { .. }) {
            let probe = Instant::now() + Duration::from_millis(150);
            deadline = Some(deadline.map_or(probe, |at| at.min(probe)));
        }
        let cancel = self.cancel.clone();
        // Never put a wire with a partial write or an outstanding reply back
        // into the pool. A matched JSON-RPC error is a complete reply.
        self.reusable = false;
        let mut sent = false;
        let cancelled = tokio::select! {
            biased;
            _ = cancel.cancelled() => true,
            _ = expired(deadline) => false,
            result = async {
                self.send(&request, schema).await?;
                sent = true;
                self.receive().await
            } => {
                if let Transport::Http(http) = &mut self.transport {
                    http.end_response();
                }
                self.reusable = result.is_ok();
                return result;
            },
        };
        if method == "server/discover" && !cancelled {
            // Queue initialize without cancelling a slow-starting server.
            self.late.insert(self.id);
            return Ok(Response::Timeout);
        }
        // Modern HTTP cancellation closes the original response stream.
        if modern && let Transport::Http(http) = &mut self.transport {
            http.end_response();
            self.reusable = self.persistent;
        } else if method != "initialize" && (sent || matches!(self.transport, Transport::Http(_))) {
            let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                "params":{"requestId":self.id}});
            let notified =
                timeout(Duration::from_millis(250), self.send(&notification, None)).await;
            if self.persistent && matches!(notified, Ok(Ok(()))) {
                if let Transport::Http(http) = &mut self.transport {
                    http.end_response();
                    self.reusable = true;
                } else if sent {
                    self.reusable = matches!(
                        timeout(Duration::from_millis(500), self.recover()).await,
                        Ok(Ok(()))
                    );
                }
            }
        }
        ensure!(!cancelled, "MCP request cancelled");
        Ok(Response::Timeout)
    }

    // Some servers finish a cancelled request with a JSON-RPC error. Others
    // omit its reply entirely. In that case verify the pipe with a harmless
    // list request and ignore any late reply to the cancelled ID.
    async fn recover(&mut self) -> Result<()> {
        if let Ok(reply) = timeout(Duration::from_millis(50), self.receive()).await {
            reply?;
            return Ok(());
        }
        self.late.insert(self.id);
        let probe = self.envelope("tools/list", json!({}));
        self.send(&probe, None).await?;
        self.receive().await?;
        Ok(())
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
                Transport::Stdio { reader, frame, .. } => {
                    // A partial frame must survive the switch from the discovery
                    // probe to initialize. A response can span multiple reads.
                    let read = reader.read_until(b'\n', frame).await?;
                    parse(read, frame)?
                }
            };
            ensure!(message["jsonrpc"] == "2.0", "Invalid MCP envelope");
            if message.get("method").is_some() {
                self.unprompted(&message).await?;
                continue;
            }
            // Several cancelled calls can still finish out of order. Ignore
            // each known late ID exactly once and reject all other mismatches.
            if message["id"]
                .as_u64()
                .is_some_and(|id| self.late.remove(&id))
            {
                if self.protocol.is_none() && supports_modern(&message["result"]) {
                    // A cold modern server answered the probe while initialize
                    // was pending. Ignore the reply to that redundant request.
                    self.protocol = Some(MODERN);
                    self.late.insert(self.id);
                    return Ok(Response::Ok(message["result"].clone()));
                }
                continue;
            }
            // A pre-initialization error can have a null ID if the server
            // rejected the method before parsing the rest of the envelope.
            let probe_error = self.id == 1
                && self.protocol == Some(MODERN)
                && message["id"].is_null()
                && message.get("error").is_some();
            ensure!(
                message["id"] == self.id || probe_error,
                "MCP response ID mismatch"
            );
            ensure!(
                message.get("result").is_some() ^ message.get("error").is_some(),
                "Ambiguous MCP response"
            );
            if let Some(error) = message.get("error") {
                return Ok(Response::Fault(fault(error)));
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

pub(super) async fn expired(deadline: Option<Instant>) {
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
    async fn a_split_modern_reply_survives_the_start_of_initialize() -> Result<()> {
        let (client, server) = duplex(2048);
        let (reader, writer) = split(client);
        let mut wire = Wire::stdio(
            BufReader::new(reader),
            writer,
            deadline(Some(2)),
            CancellationToken::new(),
        );
        let (input, mut output) = split(server);
        let mut lines = BufReader::new(input).lines();
        let peer = async {
            let discover: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
            assert_eq!(discover["method"], "server/discover");
            let result = json!({"jsonrpc":"2.0","id":discover["id"],"result":{
                "supportedVersions":[MODERN],"capabilities":{"tools":{}}
            }})
            .to_string();
            let (head, tail) = result.split_at(12);
            output.write_all(head.as_bytes()).await?;
            let init: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
            assert_eq!(init["method"], "initialize");
            let unused = json!({"jsonrpc":"2.0","id":init["id"],"error":{"code":-32601,"message":"Unknown method"}});
            output
                .write_all(format!("{tail}\n{unused}\n").as_bytes())
                .await?;
            let list: Value = serde_json::from_str(&lines.next_line().await?.unwrap())?;
            assert_eq!(list["method"], "tools/list");
            let tools = json!({"jsonrpc":"2.0","id":list["id"],"result":{"tools":[]}});
            output.write_all(format!("{tools}\n").as_bytes()).await?;
            Ok::<_, anyhow::Error>(())
        };
        let client = async {
            assert_eq!(wire.discover().await?["protocol"], MODERN);
            assert_eq!(wire.rpc("tools/list", json!({})).await?["tools"], json!([]));
            Ok::<_, anyhow::Error>(())
        };
        tokio::try_join!(client, peer)?;
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_an_inflight_call_notifies_the_correct_request() -> Result<()> {
        let cancel = CancellationToken::new();
        let (client, server) = duplex(2048);
        let (reader, writer) = split(client);
        let mut wire = Wire::stdio(
            BufReader::new(reader),
            writer,
            deadline(Some(2)),
            cancel.clone(),
        );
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

    #[tokio::test]
    async fn late_replies_to_two_cancelled_calls_do_not_break_a_recovered_session() -> Result<()> {
        let (client, server) = duplex(4096);
        let (reader, writer) = split(client);
        let mut wire = Wire::stdio(
            BufReader::new(reader),
            writer,
            None,
            CancellationToken::new(),
        );
        let (reader, mut writer) = split(server);
        let mut requests = BufReader::new(reader).lines();
        let tokens = [CancellationToken::new(), CancellationToken::new()];
        let peer = async {
            let mut delayed = Vec::new();
            for token in &tokens {
                let rpc: Value = serde_json::from_str(&requests.next_line().await?.unwrap())?;
                delayed.push(rpc["id"].clone());
                token.cancel();
                let notification: Value =
                    serde_json::from_str(&requests.next_line().await?.unwrap())?;
                assert_eq!(notification["params"]["requestId"], rpc["id"]);
                let probe: Value = serde_json::from_str(&requests.next_line().await?.unwrap())?;
                assert_eq!(probe["method"], "tools/list");
                let reply = json!({"jsonrpc":"2.0","id":probe["id"],"result":{"tools":[]}});
                writer.write_all(format!("{reply}\n").as_bytes()).await?;
            }
            let fresh: Value = serde_json::from_str(&requests.next_line().await?.unwrap())?;
            for id in delayed {
                let stale =
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32800,"message":"Cancelled"}});
                writer.write_all(format!("{stale}\n").as_bytes()).await?;
            }
            let reply = json!({"jsonrpc":"2.0","id":fresh["id"],"result":{"tools":[]}});
            writer.write_all(format!("{reply}\n").as_bytes()).await?;
            Ok::<_, anyhow::Error>(())
        };
        let client = async {
            wire.persistent = true;
            for token in &tokens {
                wire.begin(token.clone(), None);
                let error = wire.rpc("tools/call", json!({})).await.unwrap_err();
                assert!(error.to_string().contains("cancelled") && wire.reusable());
            }
            wire.begin(CancellationToken::new(), None);
            assert_eq!(wire.rpc("tools/list", json!({})).await?["tools"], json!([]));
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(3), async {
            tokio::try_join!(client, peer)
        })
        .await??;
        Ok(())
    }
}
