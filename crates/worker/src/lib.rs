//! Launch isolated macOS tools. Credentials, run authorization and job persistence
//! belong to the service. No command parser or content heuristic grants access.
mod sandbox;
pub use sandbox::{check_install_path, project_root, sandbox_command, sandbox_read_only_command};

mod capture;
mod process;
mod scratch;
pub use scratch::Scratch;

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
    read_only: bool,
}

impl Worker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_private_root(path: &Path) -> Result<Self> {
        ensure!(path.is_dir(), "Missing Helix data directory");
        Ok(Self {
            private: Some(path.canonicalize()?),
            ..Self::default()
        })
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

    pub fn read_only(&self) -> Self {
        Self {
            read_only: true,
            ..self.clone()
        }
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
        ensure!(!job_id.is_empty(), "Missing job ID");
        ensure!(!cancel.is_cancelled(), "Job cancelled before launch");
        let root = sandbox::workspace(cwd, self.private.as_deref())?;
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
        let payload = match op {
            "bash" => {
                let command = text(&args, "command")?;
                ensure!(!command.contains('\0'), "NUL in Bash command");
                let mut bytes = command.as_bytes().to_vec();
                bytes.push(0);
                if let Some(stdin) = args.get("stdin") {
                    bytes.extend_from_slice(
                        stdin.as_str().context("Expected stdin text")?.as_bytes(),
                    );
                }
                bytes
            }
            "code" => text(&args, "script")?.as_bytes().to_vec(),
            "patch" => text(&args, "patch")?.as_bytes().to_vec(),
            "image" | "wait_file" => text(&args, "path")?.as_bytes().to_vec(),
            _ => bail!("Unknown worker operation"),
        };
        ensure!(payload.len() <= 1024 * 1024, "Job input exceeds 1 MiB");
        let interactive = op == "bash" && args["interactive"] == true;
        let seconds = match args.get("timeout_secs") {
            Some(value) => value.as_u64().context("Expected a timeout in seconds")?,
            None if op == "wait_file" => 3600,
            None if op == "code" => 60,
            None => 300,
        };
        ensure!(
            (1..=86400).contains(&seconds),
            "Timeout must be between 1 and 86400 seconds"
        );
        let helper = process::helper()?;
        let access = if self.read_only || matches!(op, "wait_file" | "image") {
            sandbox::Access::View
        } else {
            sandbox::Access::Work
        };
        let scratch = self
            .scratch
            .as_deref()
            .filter(|_| matches!(op, "bash" | "code"));
        let mut cmd = sandbox::command(
            &root,
            &helper,
            access,
            self.notes.as_deref(),
            scratch.map(Scratch::path),
        )?;
        cmd.arg(op).arg(std::process::id().to_string());
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(output)
            .await
            .context("Cannot create private worker output")?;
        ensure!(!cancel.is_cancelled(), "Job cancelled before launch");
        let mut group = process::Group::spawn(&self.jobs, job_id, cmd, interactive, payload)?;
        let stdout = group.child.stdout.take().context("Missing stdout")?;
        let stderr = group.child.stderr.take().context("Missing stderr")?;
        let limit = CancellationToken::new();
        let capture = capture::collect(stdout, stderr, file, op == "image", limit.clone());
        tokio::pin!(capture);
        let deadline = tokio::time::sleep(Duration::from_secs(seconds));
        let exit = group.exited();
        tokio::pin!(exit, deadline);
        let mut watchdog = tokio::time::interval(Duration::from_millis(500));
        watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut collected = None;
        let reason = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break Some("cancelled"),
                _ = &mut deadline => break Some("timeout"),
                _ = limit.cancelled() => break Some("output_limit"),
                finished = &mut exit => { finished??; break None; }
                _ = watchdog.tick() => {
                    if let Some(reason) = group.over_budget() { break Some(reason); }
                }
                result = &mut capture, if collected.is_none() => collected = Some(result?),
            }
        };
        let status = group.finish().await?;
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
            if let Some(signal) = args.get("signal") {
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
            ensure!(data.len() <= 64 * 1024, "Input exceeds 64 KiB");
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
                 "interactive":"true to keep stdin open", "timeout_secs":"1..86400, default 300"},
        "code": {"op":"code", "script":"JavaScript function body. bash(command) returns combined output, patch(unifiedDiff) edits one file. Both throw on error. print(value) or return a value. No Node.js or network. Default 60 seconds."},
        "patch": {"op":"patch", "patch":"Unified diff for one UTF-8 project file, --- a/path and +++ b/path. Exact context required."},
        "image": {"op":"image", "path":"Relative PNG, JPEG, GIF or WebP path up to 12 MiB."},
        "wait_file": {"op":"wait_file", "path":"Relative regular file, stable for 250 ms", "timeout_secs":"default 3600"},
        "jobs": [{"job":"ID","stdin":"text", "eof":true}, {"job":"ID","signal":"INT | TERM | KILL"}],
        "context":"When HELIX_CONTEXT_DIR is set, memory.md and context.json in that folder hold your editable notes and selection.",
        "scratch":"Use $HELIX_SCRATCH or $TMPDIR in Bash and Code Mode for temporary files. Shared by jobs in this run only. Save final work in the project.",
        "limits":"Project only. /bin and /usr/bin utilities. No network or control channel. Bash jobs stop at 64 MiB output. Use background:true for separate jobs. Never detach."
    })
}
