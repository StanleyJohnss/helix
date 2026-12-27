use super::{Input, Jobs, Live};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::{self, Error},
    path::PathBuf,
    process::ExitStatus,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, ChildStdin, Command},
    signal::unix::{self, SignalKind},
    sync::mpsc,
    task::JoinHandle,
};

pub(super) fn helper() -> Result<PathBuf> {
    let current = env::current_exe()?.canonicalize()?;
    let mut dir = current.parent().context("Missing service path")?;
    // Cargo's integration test runner lives one level below built binaries.
    if dir.file_name().is_some_and(|n| n == "deps") {
        dir = dir.parent().context("Missing test binary directory")?;
    }
    let mut path = dir.join("helix-worker");
    // Newer Cargo places tests in <profile>/build/<pkg>/<hash>/out, in release too.
    if !path.is_file()
        && dir.file_name().is_some_and(|n| n == "out")
        && let Some(build) = dir
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "build"))
        && let Some(profile) = build.parent()
    {
        path = profile.join("helix-worker");
    }
    ensure!(
        path.is_file() && path.canonicalize()? == path,
        "Install helix-worker beside the service"
    );
    Ok(path)
}

/// Inspect a direct child without reaping it. Its PID must remain reserved
/// until the caller has stopped any helpers in the same process group.
pub fn has_exited(pid: u32) -> io::Result<bool> {
    loop {
        // SAFETY: waitid writes to the supplied siginfo_t. A zero PID means
        // WNOHANG found no exit to report.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            if libc::waitid(libc::P_PID, pid, &mut info, flags) == 0 {
                return Ok(info.si_pid() != 0);
            }
        }
        let error = Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Wait for a direct child, leaving cleanup and reaping to its owner.
pub async fn wait_for_exit(pid: u32) -> io::Result<()> {
    // Register before checking the child. SIGCHLD may cover several exits
    // or belong to another job entirely.
    let mut exits = unix::signal(SignalKind::child())?;
    while !has_exited(pid)? {
        if exits.recv().await.is_none() {
            return Err(Error::other("Lost child process notifications"));
        }
    }
    Ok(())
}

pub(super) struct Group {
    jobs: Jobs,
    id: String,
    pid: libc::pid_t,
    pub child: Child,
    writer: JoinHandle<()>,
}

impl Group {
    pub fn spawn(
        jobs: &Jobs,
        id: &str,
        mut cmd: Command,
        interactive: bool,
        payload: Vec<u8>,
    ) -> Result<Self> {
        let mut running = jobs
            .lock()
            .map_err(|_| anyhow::anyhow!("Worker unavailable"))?;
        ensure!(!running.contains_key(id), "Duplicate running job ID");
        let mut child = cmd.spawn().context("Could not start the worker")?;
        let pid = child.id().context("Missing job process")? as libc::pid_t;
        let stdin = child.stdin.take().context("Missing stdin")?;
        let (tx, rx) = mpsc::channel(8);
        let writer = tokio::spawn(write_input(stdin, payload, rx));
        running.insert(
            id.into(),
            Live {
                pid,
                input: interactive.then_some(tx),
            },
        );
        Ok(Self {
            jobs: jobs.clone(),
            id: id.to_owned(),
            pid,
            child,
            writer,
        })
    }

    fn stop(&mut self) {
        if self.pid == 0 {
            return;
        }
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
        self.writer.abort();
        let _ = signal(self.pid, libc::SIGKILL);
        self.pid = 0;
    }

    pub async fn finish(&mut self) -> Result<ExitStatus> {
        self.stop();
        Ok(self.child.wait().await?)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn signal(pid: libc::pid_t, signal: i32) -> io::Result<()> {
    if pid <= 1 {
        return Err(Error::from_raw_os_error(libc::ESRCH));
    }
    // SAFETY: pid is the unreaped leader of the process group we created.
    if unsafe { libc::kill(-pid, signal) } == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

async fn write_input(mut stdin: ChildStdin, payload: Vec<u8>, mut rx: mpsc::Receiver<Input>) {
    if stdin.write_all(&payload).await.is_err() {
        return;
    }
    drop(payload);
    while let Some(Input {
        data,
        eof,
        expires,
        complete,
    }) = rx.recv().await
    {
        if complete.is_closed() || tokio::time::Instant::now() >= expires {
            continue;
        }
        let result = tokio::time::timeout_at(expires, stdin.write_all(data.as_bytes())).await;
        let Ok(result) = result else {
            // A timed-out write can be partial. Do not append another request
            // to an incomplete command.
            let _ = complete.send(Err(anyhow::anyhow!(
                "Input timed out. Delivery may be partial."
            )));
            break;
        };
        let failed = result.is_err();
        let _ = complete.send(result.map_err(Into::into));
        if failed || eof {
            break;
        }
    }
}
