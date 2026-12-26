use std::{
    collections::{BTreeMap, HashSet},
    fs::{File, OpenOptions},
    io::Write,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
    sync::Arc,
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
    http::{Http, SessionLost},
    oauth::Authorization,
    wire::{Wire, deadline},
};

// user_command starts a private process group. Dropping a request before the
// process has exited must also stop any helpers started by a wrapper like npx.
struct ServerProcess(Child);

impl ServerProcess {
    // Like the worker, observe exit without reaping. The leader's PID must
    // stay reserved until we have stopped helpers in its process group.
    fn running(&self) -> bool {
        let Some(pid) = self.0.id() else { return false };
        // SAFETY: waitid inspects our direct child. A zero-initialized
        // siginfo_t has a zero PID if WNOHANG finds no exit to report.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let status = libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            );
            if status == 0 {
                info.si_pid() == 0
            } else {
                std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            }
        }
    }

    fn stop(&self) {
        if let Some(id) = self.0.id() {
            // SAFETY: the unreaped child still owns this process group ID.
            unsafe {
                libc::killpg(id as libc::pid_t, libc::SIGKILL);
            }
        }
    }

    async fn finish(mut self, graceful: bool) -> Result<()> {
        if graceful {
            let _ = timeout(Duration::from_millis(500), async {
                while self.running() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
        }
        self.stop();
        self.0.wait().await.context("Could not stop MCP server")?;
        Ok(())
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A tool list, and until when it may be used without asking again.
type Listed = (Arc<BTreeMap<String, Value>>, Option<Instant>);

pub(super) struct Session {
    configuration: String,
    // Cancelled when the owner signs out or changes the account.
    signed_out: Option<CancellationToken>,
    schemas: Option<String>,
    // The tool list, until something suggests that it changed.
    tools: Option<Listed>,
    pub(super) idle_until: Option<Instant>,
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

    fn current(&self, configuration: &str) -> bool {
        self.configuration == configuration
            && !self.signed_out.as_ref().is_some_and(|s| s.is_cancelled())
            && self.idle_until.is_none_or(|until| Instant::now() < until)
            && self.process.as_ref().is_none_or(ServerProcess::running)
    }
}

pub(super) async fn run(
    dir: &Directory,
    server: &Server,
    request: Request,
    cancel: CancellationToken,
    stderr: Option<&Path>,
    mut slot: Option<&mut Option<Session>>,
    authorization: &Authorization,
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
    let mut diagnostics = if let Some(session) = &mut previous {
        session.diagnostics.take()
    } else {
        server
            .command
            .as_ref()
            .map(|_| Diagnostics::new())
            .transpose()?
    };
    let persistent = server.persistent && slot.is_some();
    // A cold connection starts its timer after resolving the login environment.
    // A replacement after schema discovery inherits the running call's budget.
    let until = previous
        .as_ref()
        .and_then(|_| deadline(server.timeout_secs));
    // Looking tools or a schema up asks the server. A call uses the saved list.
    let mut refresh = !matches!(request, Request::Call { .. });
    // A tools/call is never replayed once a server may have run it, even when
    // the transport fails before producing a reply. A server that no longer
    // knows the session has refused it, so it goes again in a new one.
    let (mut session, result) = loop {
        let saved = previous.is_some();
        let mut session = if let Some(mut session) = previous.take() {
            session.wire.begin(cancel.clone(), until);
            session
        } else {
            let connected = connect(
                dir,
                server,
                cancel.clone(),
                diagnostics.as_ref(),
                until,
                authorization,
            )
            .await;
            let (mut wire, identity, process) = match connected {
                Ok(connected) => connected,
                Err(error) => return attach_diagnostics(&mut diagnostics, spool, Err(error)).await,
            };
            wire.persistent = persistent;
            Session {
                configuration: configuration.clone(),
                signed_out: match authorization {
                    Authorization::User(access) => Some(access.epoch().clone()),
                    _ => None,
                },
                schemas: None,
                tools: None,
                idle_until: None,
                wire,
                identity,
                process,
                diagnostics: None,
            }
        };
        if saved {
            let drained = timeout(Duration::from_millis(250), session.wire.drain()).await;
            if !matches!(drained, Ok(Ok(()))) {
                session.close(false).await?;
                continue;
            }
        }
        // The server announced this change, so it is not restarted for it.
        if session.wire.take_changed() {
            session.tools = None;
            session.schemas = None;
        }
        let kept = session
            .tools
            .as_ref()
            .filter(|(_, until)| !refresh && until.is_none_or(|until| Instant::now() < until))
            .map(|(tools, _)| tools.clone());
        let cached = kept.is_some();
        let tools = match kept {
            Some(tools) => tools,
            None => {
                let (tools, fresh_until) = match list(&mut session.wire).await {
                    Ok((tools, fresh_until)) => (Arc::new(tools), fresh_until),
                    // The server may have restarted and forgotten the saved session.
                    Err(error)
                        if saved
                            && (error.is::<SessionLost>() || !session.wire.reusable())
                            && !cancel.is_cancelled()
                            && until.is_none_or(|at| Instant::now() < at) =>
                    {
                        session.close(false).await?;
                        continue;
                    }
                    Err(error) => break (session, Err(error)),
                };
                // A change announced while the list was being read is not a
                // silent one. It stays noted and the list is read again.
                if persistent && !session.wire.changed() {
                    let schemas: Vec<_> = tools
                        .iter()
                        .map(|(name, tool)| (name, &tool["inputSchema"], &tool["outputSchema"]))
                        .collect();
                    let fingerprint = digest(&serde_json::to_vec(&schemas)?);
                    if session
                        .schemas
                        .as_ref()
                        .is_some_and(|known| *known != fingerprint)
                    {
                        session.close(true).await?;
                        continue;
                    }
                    session.schemas = Some(fingerprint);
                }
                // A list read without the owner's sign-in may be a partial one.
                session.tools = (!session.wire.unread()).then(|| (tools.clone(), fresh_until));
                tools
            }
        };
        // Read the list again before refusing a call because of a saved one.
        if cached && !fits(&configuration, &request, &session.identity, &tools) {
            refresh = true;
            previous = Some(session);
            continue;
        }
        let mut outdated = false;
        let result = dispatch(
            &mut session.wire,
            &configuration,
            &request,
            &session.identity,
            &tools,
            cached,
            &mut outdated,
        )
        .await;
        match &result {
            Err(error) if saved && error.is::<SessionLost>() && !cancel.is_cancelled() => {
                session.close(false).await?;
                continue;
            }
            // The server may have refused the call because the tool changed.
            Ok(value) if value["ok"] != false && !outdated => {}
            _ => session.tools = None,
        }
        break (session, result);
    };
    // An answer that arrived before the cancellation is still what happened.
    let result = match result {
        Err(_) if cancel.is_cancelled() => Err(anyhow!("MCP request cancelled")),
        result => result,
    };
    if let Some(slot) = slot
        && session.wire.reusable()
        && (persistent || !cancel.is_cancelled())
    {
        let result = attach_diagnostics(&mut diagnostics, spool, result).await;
        session.diagnostics = diagnostics;
        if persistent {
            session.idle_until = deadline(Some(server.idle_timeout_secs()));
        }
        *slot = Some(session);
        return result;
    }
    // The call has ended. Failing to close its server does not undo it.
    if let Err(error) = session
        .close(result.is_ok() && !cancel.is_cancelled())
        .await
    {
        eprintln!("Unable to close an MCP session: {error}");
    }
    attach_diagnostics(&mut diagnostics, spool, result).await
}

async fn connect(
    dir: &Directory,
    server: &Server,
    cancel: CancellationToken,
    diagnostics: Option<&Diagnostics>,
    until: Option<Instant>,
    authorization: &Authorization,
) -> Result<(Wire, Value, Option<ServerProcess>)> {
    let launch_deadline = || until.or_else(|| deadline(server.timeout_secs));
    if let Some(url) = &server.url {
        let http = Http::new(url, &server.headers, authorization.clone()).await?;
        let mut wire = Wire::http(http, launch_deadline(), cancel);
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
    let deadline = launch_deadline();
    let mut initialize_first = false;
    loop {
        ensure!(!cancel.is_cancelled(), "MCP request cancelled");
        ensure!(
            deadline.is_none_or(|at| at > Instant::now()),
            "MCP request timed out before server launch"
        );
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

/// Add the server's new stderr to the result. The call may have changed
/// something outside, so a problem with its log is reported beside the result.
async fn attach_diagnostics(
    diagnostics: &mut Option<Diagnostics>,
    spool: Option<File>,
    result: Result<Value>,
) -> Result<Value> {
    let Some(diagnostics) = diagnostics else {
        return result;
    };
    let limit = if result.is_ok() { 8192 } else { 1500 };
    let mut tail = vec![];
    let archived = archive_diagnostics(diagnostics, spool, limit, &mut tail).await;
    let text = String::from_utf8_lossy(&tail);
    let mut value = match result {
        Ok(value) => value,
        Err(error) if tail.is_empty() => return Err(error),
        Err(error) => bail!("{error}\n{text}"),
    };
    match archived {
        Ok(0) => return Ok(value),
        Ok(length) => value["stderr_bytes"] = json!(length),
        Err(error) => value["stderr_error"] = json!(error.to_string()),
    }
    value["stderr"] = json!(text);
    Ok(value)
}

/// Returns the number of new bytes, after reading their end into `tail`.
async fn archive_diagnostics(
    diagnostics: &mut Diagnostics,
    spool: Option<File>,
    limit: u64,
    tail: &mut Vec<u8>,
) -> Result<u64> {
    let metadata = diagnostics.file.metadata()?;
    let end = metadata.len();
    let start = std::mem::replace(&mut diagnostics.offset, end);
    let length = end.saturating_sub(start);
    if length == 0 {
        return Ok(0);
    }
    let size = length.min(limit);
    let mut last = vec![0; size as usize];
    diagnostics.file.read_exact_at(&mut last, end - size)?;
    *tail = last;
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
            // Reclaim fully archived blocks without moving the child's file
            // offset or disturbing bytes it wrote after our snapshot. Volumes
            // without hole punching keep the temporary file until exit.
            let block = metadata.blksize().max(1);
            let first = start / block * block;
            let last = end / block * block;
            if last > first {
                let hole = libc::fpunchhole_t {
                    fp_flags: 0,
                    reserved: 0,
                    fp_offset: first as libc::off_t,
                    fp_length: (last - first) as libc::off_t,
                };
                // SAFETY: the fd remains open and hole describes a range
                // within the prefix just copied to the caller's spool.
                unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &hole) };
            }
            Ok::<_, std::io::Error>(())
        })
        .await??;
    }
    Ok(length)
}

fn version(configuration: &str, identity: &Value, tool: &Value) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        configuration,
        identity,
        tool,
    ))?))
}

