//! Local macOS jobs. The service owns credentials, history and cancellation.
mod launch;
pub use launch::{check_install_path, project_root, user_command, user_env};

mod bridge;
pub use bridge::{CodeTools, ToolReply};
mod capture;
pub mod copy;
mod fetch;
pub use fetch::{FetchPlan, fetch_plan, locked_packages};
mod limits;
mod process;
mod proxy;
mod sandbox;
mod scratch;
pub use sandbox::Sandbox;
mod within;
pub use scratch::Scratch;
pub use within::resolve_within;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

type Jobs = Arc<Mutex<HashMap<String, Live>>>;

struct Live {
    pid: libc::pid_t,
    input: Option<mpsc::Sender<Input>>,
}

struct Input {
    data: String,
    eof: bool,
    expires: tokio::time::Instant,
    complete: oneshot::Sender<Result<()>>,
}

#[derive(Clone, Default)]
pub struct Worker {
    jobs: Jobs,
    private: Option<PathBuf>,
    notes: Option<PathBuf>,
    scratch: Option<Arc<Scratch>>,
    sandbox: Option<Sandbox>,
    disk_floor: Option<u64>,
}

fn scratch_relative(path: &Path) -> Option<&Path> {
    ["$HELIX_SCRATCH", "${HELIX_SCRATCH}"]
        .into_iter()
        .find_map(|prefix| path.strip_prefix(prefix).ok())
}

/// Only request a per-run temporary directory when a file operation uses it.
pub fn needs_scratch(args: &Value) -> bool {
    match args["op"].as_str() {
        Some("bash" | "code") => true,
        Some("image" | "wait_file") => args["path"]
            .as_str()
            .is_some_and(|name| scratch_relative(Path::new(name)).is_some()),
        _ => false,
    }
}

impl Worker {
    /// Jobs run in the macOS sandbox without network access by default.
    pub fn new() -> Self {
        Self {
            sandbox: Some(Sandbox::default()),
            ..Self::default()
        }
    }

    pub fn with_private_root(path: &Path) -> Result<Self> {
        ensure!(path.is_dir(), "Missing Helix data directory");
        Ok(Self {
            private: Some(path.canonicalize()?),
            ..Self::new()
        })
    }

    /// Stop confined processes that outlived a crashed service. Call once, at
    /// start, while this service holds the lock on its data folder.
    pub fn stop_orphans(&self) {
        if let Some(private) = &self.private {
            limits::stop_all(&limits::service_marker(private));
        }
    }

    /// Free space at which confined jobs stop. Only tests change it.
    #[doc(hidden)]
    pub fn with_disk_floor(&self, bytes: u64) -> Self {
        Self {
            disk_floor: Some(bytes),
            ..self.clone()
        }
    }

    /// Choose the confinement for later jobs. `None` runs them with the
    /// user's full file, network and environment access.
    pub fn with_sandbox(&self, sandbox: Option<Sandbox>) -> Self {
        Self {
            sandbox,
            ..self.clone()
        }
    }

    pub fn sandbox(&self) -> Option<Sandbox> {
        self.sandbox
    }

    /// The service may expose one dedicated work area containing only the
    /// model's editable context and notes. Never take this path from the model.
    pub fn with_context_dir(&self, path: &Path) -> Result<Self> {
        let notes = path.canonicalize().context("Missing notes directory")?;
        ensure!(
            path == notes && notes.is_dir() && notes.components().count() > 3,
            "Use the real notes directory"
        );
        let private = self
            .private
            .as_ref()
            .context("Missing Helix data directory")?;
        ensure!(
            notes.parent() == Some(private.join("working-memory").as_path()),
            "Invalid notes directory"
        );
        Ok(Self {
            notes: Some(notes),
            ..self.clone()
        })
    }

    /// Keep a shared lease until every clone assigned to this job is dropped.
    /// Monthly cleanup requires a separate, exclusive descriptor lock.
    pub fn with_scratch(&self, scratch: Scratch) -> Result<Self> {
        scratch
            .directory()
            .try_lock_shared()
            .context("Scratch folder is busy")?;
        scratch.verify(
            self.private
                .as_deref()
                .context("Missing Helix data directory")?,
        )?;
        Ok(Self {
            scratch: Some(Arc::new(scratch)),
            ..self.clone()
        })
    }

