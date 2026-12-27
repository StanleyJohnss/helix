//! Shared evidence storage, ownership and staging invariants.
use crate::Memory;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Row};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use tempfile::{Builder, NamedTempFile, TempPath};
use uuid::Uuid;

#[path = "auto_recall.rs"]
mod auto_recall;

pub(crate) mod images;
#[path = "preview.rs"]
mod preview;
mod query;
mod read;
mod recovery;
mod write;

pub use query::ripgrep;
pub use read::{CopyPlan, ReadPlan, ReadResult, VideoPlan};
pub use recovery::{
    Collection, RecordSync, collect, delete_project, delete_thread, reassign_thread,
};
pub use write::Held;

const PAGE: usize = 48;
const EXCERPT_BYTES: u64 = 64 * 1024;
const PREVIEW_HALF: u64 = 4096;
const DIAGNOSTIC_BYTES: usize = 2048;

#[derive(Debug)]
struct Block {
    seq: i64,
    id: String,
    kind: String,
    label: String,
    thread: String,
    run: String,
    observed: i64,
    bytes: u64,
    digest: String,
    shared: bool,
    binary: bool,
    redacted: bool,
    pending: Option<String>,
}

trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}

impl Block {
    fn from_row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            seq: r.get("seq")?,
            id: r.get("id")?,
            kind: r.get("kind")?,
            label: r.get("label")?,
            thread: r.get("thread")?,
            run: r.get("run")?,
            observed: r.get("observed")?,
            bytes: r.get("bytes")?,
            digest: r.get("digest")?,
            shared: r.get("shared")?,
            binary: r.get("binary")?,
            redacted: r.get("redacted")?,
            pending: r.get("pending")?,
        })
    }

    fn info(&self) -> Value {
        json!({
            "id":self.id,"kind":self.kind,"label":self.label,"thread":self.thread,"run":self.run,
            "observed":self.observed,"bytes":self.bytes,"shared":self.shared,
            "binary":self.binary,"redacted":self.redacted
        })
    }

    /// Stream verification in bounded chunks. Whole-file consumers receive
    /// the same bytes that were hashed, without a second pass over the file.
    fn verify(
        &self,
        root: &Path,
        cancelled: &dyn Fn() -> bool,
        mut destination: impl Write,
    ) -> Result<Box<dyn Input>> {
        self.verify_chunks(root, cancelled, |buf| Ok(destination.write_all(buf)?))
    }

    fn verify_chunks(
        &self,
        root: &Path,
        cancelled: &dyn Fn() -> bool,
        mut consume: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<Box<dyn Input>> {
        // A read may precede commit, or finish after deletion. Verify the
        // snapshot in memory without creating a file at the revoked name.
        let mut file: Box<dyn Input> = if let Some(items) = &self.pending {
            let items: Vec<Value> = serde_json::from_str(items)?;
            Box::new(io::Cursor::new(searchable(&items)))
        } else {
            Box::new(
                private_file(&object_path(root, &self.id)?)
                    .context("Source unavailable. The archive is incomplete.")?,
            )
        };
        let mut digest = Sha256::new();
        let mut size = 0;
        let mut buffer = [0; 64 * 1024];
        loop {
            ensure!(!cancelled(), "Cancelled");
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            ensure!(
                size <= self.bytes,
                "Source changed. The archive is incomplete."
            );
            digest.update(&buffer[..n]);
            consume(&buffer[..n])?;
        }
        ensure!(
            size == self.bytes && format!("{:x}", digest.finalize()) == self.digest,
            "Source changed. The archive is incomplete."
        );
        Ok(file)
    }

    fn open(&self, root: &Path, cancelled: &dyn Fn() -> bool) -> Result<Box<dyn Input>> {
        let mut file = self.verify(root, cancelled, io::sink())?;
        file.rewind()?;
        Ok(file)
    }
}

#[derive(PartialEq)]
struct Owner {
    root: PathBuf,
    project: String,
    thread: String,
    run: String,
}

enum ReadRequest {
    One(Arc<Block>, Operation),
    AutoRecall {
        blocks: Vec<Block>,
        terms: Vec<String>,
        revision: i64,
    },
    Search {
        staging: String,
        blocks: Vec<Block>,
        query: String,
        regex: bool,
        next: Option<i64>,
    },
}

