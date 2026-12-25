//! Text, matches and pictures of PDFs and images from the `helix-document`
//! helper. Text is cached by content digest, in batches of pages.
use super::store;
use crate::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    time::Instant,
};

const BATCH: usize = 20;
pub const MAX_PAGES: usize = 2000;
const TIMEOUT: Duration = Duration::from_secs(180);
const OUTPUT: u64 = 10 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub rect: [f64; 4],
}

#[derive(Serialize, Deserialize)]
pub struct Page {
    pub page: usize,
    pub pages: usize,
    pub text: String,
    #[serde(default)]
    pub ocr: bool,
    /// Only recognized pages have line positions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<Line>,
}

pub fn helper(app: &Service) -> Result<PathBuf> {
    Ok(match app.documents.helper.lock().clone() {
        Some(path) => path,
        None => std::env::current_exe()?.with_file_name("helix-document"),
    })
}

/// The helper in a process group of its own, which ends with this.
struct Group {
    child: Child,
    /// Once reaped, its id may name something else.
    reaped: bool,
}

impl Group {
    /// Whether the helper has exited. It stays unreaped, so its id can't be
    /// given to another process before the group is signalled.
    fn exited(&self) -> std::io::Result<bool> {
        // SAFETY: a zeroed siginfo_t is valid, and waitid only writes to it.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            if libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(info.si_pid != 0)
        }
    }

    /// Kill the helper and whatever it started, then reap it.
    fn end(&mut self) -> std::io::Result<ExitStatus> {
        if !self.reaped {
            // SAFETY: a plain signal to the group this process created, whose
            // leader is not reaped yet.
            unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
        }
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// Run the helper, ending it on cancel, timeout or too much output.
pub fn run(
    app: &Service,
    args: &[&std::ffi::OsStr],
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    ensure!(!cancel.is_cancelled(), "Cancelled");
    let mut group = Group {
        reaped: false,
        child: Command::new(helper(app)?)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .context("The document reader is unavailable. Reinstall Helix.")?,
    };
    let child = &mut group.child;
    let collect = |pipe: Box<dyn Read + Send>, limit: u64| {
        std::thread::spawn(move || {
            let mut pipe = pipe;
            let mut bytes = Vec::new();
            let _ = pipe.by_ref().take(limit + 1).read_to_end(&mut bytes);
            // Keep draining so an oversized writer can exit.
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            bytes
        })
    };
    let stdout = collect(
        Box::new(child.stdout.take().context("Missing output")?),
        OUTPUT,
    );
    let stderr = collect(
        Box::new(child.stderr.take().context("Missing output")?),
        2048,
    );
    let start = Instant::now();
    while !group.exited()? {
        // Leaving here ends the helper and whatever it started.
        ensure!(!cancel.is_cancelled(), "Cancelled");
        ensure!(
            start.elapsed() <= TIMEOUT,
            "Reading this file took too long."
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    // Anything it left behind would hold its pipes open.
    let status = group.end()?;
    let output = stdout.join().unwrap_or_default();
    let errors = stderr.join().unwrap_or_default();
    if !status.success() {
        let message = String::from_utf8_lossy(&errors);
        // System libraries may log above the helper's own words.
        let message = message
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty());
        let message = message.unwrap_or_default();
        bail!(
            "{}",
            if message.is_empty() {
                "This file could not be read."
            } else {
                message
            }
        );
    }
    ensure!(
        output.len() as u64 <= OUTPUT,
        "The text of these pages is too large."
    );
    Ok(output)
}

/// The batch of pages that holds page `from` of the contents named `digest`.
/// `dir` is the document folder and `source` a file holding those contents.
pub fn batch(
    app: &Service,
    dir: &Path,
    source: &Path,
    digest: &str,
    from: usize,
    cancel: &CancellationToken,
) -> Result<Vec<Page>> {
    let start = (from.max(1) - 1) / BATCH * BATCH + 1;
    let cache = dir.join("text").join(digest).join(format!("{start}.jsonl"));
    let bytes = match fs::read(&cache) {
        Ok(bytes) => bytes,
        Err(_) => {
            let (start, count) = (start.to_string(), BATCH.to_string());
            let bytes = run(
                app,
                &[
                    "text".as_ref(),
                    source.as_os_str(),
                    start.as_ref(),
                    count.as_ref(),
                ],
                cancel,
            )?;
            // Never file text under contents it was not read from.
            ensure!(
                crate::digest(fs::read(source)?) == digest,
                "document changed while it was being read. Try again."
            );
            store::write_private(&cache, &bytes)?;
            bytes
        }
    };
    bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).context("The document reader failed."))
        .collect()
}

#[derive(Deserialize)]
pub struct Found {
    pub page: usize,
    pub rect: [f64; 4],
}

/// Where `query` sits on pages that have their own text.
pub fn find(
    app: &Service,
    source: &Path,
    query: &str,
    pages: &[usize],
    cancel: &CancellationToken,
) -> Result<Vec<Found>> {
    let pages = pages
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let output = run(
        app,
        &[
            "find".as_ref(),
            source.as_os_str(),
            query.as_ref(),
            pages.as_ref(),
        ],
        cancel,
    )?;
    output
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).context("The document reader failed."))
        .collect()
}