    // Expand directory prefixes without evaluating a filename as shell input.
    // Resolve symlinks later in the worker, where the project is the cwd.
    async fn input_path(&self, name: &str) -> Result<PathBuf> {
        let path = Path::new(name);
        if let Some(relative) = scratch_relative(path) {
            let scratch = self
                .scratch
                .as_ref()
                .context("Missing run scratch directory")?;
            return Ok(scratch.path().join(relative));
        }
        for prefix in ["$TMPDIR", "${TMPDIR}"] {
            if let Ok(relative) = path.strip_prefix(prefix) {
                let temporary = user_env("TMPDIR")
                    .await
                    .context("Missing temporary directory")?;
                return Ok(PathBuf::from(temporary).join(relative));
            }
        }
        for prefix in ["~", "$HOME", "${HOME}"] {
            if let Ok(relative) = path.strip_prefix(prefix) {
                return Ok(std::env::home_dir()
                    .context("Missing home directory")?
                    .join(relative));
            }
        }
        Ok(path.to_owned())
    }

    /// The service supplies a fresh job ID and a fresh path in its private
    /// storage. Only arguments are model controlled. Always scope control()
    /// to the owning run before calling it.
    pub async fn execute(
        &self,
        job_id: &str,
        cwd: &Path,
        output: &Path,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<Value> {
        self.execute_with_tools(job_id, cwd, output, args, cancel, None)
            .await
    }

    pub async fn execute_with_tools(
        &self,
        job_id: &str,
        cwd: &Path,
        output: &Path,
        args: Value,
        cancel: CancellationToken,
        tools: Option<&mut dyn CodeTools>,
    ) -> Result<Value> {
        ensure!(!job_id.is_empty(), "Missing job ID");
        ensure!(!cancel.is_cancelled(), "Job cancelled before launch");
        let root = launch::workspace(cwd, self.private.as_deref())?;
        if let Some(scratch) = &self.scratch {
            scratch.verify(
                self.private
                    .as_deref()
                    .context("Missing Helix data directory")?,
            )?;
        }
        if let Some(notes) = &self.notes {
            ensure!(
                notes.canonicalize()? == *notes
                    && !root.starts_with(notes)
                    && !notes.starts_with(&root),
                "Invalid notes directory"
            );
        }
        let parent = output
            .parent()
            .context("Missing output folder")?
            .canonicalize()?;
        ensure!(
            !parent.starts_with(&root)
                && !self.notes.as_ref().is_some_and(|d| parent.starts_with(d))
                && !self
                    .scratch
                    .as_ref()
                    .is_some_and(|d| parent.starts_with(d.path())),
            "Output must be outside writable folders"
        );
        let op = text(&args, "op")?;
        let mut payload = match op {
            "bash" => {
                let command = text(&args, "command")?;
                ensure!(!command.contains('\0'), "NUL in Bash command");
                let mut bytes = command.as_bytes().to_vec();
                bytes.push(0);
                if let Some(stdin) = optional(&args, "stdin") {
                    bytes.extend_from_slice(
                        stdin.as_str().context("Expected stdin text")?.as_bytes(),
                    );
                }
                bytes
            }
            "code" => text(&args, "script")?.as_bytes().to_vec(),
            "patch" => text(&args, "patch")?.as_bytes().to_vec(),
            "fetch" => {
                let tool = text(&args, "tool")?;
                ensure!(tool == "cargo", "Only cargo dependencies can be fetched");
                // Replaced by the checked snapshot below when confined.
                fetch_request(false, &root)
            }
            "image" | "wait_file" => self
                .input_path(text(&args, "path")?)
                .await?
                .to_str()
                .context("File path must be UTF-8")?
                .as_bytes()
                .to_vec(),
            _ => bail!("Unknown worker operation"),
        };
        let interactive = op == "bash" && args["interactive"] == true;
        let seconds = optional(&args, "timeout_secs")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|seconds| *seconds > 0)
                    .context("Expected a positive timeout in seconds")
            })
            .transpose()?;
        let helper = process::helper()?;
        let login = matches!(op, "bash" | "code" | "fetch");
        // Fetching gets the network and the package cache, never project code.
        let sandbox = match (self.sandbox, op) {
            (Some(_), "fetch") => Some(Sandbox {
                network: true,
                fetch: true,
            }),
            (policy, _) => policy,
        };
        // Removed when the job ends, with everything the job left in it.
        let mut session = None;
        let mut proxy = None;
        let marker = self.private.as_deref().map(limits::service_marker);
        let floor = self.disk_floor.unwrap_or(limits::DISK_FLOOR);
        let low_disk = || limits::low_disk(&root, floor) || limits::low_disk(&parent, floor);
        let mut cmd = match sandbox {
            Some(policy) => {
                ensure!(
                    !low_disk(),
                    "The disk is almost full, so the job was not started"
                );
                let env = if login {
                    tokio::select! {
                        _ = cancel.cancelled() => bail!("Job cancelled before launch"),
                        env = sandbox::login_environment() => Some(env?),
                    }
                } else {
                    None
                };
                let job = sandbox::Session::new()?;
                if op == "fetch" {
                    // Check and fetch a private snapshot, so a job racing the
                    // check cannot change what cargo reads.
                    let snapshot = job.snapshot();
                    let approved = text(&args, "graph")
                        .context("A download needs the state the owner approved")?;
                    let plan = fetch::snapshot(&root, &snapshot, approved, args["update"] == true)?;
                    payload = fetch_request(plan.locked, &snapshot);
                    proxy = Some(proxy::Proxy::start().await?);
                }
                let grants = sandbox::Grants {
                    root: &root,
                    scratch: self.scratch.as_deref().map(Scratch::path),
                    notes: self.notes.as_deref(),
                    helper: &helper,
                    proxy: proxy.as_ref().map(|p| p.port),
                    service: marker.as_deref(),
                };
                let mut cmd = sandbox::command(policy, &grants, &job, env)?;
                if login {
                    // SAFETY: umask only changes the freshly forked child.
                    unsafe { cmd.pre_exec(launch::tool_umask) };
                }
                session = Some(job);
                cmd
            }
            None if login => tokio::select! {
                _ = cancel.cancelled() => bail!("Job cancelled before launch"),
                command = user_command(&root, &helper) => command?,
            },
            None => launch::local_command(&root, &helper),
        };
        if let Some(notes) = &self.notes {
            cmd.env("HELIX_CONTEXT_DIR", notes);
        } else {
            cmd.env_remove("HELIX_CONTEXT_DIR");
        }
        if matches!(op, "bash" | "code")
            && let Some(scratch) = &self.scratch
        {
            cmd.env("HELIX_SCRATCH", scratch.path());
        }
        cmd.arg(op).arg(std::process::id().to_string());
        let bridge = tools
            .filter(|_| op == "code")
            .map(|tools| bridge::Bridge::connect(&mut cmd, tools))
            .transpose()?;
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(output)
            .await
            .context("Cannot create private worker output")?;
        ensure!(!cancel.is_cancelled(), "Job cancelled before launch");
        let mut group = process::Group::spawn(&self.jobs, job_id, cmd, interactive, payload)?;
        let callbacks = cancel.child_token();
        let _cancel_on_drop = callbacks.clone().drop_guard();
        let relay = async {
            if let Some(bridge) = bridge {
                // Peer disconnects are expected on script exit and signals.
                let _ = bridge.serve(callbacks.clone()).await;
            }
        };
        let stdout = group.child.stdout.take().context("Missing stdout")?;
        let stderr = group.child.stderr.take().context("Missing stderr")?;
        let (finish_capture, stopped) = oneshot::channel();
        let capture = capture::collect(stdout, stderr, file, op == "image", stopped);
        tokio::pin!(capture);
        let deadline = async {
            match seconds {
                Some(seconds) => tokio::time::sleep(Duration::from_secs(seconds)).await,
                None => std::future::pending().await,
            }
        };
        let exit = group.exited();
        let full_disk = async {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if low_disk() {
                    break;
                }
            }
        };
        tokio::pin!(exit, deadline, relay, full_disk);
        let mut collected = None;
        let mut closed = false;
        let reason = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break Some("cancelled"),
                _ = &mut deadline => break Some("timeout"),
                () = &mut full_disk, if session.is_some() => break Some("disk_full"),
                finished = &mut exit => { finished??; break None; }
                result = &mut capture, if collected.is_none() => {
                    let result = result?;
                    let full = result.full;
                    collected = Some(result);
                    if full {
                        break Some("output_limit");
                    }
                }
                () = &mut relay, if !closed => closed = true,
            }
        };
        callbacks.cancel();
        let status = group.finish().await?;
        // Includes descendants that left the process group. Before draining
        // the output, so nothing is still writing it.
        let mut reason = reason;
        if let Some(mut session) = session.take()
            && !tokio::task::spawn_blocking(move || session.stop()).await?
        {
            reason = Some("processes_left");
        }
        drop(proxy);
        // Let the service record any in-flight effect's final disposition.
        if !closed {
            relay.await;
        }
        let _ = finish_capture.send(());
        let recorded = match collected {
            Some(data) => data,
            None => capture.await?,
        };
        recorded.result(status, reason)
    }

    pub async fn control(&self, job_id: &str, args: Value) -> Result<Value> {
        let expires = tokio::time::Instant::now() + Duration::from_secs(3);
        let answer = {
            let jobs = self
                .jobs
                .lock()
                .map_err(|_| anyhow::anyhow!("Worker unavailable"))?;
            let job = jobs.get(job_id).context("Job is not running")?;
            if let Some(signal) = optional(&args, "signal") {
                let signal = match signal.as_str() {
                    Some("INT") => libc::SIGINT,
                    Some("TERM") => libc::SIGTERM,
                    Some("KILL") => libc::SIGKILL,
                    _ => bail!("Expected INT, TERM or KILL"),
                };
                // This lock excludes cleanup and reaping of the group leader.
                process::signal(job.pid, signal)?;
                return Ok(json!({"ok": true}));
            }
            let data = args["stdin"].as_str().unwrap_or_default();
            let eof = args["eof"] == true;
            ensure!(
                !data.is_empty() || eof,
                "Provide stdin text or close the input"
            );
            let (complete, answer) = oneshot::channel();
            job.input
                .as_ref()
                .context("Job is not interactive")?
                .try_send(Input {
                    data: data.to_string(),
                    eof,
                    expires,
                    complete,
                })
                .map_err(|_| anyhow::anyhow!("Input closed or busy"))?;
            answer
        };
        tokio::time::timeout_at(expires, answer)
            .await
            .context("Input timed out. Check for partial delivery before sending more.")?
            .context("Job stopped during input")??;
        Ok(json!({"ok": true}))
    }
}