/// Whether a call can go out as it is, judging by this tool list.
fn fits(
    configuration: &str,
    request: &Request,
    identity: &Value,
    tools: &BTreeMap<String, Value>,
) -> bool {
    let Request::Call {
        tool,
        version: expected,
        arguments,
        ..
    } = request
    else {
        return true;
    };
    tools.get(tool).is_some_and(|tool| {
        expected.as_ref().is_none_or(|expected| {
            version(configuration, identity, tool).is_ok_and(|v| v == *expected)
        }) && arguments_fit(&tool["inputSchema"], arguments.as_ref()).unwrap_or(false)
    })
}

fn arguments_fit(schema: &Value, arguments: Option<&Value>) -> Result<bool> {
    let empty = json!({});
    let arguments = arguments.unwrap_or(&empty);
    Ok(arguments.is_object() && validator(schema)?.is_valid(arguments))
}

async fn dispatch(
    wire: &mut Wire,
    configuration: &str,
    request: &Request,
    identity: &Value,
    tools: &BTreeMap<String, Value>,
    cached: bool,
    // Set when the saved list turns out to be out of date.
    outdated: &mut bool,
) -> Result<Value> {
    let summary = |tool: &Value| -> Result<Value> {
        let version = version(configuration, identity, tool)?;
        Ok(json!({
            "name":tool["name"],"description":tool["description"],
            "annotations":tool["annotations"], "version":version
        }))
    };
    let (server_name, tool_name) = match request {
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
    } = request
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
        arguments_fit(schema, arguments.as_ref())?,
        "MCP arguments do not match the tool schema"
    );
    let empty = json!({});
    let arguments = arguments.as_ref().unwrap_or(&empty);
    let output = tool.get("outputSchema").map(validator).transpose()?;
    let result = wire.call(tool_name, arguments, schema).await?;
    let success = match result.get("isError") {
        None => true,
        Some(flag) => !flag.as_bool().context("Invalid MCP tool status")?,
    };
    if success && let Some(validator) = output {
        let structured = result.get("structuredContent");
        let mut valid = structured.is_some_and(|value| validator.is_valid(value));
        // A saved schema may be out of date. Reading the list runs nothing.
        if !valid && cached {
            *outdated = true;
        }
        if !valid
            && cached
            && let Ok((current, _)) = list(wire).await
            && let Some(tool) = current.get(tool_name)
        {
            valid = match tool.get("outputSchema") {
                None => true,
                Some(schema) => {
                    let current = self::validator(schema)?;
                    structured.is_some_and(|value| current.is_valid(value))
                }
            };
        }
        ensure!(
            valid,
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
    if wire.unread() {
        selected["note"] = json!(
            "The saved sign-in could not be read from Keychain, so this call ran without one. The owner can allow Helix to use its Keychain item."
        );
    }
    Ok(selected)
}

/// The server's tools, and until when they stay fresh. Legacy servers announce
/// changes. Protocol 2026-07-28 does so only on a subscription, which Helix does
/// not open, so its list lasts for the shortest `ttlMs` of its pages.
async fn list(wire: &mut Wire) -> Result<(BTreeMap<String, Value>, Option<Instant>)> {
    let mut tools = BTreeMap::new();
    let mut fresh_until: Option<Instant> = None;
    let mut cursors = HashSet::new();
    let mut params = json!({});
    loop {
        let page = wire.rpc("tools/list", params).await?;
        if wire.modern() {
            let ttl = Duration::from_millis(page["ttlMs"].as_u64().unwrap_or(0));
            if let Some(expires) = Instant::now().checked_add(ttl) {
                fresh_until = Some(fresh_until.map_or(expires, |until| until.min(expires)));
            }
        }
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
            return Ok((tools, fresh_until));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn expired_rotation_budget_prevents_another_launch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("data");
        let cwd = temp.path().join("workspace");
        std::fs::create_dir(&data)?;
        std::fs::create_dir(&cwd)?;
        let directory = Directory::new(&data, &cwd)?;
        // An attempted spawn would return ENOENT instead of the budget error.
        let server: Server = serde_json::from_value(json!({"command":cwd.join("missing")}))?;
        let diagnostics = Diagnostics::new()?;
        let error = connect(
            &directory,
            &server,
            CancellationToken::new(),
            Some(&diagnostics),
            Some(Instant::now()),
            &Authorization::None,
        )
        .await
        .err()
        .unwrap();
        assert!(error.to_string().contains("timed out"), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn a_completed_call_keeps_its_result_when_stderr_cannot_be_saved() -> Result<()> {
        let mut diagnostics = Some(Diagnostics::new()?);
        diagnostics
            .as_ref()
            .unwrap()
            .file
            .try_clone()?
            .write_all(b"warning")?;
        let temp = tempfile::NamedTempFile::new()?;
        let refuses_writes = File::open(temp.path())?;
        let result = attach_diagnostics(
            &mut diagnostics,
            Some(refuses_writes),
            Ok(json!({"content":"sent"})),
        )
        .await?;
        assert_eq!(result["content"], "sent");
        assert_eq!(result["stderr"], "warning");
        assert!(result["stderr_error"].is_string(), "{result}");
        Ok(())
    }

    #[tokio::test]
    async fn archived_diagnostics_release_disk_blocks_and_keep_the_child_write_offset() -> Result<()>
    {
        let mut diagnostics = Some(Diagnostics::new()?);
        let mut writer = diagnostics.as_ref().unwrap().file.try_clone()?;
        let data = vec![b'X'; 512 * 1024 + 47];
        writer.write_all(&data)?;
        let allocated = writer.metadata()?.blocks();
        let spool = tempfile::tempfile()?;
        let result =
            attach_diagnostics(&mut diagnostics, Some(spool.try_clone()?), Ok(json!({}))).await?;
        assert_eq!(result["stderr_bytes"], data.len());
        let mut copy = vec![0; data.len()];
        spool.read_exact_at(&mut copy, 0)?;
        assert_eq!(copy, data);
        // Check reclamation on APFS. Other filesystems may legitimately
        // lack hole punching and must still keep both archives intact.
        let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: the fd is open and fstatfs initializes volume on success.
        let filesystem = unsafe {
            assert_eq!(libc::fstatfs(writer.as_raw_fd(), volume.as_mut_ptr()), 0);
            volume.assume_init().f_fstypename.map(|c| c as u8)
        };
        if filesystem.starts_with(b"apfs\0") {
            assert!(writer.metadata()?.blocks() < allocated);
        }
        writer.write_all(b"new bytes")?;
        let result = attach_diagnostics(&mut diagnostics, None, Ok(json!({}))).await?;
        assert_eq!(result["stderr"], "new bytes");
        Ok(())
    }
}

#[cfg(test)]
mod fuzz;
