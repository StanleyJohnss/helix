//! Text, matches and pictures of PDFs and images from the `helix-document`
//! helper. Text is cached by content digest, in batches of pages.
use super::store;
use crate::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    process::{Command, Stdio},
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

/// Run the helper, killing it on cancel, timeout or too much output.
pub fn run(
    app: &Service,
    args: &[&std::ffi::OsStr],
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    ensure!(!cancel.is_cancelled(), "Cancelled");
    let mut child = Command::new(helper(app)?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("The document reader is unavailable. Reinstall Helix.")?;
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
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancel.is_cancelled() || start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            ensure!(!cancel.is_cancelled(), "Cancelled");
            bail!("Reading this file took too long.");
        }
        std::thread::sleep(Duration::from_millis(15));
    };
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