fn fetch_request(locked: bool, dir: &Path) -> Vec<u8> {
    let mut request = if locked {
        &b"locked\0"[..]
    } else {
        b"update\0"
    }
    .to_vec();
    request.extend_from_slice(std::os::unix::ffi::OsStrExt::as_bytes(dir.as_os_str()));
    request
}

fn optional<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key).filter(|value| !value.is_null())
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key}"))
}

/// Load this description only when the model asks for local tools.
pub fn help() -> Value {
    json!({
        "bash": {"op":"bash", "command":"Bash script, -e and pipefail", "stdin":"optional",
                 "interactive":"true to keep stdin open", "timeout_secs":"optional positive seconds, omitted for no timeout"},
        "code": {"op":"code", "script":"JavaScript async function body. bash(command) returns combined output, patch(unifiedDiff) edits one file. tool(name, args = {}) calls any Helix function synchronously and returns its JSON result. Exceptions stop the script unless caught. For an uncertain action use error.operation_id to reconcile it before retrying. Check result fields such as ok and retry_allowed before continuing. print(value) or return a value. Optional timeout_secs applies to the whole script.",
                 "example":"const stats = tool('memory', {op:'stats'}); return {stats, jobs:tool('jobs')}",
                 "wait":"In foreground code, tool('wait', args) returns immediately and registers a chat wait after the turn. In background code it blocks only that script and returns resumed_by and optional source. An answer signal conveys no choice or permission."},
        "patch": {"op":"patch", "patch":"Unified diff for one existing UTF-8 project file, with --- a/path and +++ b/path headers. Each @@ -start,count +start,count @@ header must give the hunk's current line numbers and exact counts. Context and removed lines must match the file exactly, including whitespace. Hunks go in file order without overlaps. A failed patch changes nothing and shows the current lines. Create, rename or delete files with bash."},
        "image": {"op":"image", "path":"PNG, JPEG, GIF or WebP path up to 12 MiB."},
        "fetch": {"op":"fetch", "tool":"cargo", "update":"optional true to let cargo change versions already in Cargo.lock", "about":"Download the project's dependencies from crates.io without running project code (no build scripts). Then build and test offline."},
        "wait_file": {"op":"wait_file", "path":"Wait for a regular file to appear and remain stable for 250 ms", "timeout_secs":"optional positive seconds"},
        "paths":"image and wait_file accept absolute paths, project-relative paths including .., ~/Desktop, $HELIX_SCRATCH and $TMPDIR.",
        "jobs": [{"job":"ID","stdin":"text", "eof":true}, {"job":"ID","signal":"INT | TERM | KILL"}],
        "context":"When HELIX_CONTEXT_DIR is set, memory.md and context.json in that folder hold your editable notes and selection.",
        "scratch":"Use $HELIX_SCRATCH to share temporary files across jobs in this run. $TMPDIR is the usual system temporary directory for tools and sockets. Save final work in the project.",
        "environment":"Commands start in the project with your shell environment, network, developer tools and Git access. Subagents share project files.",
        "limits":"A command stops when its output exceeds 128 MiB. In protected mode it also stops when the disk is almost full, and every process it started ends with it.",
        "background":"Use background:true for long commands such as curl -fL -o report.csv 'https://example.org/report.csv?year=2026'. Call wait with the returned job ID to resume on completion. Keep the command in the foreground inside its job."
    })
}
