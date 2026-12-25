//! The tool list is read once per MCP session and again when it may have
//! changed. Loopback and stdio servers only.
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Result, ensure};
use helix_extensions::Pool;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::{Duration, timeout},
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Behavior {
    /// The one tool that the server has.
    tool: String,
    /// Methods received, without the handshake.
    seen: Vec<String>,
    /// Calls that reached a tool.
    executed: usize,
    /// Change the tool while answering the next call, and say so before it.
    change_during_call: Option<&'static str>,
    /// The ID of the legacy session, if the server keeps one.
    session: Option<usize>,
    output_schema: Option<Value>,
}

struct Server {
    behavior: Arc<Mutex<Behavior>>,
    address: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn start(legacy: bool) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let behavior = Arc::new(Mutex::new(Behavior {
            tool: "save".into(),
            session: legacy.then_some(1),
            ..Default::default()
        }));
        let shared = behavior.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = answer(stream, &shared).await;
            }
        });
        Ok(Self {
            behavior,
            address,
            task,
        })
    }

    fn change<T>(&self, f: impl FnOnce(&mut Behavior) -> T) -> T {
        f(&mut self.behavior.lock().unwrap())
    }

    fn seen(&self) -> Vec<String> {
        self.change(|b| std::mem::take(&mut b.seen))
    }
}

async fn answer(stream: TcpStream, behavior: &Mutex<Behavior>) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        ensure!(reader.read_line(&mut headers).await? > 0);
    }
    let headers = headers.to_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(Ok(0), str::parse)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await?;
    let message: Value = serde_json::from_slice(&body).unwrap_or_default();
    let reply = respond(&headers, &message, &mut behavior.lock().unwrap());
    reader.get_mut().write_all(reply.as_bytes()).await?;
    Ok(())
}

fn respond(headers: &str, message: &Value, b: &mut Behavior) -> String {
    let http = |status: &str, extra: &str, kind: &str, body: String| {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let empty = |status: &str| http(status, "", "application/json", String::new());
    let Some(method) = message["method"].as_str() else {
        return empty("204 No Content");
    };
    if let Some(current) = b.session {
        match method {
            "server/discover" => return empty("501 Not Implemented"),
            "initialize" => {}
            _ if !headers.contains(&format!("mcp-session-id: session-{current}\r\n")) => {
                return empty("404 Not Found");
            }
            _ => {}
        }
    }
    let mut extra = String::new();
    let mut notice = false;
    let outcome = match method {
        "server/discover" => {
            Ok(json!({"supportedVersions":["2026-07-28"],"capabilities":{"tools":{}}}))
        }
        "initialize" => {
            extra = format!("Mcp-Session-Id: session-{}\r\n", b.session.unwrap_or(0));
            Ok(json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}))
        }
        "notifications/initialized" => return empty("202 Accepted"),
        "tools/list" => {
            b.seen.push(method.into());
            let mut tool = json!({"name":b.tool,"inputSchema":{"type":"object"}});
            if let Some(schema) = &b.output_schema {
                tool["outputSchema"] = schema.clone();
            }
            Ok(json!({"tools":[tool]}))
        }
        "tools/call" => {
            b.seen.push(method.into());
            if let Some(next) = b.change_during_call.take() {
                b.tool = next.into();
                notice = true;
            }
            if message["params"]["name"] != b.tool.as_str() && !notice {
                Err(json!({"code":-32602,"message":"Unknown tool"}))
            } else {
                b.executed += 1;
                Ok(json!({"content":[{"type":"text","text":"Saved"}],"structuredContent":{"n":1}}))
            }
        }
        _ => Err(json!({"code":-32601,"message":"Method not found"})),
    };
    let mut reply = json!({"jsonrpc":"2.0","id":message["id"]});
    match outcome {
        Ok(result) => reply["result"] = result,
        Err(error) => reply["error"] = error,
    }
    if notice {
        let changed = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
        let events = format!("data: {changed}\n\ndata: {reply}\n\n");
        return http("200 OK", &extra, "text/event-stream", events);
    }
    http("200 OK", &extra, "application/json", reply.to_string())
}

struct Project {
    _temp: TempDir,
    root: PathBuf,
    cwd: PathBuf,
    pool: Pool,
}

impl Project {
    fn new(server: Value) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let root = dir.join("private");
        let cwd = dir.join("project");
        fs::create_dir_all(root.join("extensions"))?;
        fs::create_dir(&cwd)?;
        fs::write(
            root.join("extensions/mcp.json"),
            json!({"mcpServers":{"test":server}}).to_string(),
        )?;
        Ok(Self {
            _temp: temp,
            root,
            cwd,
            pool: Pool::default(),
        })
    }

    async fn request(&mut self, args: Value) -> Result<Value> {
        let sessions = self.pool.for_run("run", &self.root, &self.cwd);
        let log = tempfile::tempdir_in(&self.root)?;
        timeout(
            Duration::from_secs(8),
            sessions.execute(
                args,
                CancellationToken::new(),
                &log.path().join("stderr"),
                &Semaphore::new(1),
            ),
        )
        .await?
    }

    async fn call(&mut self, tool: &str) -> Result<Value> {
        self.request(json!({"op":"call","server":"test","tool":tool}))
            .await
    }
}

fn http(server: &Server) -> Result<Project> {
    Project::new(json!({"type":"http","url":format!("http://{}/mcp", server.address)}))
}

const LIST: &str = "tools/list";
const CALL: &str = "tools/call";