enum Operation {
    Lines(Excerpt),
    Recall(Recall),
    Bytes { offset: u64, limit: u64 },
    Image,
    Command,
    Source(u64),
    MediaInfo(String),
}

#[derive(Deserialize)]
struct Recall {
    query: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Excerpt {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<u64>,
}

/// Helix owns the evidence and checkout files. Do not substitute another
/// file, such as the service database, for one of these internal objects.
pub(super) fn private_file(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.nlink() == 1,
        "Expected a regular file with a single link."
    );
    Ok(f)
}

/// Project inputs can be linked. Check the opened target to avoid blocking
/// the service on a pipe while snapshotting a regular file.
fn snapshot_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file.");
    Ok(file)
}

pub(super) fn directory(root: &Path, name: &str) -> Result<PathBuf> {
    let path = root.join(name);
    match DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "Storage directory is invalid."
    );
    Ok(path)
}

fn staging_name(db: &Connection) -> Result<String> {
    let nonce: String = db
        .prepare_cached("SELECT nonce FROM memory_store WHERE singleton=1")?
        .query_row([], |r| r.get(0))?;
    ensure!(
        nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid evidence store."
    );
    Ok(format!(".staging-{nonce}"))
}

fn object_path(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        Uuid::parse_str(id)?.to_string() == id,
        "Invalid archive ID."
    );
    Ok(directory(root, "evidence")?.join(id))
}

/// Searchable representation. Protocol-only reasoning is preserved exclusively
/// for the provider. No model-facing operation exposes encrypted reasoning.
fn searchable<'a>(items: impl IntoIterator<Item = &'a Value>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut append = |text: &str| {
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(text.as_bytes());
    };
    for item in items {
        // Native reads contain nested frame and audio URLs. Keep them only
        // in the replay record, never in project-wide searchable text.
        if item["type"] == "reasoning"
            || (item["type"] == "video_read_call_output" && item["output"].is_object())
        {
            continue;
        }
        match item.get("content").or_else(|| item.get("output")) {
            Some(Value::String(text)) => append(text),
            Some(Value::Array(parts)) => {
                for part in parts {
                    if let Some(text) = part["text"].as_str() {
                        append(text);
                    }
                    if let Some(annotations) = part["annotations"].as_array() {
                        for annotation in annotations {
                            append(&annotation.to_string());
                        }
                    }
                }
            }
            _ => {
                let mut visible = item.clone();
                if let Some(object) = visible.as_object_mut() {
                    object.remove("encrypted_content");
                }
                append(&visible.to_string());
            }
        }
    }
    out
}

impl Memory<'_> {
    fn owner(&self) -> Owner {
        Owner {
            root: self.root.to_owned(),
            project: self.project.to_owned(),
            thread: self.thread.to_owned(),
            run: self.run.to_owned(),
        }
    }
}

pub struct FileSlot {
    owner: Option<Owner>,
    root: PathBuf,
    staging: String,
    discard: fn(TempPath, TempPath),
}

// The service holds a single-writer process lease. Register before creating
// a ticket so a concurrent collector cannot see an unprotected copy. The
// disk ticket survives a crash, but a live reservation cannot leak into exec.
struct Writing(String);

// Each lock protects a single set operation, with no I/O under the guard.
// Preserve all live IDs even after a panic, including when unwinding a copy.
fn reservations() -> MutexGuard<'static, HashSet<String>> {
    static WRITING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
    WRITING.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Writing {
    fn drop(&mut self) {
        reservations().remove(&self.0);
    }
}

impl Writing {
    fn start(root: &Path, staging: &str) -> Result<(Self, NamedTempFile, NamedTempFile)> {
        let id = Uuid::new_v4().to_string();
        ensure!(reservations().insert(id.clone()), "Duplicate archive ID");
        let active = Self(id);
        let mut files = Builder::new();
        files.prefix(&active.0).rand_bytes(0);
        let ticket = files.tempfile_in(directory(root, staging)?)?;
        let temp = files.tempfile_in(directory(root, "evidence")?)?;
        Ok((active, ticket, temp))
    }
}

