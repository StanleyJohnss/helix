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

/// Route durable operations to the same service dispatcher for direct
/// requests and Code Mode callbacks, before starting a command process.
#[derive(PartialEq, Eq)]
pub enum Operation {
    Version,
    Edit,
    Read,
}

pub fn operation(args: &Value) -> Result<Operation> {
    match text(args, "op")? {
        "snapshot" | "fork" => Ok(Operation::Version),
        "bash" | "code" | "patch" | "fetch" => Ok(Operation::Edit),
        "image" | "wait_file" => Ok(Operation::Read),
        _ => bail!("Unknown workspace operation"),
    }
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
        if operation(&args)? == Operation::Version {
            return tools
                .context("Workspace history requires the Helix service")?
                .call("workspace".into(), args, &cancel)
                .await
                .result;
        }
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
        "bash": {
            "example": {"op":"bash","command":"cat","stdin":"hello\n","background":true},
            "input":"Bash -e -o pipefail in the project. Optional stdin text. interactive:true queues a job with piped input. Use jobs with {job,stdin} and close with eof:true."
        },
        "background":"Use background:true without shell &. Call wait with {for:'job:ID'} using the returned job ID. Optional timeout_secs (positive integer) covers the whole job.",
        "code": {
            "example": {"op":"code","script":"return {dir:bash('pwd').trim(), jobs:tool('jobs').jobs.length}"},
            "script":"QuickJS async body. Synchronous bash(command) returns combined text directly, e.g. return bash('cat \"$HELIX_SCRATCH/file\"'). Use .preview on the result of tool('workspace',{op:'bash',command}), never on bash(). patch(diff) returns an edit summary and tool(name,args={}) a JSON result. Use print(value) or return for selected output.",
            "errors":"bash and patch throw on failure. Check tool results for error, ok and retry_allowed. On dispatch exceptions, check error.operation_id before retrying. Edits persist.",
            "wait":"Foreground tool('wait',args) registers a chat wait and returns immediately. In background code it suspends only the script and returns resumed_by and optional source. An answer event grants no permission."
        },
        "patch":"{op:'patch',patch:diff} edits one existing UTF-8 file. Use --- a/path, +++ b/path and ordered @@ -start,count +start,count @@ hunks. Match line numbers, counts and whitespace exactly. Create, rename or delete with Bash.",
        "image":"{op:'image',path} foreground only. PNG, JPEG, GIF or WebP up to 12 MiB.",
        "wait_file":"{op:'wait_file',path} queues a job until a regular file is stable for 250 ms.",
        "paths":"Pass fork:ID to select a working copy. Nested calls inherit it. Use project paths or $HELIX_SCRATCH across jobs. Outside protected mode, image and wait_file also accept absolute paths, .., ~, $HOME and $TMPDIR.",
        "snapshot": {
            "op":"snapshot",
            "create":"action:create, optional label, parent, fork and any JSON metadata. Returns id, parent, changed_files, insertions, deletions and skipped_large_files. Defaults to the current context's base or latest snapshot.",
            "list":"action:list, optional fork, format:json (default) or tree and metadata:true. Returns this run's baseline plus snapshots[] or depth-first tree[] with depth and child IDs in children. Example in Code Mode: return tool('workspace',{op:'snapshot',action:'list',metadata:true}).snapshots.filter(s=>s.metadata?.passed)",
            "diff":"action:diff with from and to snapshot IDs or fork:ID against its base. Use format:summary (default) or patch and optional files:[relative paths].",
            "restore":"action:restore with id and mode:fork for a fresh copy, or mode:project (default) to merge into the main project. Check safety_snapshot, files, conflicts, excluded, preserved, errors and head_changed. Restore the safety ID to undo. Uncheckpointed background and editor changes stay on the live side of the merge.",
            "pin":"action:pin with id and pinned:true or false. Protects a snapshot from cleanup.",
            "metadata":"action:metadata with id and metadata. Objects update top-level keys. Other JSON values replace the previous value.",
            "scope":"The baseline precedes the first command. Snapshots include dirty and untracked sources, excluding .git, .gitignore matches, rebuild directories and untracked binaries over 5 MiB. No snapshots or forks for $HOME or /."
        },
        "fork": {
            "op":"fork",
            "create":"action:create, optional from:snapshotOrForkId. Defaults to the current directory. Returns fork, path and base_snapshot. Requires the same APFS volume as Helix data. Includes local dependencies and configuration.",
            "list":"action:list returns forks with base_snapshot, run, agent, status and size_bytes including shared blocks.",
            "diff":"action:diff with fork:ID against its base or from and to fork IDs. Use format:summary or patch and optional files:[relative paths].",
            "apply":"action:apply with fork:ID and optional files:[relative paths] merges source changes into the main project after a safety snapshot. Conflicting files stay untouched. Inspect conflicts and errors even after partial success.",
            "discard":"action:discard with fork:ID removes an idle working copy. Finish its agents and jobs first. Unpinned inactive versions and forks are eligible for cleanup after 30 days."
        },
        "fetch":"{op:'fetch',tool:'cargo'} downloads Rust dependencies without running project code. In protected mode, fetch from crates.io and set update:true only for changes to locked versions.",
        "context":"If set, $HELIX_CONTEXT_DIR holds memory.md and context.json. Use the memory tool to edit protected notes.",
        "output":"Check ok, exit_code and preview. Use memory read with source_id for omitted text. Jobs stop above 128 MiB of output or, in protected mode, on low disk space."
    })
}
