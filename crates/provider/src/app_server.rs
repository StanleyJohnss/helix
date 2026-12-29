//! Experimental managed-login provider. One child process owns one active
//! conversation. The service owns local tools; never replay an ambiguous turn.
mod media;
mod turn;

use anyhow::{Context, Result, bail, ensure};
pub use media::media_parts;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
pub use turn::Reply;
use turn::Turn;

pub const MODEL: &str = "gpt-6.3-astra";

pub struct Server {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    seq: u64,
}

pub struct Thread {
    id: String,
    total: Option<Value>,
    ready: bool,
}

pub struct Capabilities {
    pub plan: String,
    pub generation: bool,
    pub audio: bool,
    pub image: bool,
}

impl Server {
    /// The caller supplies a private, dedicated profile, never ~/.codex.
    pub async fn open(server: &Path, profile: &Path, cwd: &Path) -> Result<Self> {
        ensure!(
            profile.is_absolute() && server.is_absolute() && cwd.is_absolute(),
            "Expected absolute app-server paths"
        );
        for name in ["codex-code-mode-host", "codex-exec-server"] {
            ensure!(
                server.with_file_name(name).is_file(),
                "Missing {name}. Use the full app-server package."
            );
        }
        let mut child = Command::new(server)
            .args([
                "--forced-login-method",
                "chatgpt",
                "-c",
                r#"cli_auth_credentials_store="file""#,
            ])
            .current_dir(cwd)
            .env("CODEX_HOME", profile)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut client = Self {
            lines: BufReader::new(child.stdout.take().context("Missing app-server stdout")?)
                .lines(),
            child,
            seq: 0,
        };
        let client_info = json!({
            "name":"helix_media_eval", "title":"Helix Media Evaluation",
            "version":env!("CARGO_PKG_VERSION")
        });
        client
            .call(
                "initialize",
                json!({
                    "clientInfo":client_info, "capabilities":{"experimentalApi":true}
                }),
            )
            .await?;
        client.send(json!({"method":"initialized"})).await?;
        Ok(client)
    }