#[tokio::test]
async fn the_tool_list_is_read_once_and_again_on_request() -> Result<()> {
    let server = Server::start(false).await?;
    let mut project = http(&server)?;
    for _ in 0..3 {
        project.call("save").await?;
    }
    assert_eq!(server.seen(), [LIST, CALL, CALL, CALL]);
    // Looking tools or a schema up always asks the server.
    project
        .request(json!({"op":"tools","server":"test"}))
        .await?;
    project
        .request(json!({"op":"schema","server":"test","tool":"save"}))
        .await?;
    assert_eq!(server.seen(), [LIST, LIST]);
    Ok(())
}

#[tokio::test]
async fn a_change_notice_during_a_call_refreshes_the_list_before_the_next() -> Result<()> {
    let server = Server::start(false).await?;
    let mut project = http(&server)?;
    project.call("save").await?;
    server.seen();
    server.change(|b| b.change_during_call = Some("store"));
    project.call("save").await?;
    assert_eq!(server.seen(), [CALL]);
    project.call("store").await?;
    assert_eq!(server.seen(), [LIST, CALL]);
    Ok(())
}

#[tokio::test]
async fn an_unknown_tool_error_drops_the_list_without_repeating_the_call() -> Result<()> {
    let server = Server::start(false).await?;
    let mut project = http(&server)?;
    project.call("save").await?;
    server.seen();
    // This server never says that its tools changed.
    server.change(|b| b.tool = "store".into());
    let error = project.call("save").await.unwrap_err().to_string();
    assert!(error.contains("Unknown tool"), "{error}");
    assert_eq!(server.seen(), [CALL]);
    let error = project.call("save").await.unwrap_err().to_string();
    assert!(error.contains("no longer available"), "{error}");
    assert_eq!(server.seen(), [LIST]);
    project.call("store").await?;
    assert_eq!(server.change(|b| b.executed), 2);
    Ok(())
}

#[tokio::test]
async fn a_call_that_does_not_fit_the_saved_list_reads_it_again_first() -> Result<()> {
    let server = Server::start(false).await?;
    let mut project = http(&server)?;
    project.call("save").await?;
    server.seen();
    server.change(|b| b.tool = "store".into());
    // A tool that the saved list lacks may be new.
    project.call("store").await?;
    assert_eq!(server.seen(), [LIST, CALL]);
    Ok(())
}

#[tokio::test]
async fn a_new_output_schema_is_read_before_a_result_is_refused() -> Result<()> {
    let server = Server::start(false).await?;
    server.change(|b| b.output_schema = Some(json!({"type":"object","required":["old"]})));
    let mut project = http(&server)?;
    assert!(project.call("save").await.is_err());
    server.change(|b| b.output_schema = None);
    project.call("save").await?;
    server.seen();
    server.change(|b| b.output_schema = Some(json!({"type":"object","required":["n"]})));
    project
        .request(json!({"op":"tools","server":"test"}))
        .await?;
    server.change(|b| b.output_schema = None);
    server.seen();
    // The saved schema wants `n`, which the server still sends.
    project.call("save").await?;
    assert_eq!(server.seen(), [CALL]);
    Ok(())
}

#[tokio::test]
async fn a_lost_http_session_is_replaced_and_its_list_read_again() -> Result<()> {
    let server = Server::start(true).await?;
    let mut project = http(&server)?;
    project.call("save").await?;
    assert_eq!(server.seen(), [LIST, CALL]);
    server.change(|b| b.session = Some(2));
    project.call("save").await?;
    // The server refused the first request without running it.
    assert_eq!(server.seen(), [LIST, CALL]);
    assert_eq!(server.change(|b| b.executed), 2);
    Ok(())
}

/// A stdio server that records each tool list request.
const STDIO: &str = r#"#!/bin/sh
tool=save
while IFS= read -r line; do
    id=${line#*\"id\":}
    id=${id%%,*}
    case "$line" in
        *'"method":"server/discover"'*)
            result='{"supportedVersions":["2026-07-28"],"capabilities":{"tools":{"listChanged":true}}}' ;;
        *'"method":"tools/list"'*)
            echo list >> lists.txt
            result='{"tools":[{"name":"'$tool'","inputSchema":{"type":"object"}}]}' ;;
        *'"method":"tools/call"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"Saved"}]}}\n' "$id"
            if [ -f change ]; then
                rm change
                tool=store
                printf '{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}\n'
                echo changed > changed
            fi
            continue ;;
        *) continue ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;

#[tokio::test]
async fn a_change_notice_between_calls_is_read_before_the_next() -> Result<()> {
    for persistent in [false, true] {
        let mut project = Project::new(json!({"command":"/bin/sh","persistent":persistent}))?;
        let script = project.root.join("server");
        fs::write(&script, STDIO)?;
        fs::write(
            project.root.join("extensions/mcp.json"),
            json!({"mcpServers":{"test":{
                "command":"/bin/sh","args":[script],"persistent":persistent
            }}})
            .to_string(),
        )?;
        let lists = project.cwd.join("lists.txt");
        let count = || fs::read_to_string(&lists).map(|s| s.lines().count());
        project.call("save").await?;
        project.call("save").await?;
        assert_eq!(count()?, 1);
        fs::write(project.cwd.join("change"), "")?;
        project.call("save").await?;
        // The notice follows the answer, while nothing is being read.
        timeout(Duration::from_secs(5), async {
            while !project.cwd.join("changed").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        // A change that the server announced does not restart it, which
        // would bring the old tools back.
        project.call("store").await?;
        assert_eq!(count()?, 2);
        let error = project.call("save").await.unwrap_err().to_string();
        assert!(error.contains("no longer available"), "{error}");
        project.pool.shutdown().await;
    }
    Ok(())
}
