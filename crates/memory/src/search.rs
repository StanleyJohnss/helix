//! Synchronous ripgrep capture for a blocking worker. No database handles.
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use tempfile::tempfile;

pub(super) struct Control<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    pub wait: &'a dyn Fn(u32, Duration) -> io::Result<()>,
}

impl Control<'_> {
    fn exit_status(&self, child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            ensure!(!(self.cancelled)(), "Cancelled");
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(
                !remaining.is_zero(),
                "Archive search timed out. Try a narrower search."
            );
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            (self.wait)(child.id(), remaining)?;
        }
    }
}

// Standalone callers that supply only a cancellation predicate have no
// wake source. Preserve their cancellation latency without requiring Tokio.
pub(super) fn check_again(_: u32, remaining: Duration) -> io::Result<()> {
    thread::sleep(remaining.min(Duration::from_millis(5)));
    Ok(())
}

pub(super) fn capture(
    command: &mut Command,
    query: &str,
    control: &Control<'_>,
) -> Result<Vec<u8>> {
    run(command, query, control, Duration::from_secs(30))
}

fn run(
    command: &mut Command,
    query: &str,
    control: &Control<'_>,
    timeout: Duration,
) -> Result<Vec<u8>> {
    ensure!(!(control.cancelled)(), "Cancelled");
    // Anonymous files let both output streams drain even when rg writes more
    // than a pipe buffer. A wrapper holding a descriptor cannot delay EOF.
    let mut pattern = tempfile()?;
    pattern.write_all(query.as_bytes())?;
    pattern.rewind()?;
    let mut stdout = tempfile()?;
    let mut stderr = tempfile()?;
    let mut child = command
        .process_group(0)
        .stdin(Stdio::from(pattern))
        .stdout(Stdio::from(stdout.try_clone()?))
        .stderr(Stdio::from(stderr.try_clone()?))
        .spawn()
        .context("Could not launch ripgrep.")?;
    let status = match control.exit_status(&mut child, timeout) {
        Ok(status) => status,
        Err(reason) => {
            // SAFETY: the unreaped child owns the group created above. Terminate
            // any helpers as well, then reap the direct child before returning.
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = child.kill();
            child.wait()?;
            return Err(reason);
        }
    };
    if !matches!(status.code(), Some(0 | 1)) {
        let error = read(&mut stderr, 4096)?;
        bail!(
            "Archive search failed ({status}). {}",
            String::from_utf8_lossy(&error).trim()
        );
    }
    read(&mut stdout, u64::MAX)
}

fn read(file: &mut File, limit: u64) -> Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn cancelled_or_stalled_child_is_reaped() {
        // Cancellation becomes visible only after spawn. The real search
        // timeout is replaced by an already-expired deadline in the second run.
        for (timeout, message) in [
            (Duration::from_secs(30), "Cancelled"),
            (Duration::ZERO, "timed out"),
        ] {
            let cancelled = Cell::new(false);
            let control = Control {
                cancelled: &|| cancelled.get(),
                wait: &|_, _| {
                    assert!(!timeout.is_zero());
                    cancelled.set(true);
                    Ok(())
                },
            };
            let error = run(
                Command::new("/bin/sleep").arg("30"),
                "fixture",
                &control,
                timeout,
            )
            .unwrap_err();
            assert!(error.to_string().contains(message));
        }
    }
}