    async fn send(&mut self, msg: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&msg)?;
        bytes.push(b'\n');
        self.child
            .stdin
            .as_mut()
            .context("App-server is not running")?
            .write_all(&bytes)
            .await?;
        Ok(())
    }

    async fn next(&mut self) -> Result<Value> {
        let line = self
            .lines
            .next_line()
            .await?
            .context("App-server disconnected")?;
        let msg: Value = serde_json::from_str(&line)?;
        ensure!(msg["method"] != "model/rerouted", "Unexpected model switch");
        ensure!(
            msg["method"] != "account/updated"
                || msg["params"]["authMode"].is_null()
                || msg["params"]["authMode"] == "chatgpt",
            "Unexpected account type"
        );
        Ok(msg)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let mut request = json!({"method":method,"id":self.seq});
        request["params"] = params;
        self.send(request).await?;
        timeout(Duration::from_secs(90), async {
            loop {
                let mut msg = self.next().await?;
                if msg["method"].is_string() {
                    ensure!(
                        msg["id"].is_null(),
                        "Unexpected app-server request during {method}"
                    );
                    continue;
                }
                ensure!(msg["id"] == self.seq, "Unexpected app-server RPC reply");
                // RPC errors can contain URLs, user content or full data URIs.
                ensure!(
                    msg.get("result").is_some(),
                    "{method} failed (RPC code {:?})",
                    msg["error"]["code"].as_i64()
                );
                return Ok(msg["result"].take());
            }
        })
        .await
        .context("App-server did not reply")?
    }

    async fn account(&mut self) -> Result<Value> {
        Ok(self
            .call("account/read", json!({"refreshToken":false}))
            .await?["account"]
            .take())
    }

    pub async fn login(&mut self) -> Result<Capabilities> {
        ensure!(
            self.account().await?.is_null(),
            "Expected an empty evaluation profile"
        );
        let login = self
            .call("account/login/start", json!({"type":"chatgpt"}))
            .await?;
        let url = reqwest::Url::parse(login["authUrl"].as_str().context("Missing sign-in URL")?)?;
        ensure!(
            url.scheme() == "https"
                && matches!(url.host_str(), Some("auth.openai.com" | "chatgpt.com")),
            "Unexpected sign-in destination"
        );
        crate::oauth::launch(&url)?;
        timeout(Duration::from_secs(360), async {
            loop {
                let msg = self.next().await?;
                if msg["method"] == "account/login/completed" {
                    ensure!(
                        login["loginId"].is_string()
                            && msg["params"]["loginId"] == login["loginId"]
                            && msg["params"]["success"] == true,
                        "App-server sign-in failed"
                    );
                    return Ok::<_, anyhow::Error>(());
                }
            }
        })
        .await
        .context("Sign-in timed out")??;
        self.capabilities().await
    }

    pub async fn capabilities(&mut self) -> Result<Capabilities> {
        let account = self.account().await?;
        ensure!(
            account["type"] == "chatgpt",
            "Expected managed ChatGPT sign-in"
        );
        let caps = self
            .call("modelProvider/capabilities/read", json!({}))
            .await?;
        let mut cursor = Value::Null;
        loop {
            let models = self
                .call("model/list", json!({"includeHidden":true,"cursor":cursor}))
                .await?;
            if let Some(model) = models["data"]
                .as_array()
                .context("Missing catalog")?
                .iter()
                .find(|m| m["model"] == MODEL)
            {
                let modes = model["inputModalities"]
                    .as_array()
                    .context("Missing input types")?;
                return Ok(Capabilities {
                    plan: account["planType"].as_str().unwrap_or("unknown").into(),
                    generation: caps["imageGeneration"] == true,
                    audio: modes.iter().any(|v| v == "audio"),
                    image: modes.iter().any(|v| v == "image"),
                });
            }
            cursor = models["nextCursor"].clone();
            ensure!(cursor.is_string(), "Astra is not listed on this account");
        }
    }

    pub async fn logout(&mut self) -> Result<()> {
        if !self.account().await?.is_null() {
            self.call("account/logout", json!({})).await?;
        }
        ensure!(
            self.account().await?.is_null(),
            "Could not confirm app-server sign-out"
        );
        Ok(())
    }

    pub async fn stop(&mut self) -> Result<()> {
        self.child.stdin = None;
        match timeout(Duration::from_secs(10), self.child.wait()).await {
            Ok(status) => ensure!(status?.success(), "App-server stopped unexpectedly"),
            Err(_) => {
                self.child.kill().await?;
                bail!("App-server did not shut down cleanly");
            }
        }
        Ok(())
    }

    pub async fn start(
        &mut self,
        cwd: &Path,
        instructions: &str,
        tools: Vec<Value>,
        replace_base: bool,
    ) -> Result<Thread> {
        let mut params = json!({
            "cwd":cwd,"model":MODEL,"allowProviderModelFallback":false,"ephemeral":false,
            "dynamicTools":tools
        });
        params[if replace_base {
            "baseInstructions"
        } else {
            "developerInstructions"
        }] = instructions.into();
        let response = self.call("thread/start", params).await?;
        ensure!(
            response["model"] == MODEL && response["modelProvider"] == "openai",
            "Unexpected model or provider"
        );
        Ok(Thread {
            id: response["thread"]["id"]
                .as_str()
                .context("No thread ID")?
                .to_owned(),
            total: None,
            ready: true,
        })
    }

    pub async fn resume(&mut self, thread: &Thread) -> Result<()> {
        ensure!(thread.ready, "Cannot replay an uncertain turn");
        let response = self
            .call(
                "thread/resume",
                json!({"threadId":thread.id,"excludeTurns":true,"model":MODEL}),
            )
            .await?;
        ensure!(
            response["model"] == MODEL
                && response["modelProvider"] == "openai"
                && response["thread"]["id"] == thread.id,
            "Wrong resumed conversation"
        );
        Ok(())
    }

    pub async fn respond<F, Fut>(
        &mut self,
        thread: &mut Thread,
        input: Vec<Value>,
        cancel: &CancellationToken,
        mut dispatch: F,
    ) -> Result<Reply>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<Value>>,
    {
        ensure!(
            thread.ready && !cancel.is_cancelled(),
            "Turn cancelled or previous outcome uncertain"
        );
        thread.ready = false;
        let mut params = json!({"threadId":thread.id,"effort":"low"});
        params["input"] = Value::Array(input);
        let start = self.call("turn/start", params).await?;
        let id = start["turn"]["id"].as_str().context("No turn ID")?;
        let mut turn = Turn::new(&thread.id, id, thread.total.take());
        let mut seen = std::collections::HashSet::new();
        loop {
            let msg = tokio::select! {
                biased;
                _=cancel.cancelled()=>{
                    let _=timeout(Duration::from_secs(5),self.call("turn/interrupt",json!({"threadId":thread.id,"turnId":id}))).await;
                    bail!("App-server turn cancelled");
                }
                msg=timeout(Duration::from_secs(900),self.next())=>msg.context("App-server stream timed out")??,
            };
            let method = msg["method"]
                .as_str()
                .context("Unexpected app-server response")?;
            let params = &msg["params"];
            if !msg["id"].is_null() {
                if method == "item/tool/call" {
                    ensure!(
                        params["threadId"] == thread.id
                            && params["turnId"] == id
                            && params["namespace"] == "helix",
                        "Unexpected app-server tool scope"
                    );
                    let call = params["callId"].as_str().context("Missing call ID")?;
                    ensure!(
                        seen.insert(call.to_owned()),
                        "Duplicate app-server tool call"
                    );
                    let result = dispatch(params.clone()).await?;
                    self.send(json!({"id":msg["id"],"result":result})).await?;
                } else {
                    self.send(json!({"id":msg["id"],"error":{"code":-32601,"message":"No interactive client in this evaluation"}})).await?;
                }
            } else if turn.event(method, params)? {
                let reply = turn.finish()?;
                thread.total = Some(reply.total.clone());
                thread.ready = true;
                return Ok(reply);
            }
        }
    }
}
