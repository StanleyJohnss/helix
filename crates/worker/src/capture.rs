use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io,
    os::{fd::AsRawFd, unix::process::ExitStatusExt},
    process::ExitStatus,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStderr, ChildStdout},
    sync::oneshot,
};

const HALF: usize = 4096;
/// Archived output per job. An endless stream would otherwise fill the disk.
const MAX_OUTPUT: usize = 128 * 1024 * 1024;

pub(super) struct Capture {
    image: bool,
    /// The job wrote more than the limit and has to stop.
    pub full: bool,
    bytes: usize,
    first: Vec<u8>,
    last: Vec<u8>,
}

impl Capture {
    fn preview(&mut self, mut data: &[u8]) {
        let head = data.len().min(HALF - self.first.len());
        self.first.extend_from_slice(&data[..head]);
        data = &data[head..];
        let overflow = (self.last.len() + data.len()).saturating_sub(HALF);
        self.last.drain(..overflow.min(self.last.len()));
        self.last
            .extend_from_slice(&data[data.len().saturating_sub(HALF)..]);
    }

    pub fn result(self, status: ExitStatus, reason: Option<&str>) -> Result<Value> {
        // The child can exit before the final drain reaches the archive limit.
        let reason = reason.or(self.full.then_some("output_limit"));
        let ok = reason.is_none() && status.success();
        let mut value = json!({
            "ok": ok, "exit_code": status.code(), "signal": status.signal(),
            "stop_reason": reason, "bytes": self.bytes,
            "truncated": reason.is_some() || status.signal().is_some(),
        });
        if ok && self.image {
            let info: Value =
                serde_json::from_slice(&self.first).context("Invalid image metadata")?;
            ensure!(
                matches!(
                    info["mime_type"].as_str(),
                    Some("image/png" | "image/jpeg" | "image/webp" | "image/gif")
                ) && info["bytes"].as_u64() == Some(self.bytes as u64)
                    && info["width"].is_u64()
                    && info["height"].is_u64(),
                "Incomplete image"
            );
            value["mime_type"] = info["mime_type"].clone();
            value["width"] = info["width"].clone();
            value["height"] = info["height"].clone();
        } else {
            let mut preview = self.first;
            if self.bytes > 2 * HALF {
                preview.extend_from_slice(b"\n[... see archived output ...]\n");
            }
            preview.extend_from_slice(&self.last);
            value["preview"] = String::from_utf8_lossy(&preview).into_owned().into();
        }
        Ok(value)
    }
}

fn queued_bytes(pipe: &impl AsRawFd) -> io::Result<u64> {
    let mut bytes: libc::c_int = 0;
    // SAFETY: FIONREAD writes one integer to the valid pointer. We own the read end.
    if unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &mut bytes) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes as u64)
}

pub(super) async fn collect(
    stdout: ChildStdout,
    stderr: ChildStderr,
    mut file: File,
    image: bool,
    mut stopped: oneshot::Receiver<()>,
) -> Result<Capture> {
    let mut result = Capture {
        image,
        full: false,
        bytes: 0,
        first: Vec::new(),
        last: Vec::new(),
    };
    let mut out = vec![0u8; 32 * 1024];
    let mut err = vec![0u8; 8192];
    let mut stdout = stdout.take(u64::MAX);
    let mut stderr = stderr.take(u64::MAX);
    let mut draining = false;
    let (mut out_done, mut err_done) = (false, false);
    while !out_done || !err_done {
        let (chunk, diagnostic) = tokio::select! {
            _ = &mut stopped, if !draining => {
                // A detached descendant can retain the pipe writers indefinitely.
                // Once the job exits, drain exactly the bytes already in each pipe.
                draining = true;
                stdout.set_limit(queued_bytes(stdout.get_ref())?);
                stderr.set_limit(queued_bytes(stderr.get_ref())?);
                continue;
            }
            n = stdout.read(&mut out), if !out_done => {
                let n = n?;
                out_done = n == 0;
                (&out[..n], false)
            }
            n = stderr.read(&mut err), if !err_done => {
                let n = n?;
                err_done = n == 0;
                (&err[..n], true)
            }
        };
        if image && diagnostic {
            result.preview(chunk);
            continue;
        }
        let chunk = &chunk[..chunk.len().min(MAX_OUTPUT - result.bytes)];
        file.write_all(chunk)
            .await
            .context("Output archive incomplete")?;
        result.bytes += chunk.len();
        if !image {
            result.preview(chunk);
        }
        if result.bytes >= MAX_OUTPUT {
            result.full = true;
            break;
        }
    }
    // A failed decode produces no image bytes. Preserve its text diagnostic
    // so the archive's later preview is meaningful as well.
    if image && result.bytes == 0 {
        file.write_all(&result.first).await?;
        file.write_all(&result.last).await?;
        result.bytes = result.first.len() + result.last.len();
    }
    file.flush().await.context("Output archive incomplete")?;
    file.sync_data().await.context("Could not persist output")?;
    Ok(result)
}

#[test]
#[ignore]
fn fuzz_worker_output() {
    crate::fuzz::run(|seed, rng| {
        let lines = rng.below(4000);
        let text = rng.mutate("aλb\n".repeat(lines).as_bytes());
        let mut output = Capture {
            image: false,
            bytes: text.len(),
            full: false,
            first: vec![],
            last: vec![],
        };
        for chunk in text.chunks(1 + rng.below(3 * HALF)) {
            output.preview(chunk);
        }
        let expected = if text.len() > 2 * HALF {
            [
                &text[..HALF],
                b"\n[... see archived output ...]\n",
                &text[text.len() - HALF..],
            ]
            .concat()
        } else {
            text
        };
        let result = output.result(ExitStatus::from_raw(0), None).unwrap();
        assert_eq!(
            result["preview"].as_str().unwrap(),
            String::from_utf8_lossy(&expected),
            "seed {seed}"
        );
        let data = rng.mutate(br#"{"bytes":5,"mime_type":"image/png","width":3,"height":4}"#);
        let image = Capture {
            image: true,
            bytes: 5,
            full: false,
            first: data,
            last: vec![],
        };
        if let Ok(info) = image.result(ExitStatus::from_raw(0), None) {
            assert_eq!(info["bytes"], 5);
            assert!(info["width"].is_u64() && info["height"].is_u64());
        }
    });
}

#[test]
fn a_full_archive_during_the_final_drain_reports_the_limit() {
    let capture = Capture {
        image: false,
        full: true,
        bytes: MAX_OUTPUT,
        first: vec![],
        last: vec![],
    };
    // The child exit won the select before the final queued bytes were read.
    let result = capture.result(ExitStatus::from_raw(0), None).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(result["truncated"], true);
    assert_eq!(result["stop_reason"], "output_limit");
}
