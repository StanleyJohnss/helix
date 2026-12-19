use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{os::unix::process::ExitStatusExt, process::ExitStatus};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStderr, ChildStdout},
};
use tokio_util::sync::CancellationToken;

const HALF: usize = 4096;

pub(super) struct Capture {
    image: bool,
    bytes: usize,
    truncated: bool,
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
        let reason = reason.or(self.truncated.then_some("output_limit"));
        let ok = reason.is_none() && status.success();
        let mut value = json!({
            "ok": ok, "exit_code": status.code(), "signal": status.signal(),
            "stop_reason": reason, "bytes": self.bytes,
            "truncated": self.truncated || reason.is_some() || status.signal().is_some(),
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

pub(super) async fn collect(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    mut file: File,
    image: bool,
    limit: CancellationToken,
) -> Result<Capture> {
    let max = if image { 12 } else { 64 } * 1024 * 1024;
    let mut result = Capture {
        image,
        bytes: 0,
        truncated: false,
        first: Vec::new(),
        last: Vec::new(),
    };
    let mut out = vec![0u8; 32 * 1024];
    let mut err = vec![0u8; 8192];
    let (mut out_done, mut err_done) = (false, false);
    while !out_done || !err_done {
        let (chunk, diagnostic) = tokio::select! {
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
        let n = chunk.len().min(max - result.bytes);
        file.write_all(&chunk[..n])
            .await
            .context("Output archive incomplete")?;
        result.bytes += n;
        if !image {
            result.preview(&chunk[..n]);
        }
        if n < chunk.len() {
            result.truncated = true;
            limit.cancel();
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
