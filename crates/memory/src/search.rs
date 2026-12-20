//! Synchronous ripgrep capture for a blocking worker. No database handles.
use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use tempfile::tempfile;

pub(super) fn capture(
    command: &mut Command,
    query: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    run(command, query, cancelled, Duration::from_secs(30))
}

fn run(
    command: &mut Command,
    query: &str,
    cancelled: &dyn Fn() -> bool,
    timeout: Duration,
) -> Result<Vec<u8>> {
    ensure!(!cancelled(), "Cancelled");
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
    let start = Instant::now();
    let status = loop {
        let reason = if cancelled() {
            anyhow::anyhow!("Cancelled")
        } else if start.elapsed() >= timeout {
            anyhow::anyhow!("Archive search timed out. Try a narrower search.")
        } else {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => error.into(),
            }
        };
        // SAFETY: the unreaped child owns the group created above. Terminate
        // any helpers as well, then reap the direct child before returning.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        let _ = child.kill();
        child.wait()?;
        return Err(reason);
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
        let started = Cell::new(false);
        for (timeout, message) in [
            (Duration::from_secs(30), "Cancelled"),
            (Duration::ZERO, "timed out"),
        ] {
            let cancelled = || !timeout.is_zero() && started.replace(true);
            let error = run(
                Command::new("/bin/sleep").arg("30"),
                "fixture",
                &cancelled,
                timeout,
            )
            .unwrap_err();
            assert!(error.to_string().contains(message));
        }
    }
}