struct Staged {
    owner: Option<Owner>,
    paths: Option<(TempPath, TempPath)>,
    discard: fn(TempPath, TempPath),
    identity: (u64, u64),
    active: Writing,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some((file, ticket)) = self.paths.take() {
            (self.discard)(file, ticket);
        }
    }
}

impl Staged {
    fn publish(mut self, transactional: bool) -> Result<()> {
        let (file, ticket) = self.paths.take().context("Missing staged archive paths.")?;
        // On Unix keep() disarms cleanup without touching the filesystem.
        file.keep()?;
        if transactional {
            ticket.keep()?;
        }
        Ok(())
    }

    fn reopen(&self) -> Result<File> {
        let (path, _) = self
            .paths
            .as_ref()
            .context("Missing staged archive paths.")?;
        let file = private_file(path)?;
        let metadata = file.metadata()?;
        ensure!(
            (metadata.dev(), metadata.ino()) == self.identity,
            "The staged copy was replaced."
        );
        Ok(file)
    }
}

pub struct PreparedExchange(pub(super) PreparedFile);

pub struct PreparedFile {
    slot: Staged,
    size: u64,
    digest: String,
    binary: bool,
}

fn diagnostics(file: File, size: u64) -> Result<String> {
    const MARKERS: [&str; 8] = [
        "error:",
        "error[",
        "error]",
        " error",
        "panicked",
        "failed",
        "fatal",
        "traceback",
    ];
    let mut input = BufReader::new(file);
    let (mut at, mut line, mut follow) = (0, 1u64, 0);
    let mut bytes = Vec::new();
    let mut found = String::new();
    while at < size - PREVIEW_HALF && found.len() < DIAGNOSTIC_BYTES {
        bytes.clear();
        // Bound memory use for output without line breaks.
        let count = (&mut input)
            .take(EXCERPT_BYTES)
            .read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        at += count as u64;
        if at > PREVIEW_HALF {
            let text = String::from_utf8_lossy(&bytes);
            let lower = text.to_ascii_lowercase();
            let hit = if lower.starts_with("error") {
                Some(0)
            } else {
                MARKERS.iter().filter_map(|m| lower.find(m)).min()
            }
            // Passing test summaries are not failures.
            .filter(|_| !lower.contains(" 0 failed"));
            if hit.is_some() {
                // The next lines usually name the location.
                follow = 3;
            }
            if follow > 0 {
                follow -= 1;
                let start = text.floor_char_boundary(hit.unwrap_or(0).saturating_sub(100));
                let end = text.floor_char_boundary(start + 300);
                found.push_str(&format!("{line}: {}\n", text[start..end].trim_end()));
            }
        }
        line += u64::from(bytes.ends_with(b"\n"));
    }
    Ok(found)
}

fn preview(mut file: impl Read + Seek, size: u64, binary: bool) -> Result<String> {
    if binary {
        return Ok(format!(
            "Binary output ({size} bytes). Read a byte range instead."
        ));
    }
    let mut bytes = Vec::new();
    if size > 2 * PREVIEW_HALF {
        (&mut file).take(PREVIEW_HALF).read_to_end(&mut bytes)?;
        bytes.extend_from_slice(b"\n[... see archived output ...]\n");
        file.seek(SeekFrom::End(-(PREVIEW_HALF as i64)))?;
    }
    file.take(2 * PREVIEW_HALF).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_copied_ticket_descriptor_does_not_delay_recovery() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Connection::open_in_memory()?;
        crate::init(&db)?;
        let memory = Memory::new(&db, dir.path(), "project", "chat", "run");
        let spool = dir.path().join("spool");
        fs::write(&spool, b"snapshot\n")?;
        let staged = memory.reserve_file()?.copy(&spool)?;
        // A process started at this moment holds the same open file until exec.
        let inherited = File::open(&staged.slot.paths.as_ref().unwrap().1)?;
        db.execute_batch("BEGIN")?;
        staged.finish(&memory, "attach", "demo.txt", false)?;
        db.execute_batch("ROLLBACK")?;
        collect(&db, dir.path())?;
        assert_eq!(fs::read_dir(dir.path().join("evidence"))?.count(), 0);
        drop(inherited);
        Ok(())
    }
}
