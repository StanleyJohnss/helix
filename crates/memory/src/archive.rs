use std::{
    collections::{HashMap, HashSet},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::{Builder, NamedTempFile, TempPath};
use uuid::Uuid;

use super::{FAMILY_BLOCK, Memory};

#[path = "auto_recall.rs"]
mod auto_recall;

#[path = "preview.rs"]
mod preview;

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

/// A snapshot of authorized metadata. No database connection, open file or
/// lock travels with it to the blocking worker.
pub struct ReadPlan {
    owner: Owner,
    request: ReadRequest,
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

/// A decoder may open only the archived snapshot identified by a client
/// video reference. The archive path never becomes a model tool result.
pub struct VideoPlan {
    root: PathBuf,
    block: Block,
}

impl VideoPlan {
    /// Run on a blocking worker after releasing the database lock.
    pub fn video_path(self, cancelled: impl Fn() -> bool) -> Result<PathBuf> {
        self.block.verify(&self.root, &cancelled, io::sink())?;
        object_path(&self.root, &self.block.id)
    }
}

/// The archived bytes of one file from this conversation, for the user to keep.
pub struct CopyPlan {
    root: PathBuf,
    block: Block,
}

impl CopyPlan {
    /// Run on a blocking worker after releasing the database lock.
    pub fn write(self, out: impl Write, cancelled: impl Fn() -> bool) -> Result<()> {
        self.block.verify(&self.root, &cancelled, out)?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct Recall {
    query: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

/// Read results can only be unwrapped after checking for moves or deletions
/// that happened while the database was unlocked.
pub struct ReadResult {
    owner: Owner,
    digests: String,
    revision: Option<i64>,
    value: Value,
}

impl ReadResult {
    pub(super) fn encoded_len(&self) -> Result<usize> {
        Ok(serde_json::to_vec(&self.value)?.len())
    }

    pub fn finish(self, memory: &Memory<'_>) -> Result<Value> {
        ensure!(
            self.owner == memory.owner(),
            "The source owner changed during the read."
        );
        if let Some(revision) = self.revision {
            ensure!(
                memory.current()?.number == revision,
                "Context changed during automatic recall."
            );
        }
        let stale: bool = memory.db.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM json_each(?4) AS scan
                WHERE NOT EXISTS (SELECT 1 FROM memory_blocks b
                    WHERE b.id=scan.key AND b.digest=scan.value AND b.project=?1
                      AND (b.thread=?2 OR b.shared=1 OR {FAMILY_BLOCK})))"
            ),
            params![
                memory.project,
                memory.thread,
                memory.family()?,
                self.digests
            ],
            |row| row.get(0),
        )?;
        ensure!(!stale, "A source is no longer available. Retry the read.");
        Ok(self.value)
    }
}

impl ReadPlan {
    /// Use a blocking worker. The caller checks the run revision before
    /// preparation and again immediately before handing off the result.
    pub fn execute(self, cancelled: impl Fn() -> bool) -> Result<ReadResult> {
        self.execute_with_search_wait(cancelled, crate::search::check_again)
    }

    /// The service can wait for a search process, cancellation or the remaining
    /// deadline. The caller must leave the child unreaped for group cleanup.
    pub fn execute_with_search_wait(
        self,
        cancelled: impl Fn() -> bool,
        wait: impl Fn(u32, Duration) -> io::Result<()>,
    ) -> Result<ReadResult> {
        ensure!(!cancelled(), "Cancelled");
        let root = &self.owner.root;
        let mut digests = serde_json::Map::new();
        let mut revision = None;
        let value = match self.request {
            ReadRequest::AutoRecall {
                blocks,
                terms,
                revision: base,
            } => {
                revision = Some(base);
                auto_recall::excerpts(root, blocks, terms, &cancelled, &mut digests)
            }
            ReadRequest::Search {
                staging,
                blocks,
                query,
                regex,
                next,
            } => {
                let control = crate::search::Control {
                    cancelled: &cancelled,
                    wait: &wait,
                };
                let (value, count) =
                    search(root, &staging, &blocks, &query, regex, next, &control)?;
                for block in blocks.into_iter().take(count) {
                    digests.insert(block.id, Value::String(block.digest));
                }
                value
            }
            ReadRequest::One(block, op) => {
                let value = block.read(root, op, &cancelled)?;
                digests.insert(block.id.clone(), Value::String(block.digest.clone()));
                value
            }
        };
        ensure!(!cancelled(), "Cancelled");
        Ok(ReadResult {
            owner: self.owner,
            revision,
            digests: serde_json::to_string(&digests)?,
            value,
        })
    }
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

struct Blob<'a> {
    kind: &'a str,
    label: &'a str,
    shared: bool,
    items: Option<String>,
}

struct Writer<'a> {
    file: &'a mut File,
    hash: Sha256,
    size: u64,
    binary: bool,
}

impl Writer<'_> {
    fn research<'a>(
        &mut self,
        query: &str,
        cited: bool,
        output: impl IntoIterator<Item = &'a Value>,
    ) -> Result<()> {
        writeln!(
            self,
            "Query: {query}\nCompleted search with citations: {cited}"
        )?;
        self.write_all(&searchable(output))?;
        Ok(())
    }
}

impl Write for Writer<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        self.hash.update(&buf[..n]);
        self.size += n as u64;
        self.binary |= buf[..n].contains(&0);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Memory<'_> {
    pub(super) fn record(&self, key: &str, kind: &str, items: &[&Value]) -> Result<String> {
        self.record_prepared(key, kind, items, None)
    }

    pub(super) fn record_prepared(
        &self,
        key: &str,
        kind: &str,
        items: &[&Value],
        prepared: Option<PreparedFile>,
    ) -> Result<String> {
        let encoded = serde_json::to_string(items)?;
        let size = encoded.len();
        let blob = Blob {
            kind,
            label: kind,
            // A child uses its run ID as a private thread key. Project peers
            // can look up a lead's text, never another chat's replay items.
            shared: !self.project.starts_with("chat:") && self.thread != self.run,
            items: Some(encoded),
        };
        let id = if let Some(file) = prepared {
            ensure!(
                file.slot.owner.as_ref() == Some(&self.owner()),
                "Exchange owner changed"
            );
            if let Some(id) = self.existing(key, &blob)? {
                id
            } else {
                file.insert(self, key, blob)?
            }
        } else if self.defer_sync && !self.db.is_autocommit() && kind != "exchange" {
            if let Some(id) = self.existing(key, &blob)? {
                id
            } else {
                let bytes = searchable(items.iter().copied());
                // The complete replay input is authoritative until the worker
                // publishes the derived search copy. Rollback leaves no files.
                let file = Held {
                    id: Uuid::new_v4().to_string(),
                    size: bytes.len() as u64,
                    digest: format!("{:x}", Sha256::digest(&bytes)),
                    binary: bytes.contains(&0),
                };
                self.register_file(&file, key, &blob)?;
                self.db
                    .prepare_cached("INSERT INTO memory_pending_sync VALUES (?)")?
                    .execute([&file.id])?;
                file.id
            }
        } else {
            self.save(key, blob, |file| {
                file.write_all(&searchable(items.iter().copied()))?;
                Ok(())
            })?
        };
        if kind == "exchange" {
            super::replay::exchange_view(self.db, &id, items, size)?;
        } else {
            super::replay::register(self.db, &id)?;
        }
        Ok(id)
    }

    /// Synchronous callers can save the report directly. The service uses
    /// prepare_research and commit_research around its transaction.
    pub fn research(
        &self,
        key: &str,
        query: &str,
        cited: bool,
        output: &[Value],
    ) -> Result<String> {
        let blob = Blob {
            kind: "file",
            label: "Web research",
            shared: !self.project.starts_with("chat:"),
            items: None,
        };
        self.save(key, blob, |to| to.research(query, cited, output))
    }

    /// A delegated research report is discoverable in its project, but never
    /// outside a standalone chat.
    pub fn commit_research(&self, key: &str, report: PreparedFile) -> Result<String> {
        report.finish(
            self,
            key,
            "Web research",
            !self.project.starts_with("chat:"),
        )
    }

    /// Copy a completed transcript from a service-owned path. Only a trusted
    /// caller can opt into discovery by other authorized chats in the project.
    pub fn archive_file(
        &self,
        key: &str,
        path: &Path,
        label: &str,
        shared: bool,
    ) -> Result<String> {
        let blob = Blob {
            kind: "file",
            label,
            shared,
            items: None,
        };
        self.save(key, blob, |to| {
            io::copy(&mut snapshot_file(path)?, to)?;
            Ok(())
        })
    }

    /// Archive the same private snapshot used to build a message. An attachment
    /// may be changed or replaced after the user has selected it.
    pub fn archive_bytes(
        &self,
        key: &str,
        bytes: &[u8],
        label: &str,
        binary: bool,
    ) -> Result<String> {
        let blob = Blob {
            kind: "file",
            label,
            shared: false,
            items: None,
        };
        self.save(key, blob, |to| {
            to.binary = binary;
            to.write_all(bytes)?;
            Ok(())
        })
    }

    /// Keep a private binary attachment byte-for-byte. Never treat it as text
    /// or try to open it. The service must have authorized this source path.
    pub fn attachment(&self, key: &str, path: &Path, label: &str) -> Result<String> {
        let blob = Blob {
            kind: "file",
            label,
            shared: false,
            items: None,
        };
        self.save(key, blob, |to| {
            to.binary = true;
            io::copy(&mut snapshot_file(path)?, to)?;
            Ok(())
        })
    }

    fn save(
        &self,
        key: &str,
        blob: Blob<'_>,
        write: impl FnOnce(&mut Writer<'_>) -> Result<()>,
    ) -> Result<String> {
        if let Some(id) = self.existing(key, &blob)? {
            return Ok(id);
        }
        self.reserve()?.write(write)?.insert(self, key, blob)
    }

    fn existing(&self, key: &str, blob: &Blob<'_>) -> Result<Option<String>> {
        ensure!(!key.is_empty(), "A stable source key is required.");
        if let Some((id, kind, shared, items)) = self
            .db
            .query_row(
                "SELECT id,kind,shared,items FROM memory_blocks
             WHERE project=? AND thread=? AND run=? AND event_key=?",
                params![self.project, self.thread, self.run, key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
        {
            ensure!(
                kind == blob.kind && shared == blob.shared && items == blob.items,
                "This source key is already in use."
            );
            return Ok(Some(id));
        }

        Ok(None)
    }

    fn owner(&self) -> Owner {
        Owner {
            root: self.root.to_owned(),
            project: self.project.to_owned(),
            thread: self.thread.to_owned(),
            run: self.run.to_owned(),
        }
    }

    fn reserve(&self) -> Result<FileSlot> {
        FileSlot::new(self.db, self.root, Some(self.owner()))
    }

    /// Capture only the database identity and owner. File creation and
    /// cleanup protection begin when the blocking worker starts the copy.
    pub fn reserve_file(&self) -> Result<FileSlot> {
        self.reserve()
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

impl FileSlot {
    /// Serialize the same evidence as record(), without retaining a database lock.
    pub fn prepare_exchange(self, output: &[Value], results: &[Value]) -> Result<PreparedExchange> {
        self.prepare_exchange_with_meter(output, results, None)
    }

    pub fn prepare_exchange_with_meter(
        self,
        output: &[Value],
        results: &[Value],
        meter: Option<&str>,
    ) -> Result<PreparedExchange> {
        let observation = meter.map(super::meter_item);
        let bytes = searchable(output.iter().chain(results).chain(observation.iter()));
        Ok(PreparedExchange(self.bytes(&bytes, false)?))
    }

    /// Archive a research report independently of the caller's tool exchange.
    pub fn prepare_research<'a>(
        self,
        query: &str,
        cited: bool,
        output: impl IntoIterator<Item = &'a Value>,
    ) -> Result<PreparedFile> {
        self.write(|to| to.research(query, cited, output))
    }

    fn new(db: &Connection, root: &Path, owner: Option<Owner>) -> Result<Self> {
        Ok(Self {
            owner,
            root: root.to_owned(),
            staging: staging_name(db)?,
            discard: |_, _| {},
        })
    }

    /// A rejected or replayed request can drop a copy inside the writer.
    /// Let the service schedule both unlinks on its blocking pool.
    pub fn on_discard(mut self, discard: fn(TempPath, TempPath)) -> Self {
        self.discard = discard;
        self
    }

    /// Reserve a name for a file whose run does not exist yet. The run that
    /// passes itself to [`PreparedFile::finish`] becomes the owner.
    pub fn unowned(db: &Connection, root: &Path) -> Result<Self> {
        Self::new(db, root, None)
    }

    pub fn copy(self, path: &Path) -> Result<PreparedFile> {
        self.write(|to| {
            io::copy(&mut snapshot_file(path)?, to)?;
            Ok(())
        })
    }

    pub fn binary(self, bytes: &[u8]) -> Result<PreparedFile> {
        self.bytes(bytes, true)
    }

    pub fn bytes(self, bytes: &[u8], binary: bool) -> Result<PreparedFile> {
        self.write(|to| {
            to.binary = binary;
            to.write_all(bytes)?;
            Ok(())
        })
    }

    /// Copy a source in pieces, so that its size does not decide memory use.
    pub fn stream(self, mut from: impl Read, cancelled: &dyn Fn() -> bool) -> Result<PreparedFile> {
        self.write(|to| {
            let mut buffer = vec![0; 256 * 1024];
            loop {
                ensure!(!cancelled(), "Cancelled");
                let n = from.read(&mut buffer)?;
                if n == 0 {
                    return Ok(());
                }
                to.write_all(&buffer[..n])
                    .context("Could not save evidence. Check available storage.")?;
            }
        })
    }

    fn write(self, write: impl FnOnce(&mut Writer<'_>) -> Result<()>) -> Result<PreparedFile> {
        let (active, ticket, mut temp) = Writing::start(&self.root, &self.staging)?;
        let mut writer = Writer {
            file: temp.as_file_mut(),
            hash: Sha256::new(),
            size: 0,
            binary: false,
        };
        write(&mut writer)?;
        writer.flush()?;
        let size = writer.size;
        let binary = writer.binary;
        let digest = format!("{:x}", writer.hash.finalize());
        temp.as_file()
            .sync_all()
            .context("Could not save evidence. Check available storage.")?;
        let metadata = temp.as_file().metadata()?;
        Ok(PreparedFile {
            slot: Staged {
                identity: (metadata.dev(), metadata.ino()),
                owner: self.owner,
                paths: Some((temp.into_temp_path(), ticket.into_temp_path())),
                discard: self.discard,
                active,
            },
            size,
            binary,
            digest,
        })
    }
}

impl PreparedFile {
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The first bytes of the copy, up to `limit`.
    pub fn read(&self, limit: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.size.min(limit) as usize);
        self.slot.reopen()?.take(limit).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Never searched as text.
    pub fn mark_binary(&mut self) {
        self.binary = true;
    }

    /// Keep the copy for a message that is not yet history. Nothing can read
    /// or search it until [`Memory::adopt`]. Call this in the transaction that
    /// saves the message: without its commit, recovery removes the file.
    pub fn hold(self, db: &Connection) -> Result<Held> {
        let Self {
            slot,
            size,
            binary,
            digest,
        } = self;
        let id = slot.active.0.clone();
        slot.publish(true)?;
        db.execute("INSERT INTO memory_held(id) VALUES(?)", [&id])?;
        Ok(Held {
            id,
            size,
            digest,
            binary,
        })
    }

    pub fn preview(&self) -> Result<String> {
        preview(self.slot.reopen()?, self.size, self.binary)
    }

    /// Bytes of text that the preview leaves out.
    pub fn omitted(&self) -> u64 {
        if self.binary {
            return 0;
        }
        self.size.saturating_sub(2 * PREVIEW_HALF)
    }

    /// Numbered lines that look like errors from the part the preview omits.
    pub fn diagnostics(&self) -> Result<Option<String>> {
        if self.omitted() == 0 {
            return Ok(None);
        }
        let text = diagnostics(self.slot.reopen()?, self.size)?;
        Ok((!text.is_empty()).then_some(text))
    }

    pub fn finish(
        self,
        memory: &Memory<'_>,
        key: &str,
        label: &str,
        shared: bool,
    ) -> Result<String> {
        ensure!(!key.is_empty(), "A stable source key is required.");
        ensure!(
            self.slot
                .owner
                .as_ref()
                .is_none_or(|owner| *owner == memory.owner()),
            "The source owner changed during the copy."
        );
        let blob = Blob {
            kind: "file",
            label,
            shared,
            items: None,
        };
        if let Some(id) = memory.existing(key, &blob)? {
            ensure!(
                memory.block(&id)?.digest == self.digest,
                "Source content changed during recovery."
            );
            return Ok(id);
        }
        self.insert(memory, key, blob)
    }

    fn insert(self, memory: &Memory<'_>, key: &str, blob: Blob<'_>) -> Result<String> {
        let Self {
            slot,
            size,
            binary,
            digest,
        } = self;
        let held = Held {
            id: slot.active.0.clone(),
            size,
            digest,
            binary,
        };
        if memory.db.is_autocommit() {
            memory.register_file(&held, key, &blob)?;
            slot.publish(false)?;
        } else {
            slot.publish(true)?;
            memory.register_file(&held, key, &blob)?;
        }
        Ok(held.id)
    }
}

/// An archive copy kept outside history. See [`PreparedFile::hold`].
pub struct Held {
    pub id: String,
    pub size: u64,
    pub digest: String,
    pub binary: bool,
}

impl Held {
    fn open(&self, root: &Path) -> Result<File> {
        let file = private_file(&object_path(root, &self.id)?)
            .context("The saved attachment is unavailable.")?;
        ensure!(
            file.metadata()?.len() == self.size,
            "The saved attachment changed."
        );
        Ok(file)
    }

    /// Stream a withdrawn attachment to a draft without loading a video into RAM.
    pub fn copy_to(&self, root: &Path, target: &mut File) -> Result<()> {
        let copied = io::copy(&mut self.open(root)?, target)?;
        ensure!(copied == self.size, "The saved attachment changed.");
        Ok(())
    }

    /// The first bytes of the copy, up to `limit`.
    pub fn read(&self, root: &Path, limit: u64) -> Result<Vec<u8>> {
        let file = self.open(root)?;
        let mut bytes = Vec::with_capacity(self.size.min(limit) as usize);
        file.take(limit).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

impl Memory<'_> {
    fn register_file(&self, file: &Held, key: &str, blob: &Blob<'_>) -> Result<()> {
        let label: String = blob.label.chars().take(200).collect();
        // Keep the old flag readable. Existing filtered records cannot be restored.
        self.db.execute(
            "INSERT INTO memory_blocks
             (id,project,thread,run,event_key,kind,label,shared,items,bytes,digest,binary,redacted)
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,0)",
            params![
                file.id,
                self.project,
                self.thread,
                self.run,
                key,
                blob.kind,
                label,
                blob.shared,
                blob.items,
                file.size,
                file.digest,
                file.binary
            ],
        )?;
        Ok(())
    }

    /// Make a held copy a source of this chat, without copying it again.
    pub fn adopt(&self, held: &Held, key: &str, label: &str) -> Result<String> {
        ensure!(!key.is_empty(), "A stable source key is required.");
        let blob = Blob {
            kind: "file",
            label,
            shared: false,
            items: None,
        };
        if let Some(id) = self.existing(key, &blob)? {
            ensure!(
                self.block(&id)?.digest == held.digest,
                "Source content changed during recovery."
            );
            return Ok(id);
        }
        self.register_file(held, key, &blob)?;
        self.db
            .execute("DELETE FROM memory_held WHERE id=?", [&held.id])?;
        Ok(held.id.clone())
    }
}

impl Memory<'_> {
    fn block(&self, id: &str) -> Result<Block> {
        self.db
            .query_row(
                &format!("SELECT seq,id,kind,label,thread,run,observed,bytes,digest,shared,binary,redacted,
                CASE WHEN id IN memory_pending_sync THEN items END AS pending
             FROM memory_blocks b WHERE project=?1 AND (thread=?2 OR shared=1 OR {FAMILY_BLOCK}) AND id=?4"),
                params![self.project, self.thread, self.family()?, id],
                Block::from_row,
            )
            .optional()?
            .context("Unknown or unavailable source.")
    }

    fn read_plan(&self, request: ReadRequest) -> ReadPlan {
        ReadPlan {
            owner: self.owner(),
            request,
        }
    }

    /// The service verifies the command-to-source link in the event log.
    pub fn prepare_command(&self, id: &str) -> Result<ReadPlan> {
        let block = self.block(id)?;
        ensure!(
            block.run == self.run && block.kind == "file",
            "Command not found"
        );
        Ok(self.read_plan(ReadRequest::One(Arc::new(block), Operation::Command)))
    }

    /// Only a service-registered upload in this conversation counts. The
    /// projection keeps this query independent of the inline audio size.
    fn upload_kind(&self, block: &Block) -> Result<Option<String>> {
        if !block.binary || block.thread != self.thread {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT json_extract(s.value,'$.media')
             FROM memory_blocks u JOIN memory_views v ON v.owner=u.id JOIN json_each(v.slots) s
             WHERE u.project=? AND u.thread=? AND u.run=? AND u.kind='user' AND s.key=?",
                params![self.project, self.thread, block.run, block.id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn prepare_video(&self, id: &str) -> Result<VideoPlan> {
        let block = self.block(id)?;
        ensure!(
            self.upload_kind(&block)?.as_deref() == Some("Video"),
            "Unknown video attachment."
        );
        Ok(VideoPlan {
            root: self.root.to_owned(),
            block,
        })
    }

    pub fn prepare_copy(&self, id: &str) -> Result<CopyPlan> {
        let block = self.block(id)?;
        ensure!(
            block.kind == "file" && block.thread == self.thread,
            "Unknown attachment."
        );
        Ok(CopyPlan {
            root: self.root.to_owned(),
            block,
        })
    }

    pub fn prepare_source(&self, id: &str, start: u64) -> Result<ReadPlan> {
        let block = self.block(id)?;
        let op = match self.upload_kind(&block)?.as_deref() {
            Some(kind @ ("Audio" | "Video")) => Operation::MediaInfo(kind.to_owned()),
            _ => Operation::Source(start.max(1)),
        };
        Ok(self.read_plan(ReadRequest::One(Arc::new(block), op)))
    }

    pub fn prepare_read(&self, args: &Value) -> Result<ReadPlan> {
        if args["op"] == "search" {
            return self.prepare_search(args);
        }
        let id = args["id"]
            .as_str()
            .or_else(|| args["source_id"].as_str())
            .context("Specify a source ID.")?;
        let op = match args["op"].as_str() {
            Some("read") => Operation::Lines(serde_json::from_value(json!({
                "id":id, "start":args["start"], "end":args["end"]
            }))?),
            Some("recall") => Operation::Recall(Recall::deserialize(args)?),
            Some("bytes") => Operation::Bytes {
                offset: args["offset"].as_u64().unwrap_or(0),
                limit: args["limit"].as_u64().unwrap_or(16_384),
            },
            Some("image") => Operation::Image,
            _ => bail!("Expected a read, recall, bytes, image or search operation."),
        };
        Ok(self.read_plan(ReadRequest::One(Arc::new(self.block(id)?), op)))
    }

    fn prepare_search(&self, args: &Value) -> Result<ReadPlan> {
        let query = args["query"].as_str().context("Specify a search query.")?;
        let regex = match &args["regex"] {
            Value::Null => false,
            Value::Bool(enabled) => *enabled,
            _ => bail!("Use true or false for regex."),
        };
        ensure!(
            !query.is_empty() && query.len() <= 4096 && !query.contains(['\n', '\r', '\0']),
            "Search for a single line of up to 4096 bytes."
        );
        let (blocks, next) = self.page(args, true)?;
        Ok(self.read_plan(ReadRequest::Search {
            staging: staging_name(self.db)?,
            blocks,
            query: query.into(),
            regex,
            next,
        }))
    }

    fn page(&self, args: &Value, search: bool) -> Result<(Vec<Block>, Option<i64>)> {
        const MAX_BYTES: u64 = 128 * 1024 * 1024;
        let limit = if search { 480 } else { PAGE };
        let before = args["before"].as_i64().unwrap_or(i64::MAX);
        // Merge disjoint scans. A shared source from a relative must appear only once.
        let mut statement = self.db.prepare_cached(
            &format!("SELECT seq,id,kind,label,thread,run,observed,bytes,digest,shared,binary,redacted,
                CASE WHEN NOT ?5 AND id IN memory_pending_sync THEN items END AS pending
             FROM memory_blocks WHERE project=?1 AND thread=?2 AND seq<?4 AND (binary=0 OR ?5)
             UNION ALL
             SELECT seq,id,kind,label,thread,run,observed,bytes,digest,shared,binary,redacted,
                CASE WHEN NOT ?5 AND id IN memory_pending_sync THEN items END AS pending
             FROM memory_blocks WHERE project=?1 AND thread<>?2 AND shared=1 AND seq<?4 AND (binary=0 OR ?5)
             UNION ALL
             SELECT seq,id,kind,label,thread,run,observed,bytes,digest,shared,binary,redacted,
                CASE WHEN NOT ?5 AND id IN memory_pending_sync THEN items END AS pending
             FROM memory_blocks b WHERE project=?1 AND thread<>?2 AND shared=0
                AND {FAMILY_BLOCK} AND seq<?4 AND (binary=0 OR ?5)
             ORDER BY seq DESC LIMIT ?6"),
        )?;
        let rows = statement.query_map(
            params![
                self.project,
                self.thread,
                self.family()?,
                before,
                !search,
                limit + 1
            ],
            Block::from_row,
        )?;
        let mut blocks = Vec::new();
        let mut next = None;
        let mut bytes = 0u64;
        for row in rows {
            let block = row?;
            bytes = bytes.saturating_add(block.bytes);
            // A lone large file must remain searchable on its own page.
            if blocks.len() == limit || (search && !blocks.is_empty() && bytes > MAX_BYTES) {
                next = Some(block.seq.saturating_add(1));
                break;
            }
            blocks.push(block);
        }
        Ok((blocks, next))
    }

    pub(super) fn index(&self, args: &Value) -> Result<Value> {
        let (blocks, next) = self.page(args, false)?;
        let memory = self.current()?;
        let choices = self.hideable()?;
        let index: Vec<Value> = blocks
            .iter()
            .map(|block| {
                let mut value = block.info();
                value["hidden"] = json!(memory.state.hidden.contains(&block.id));
                if let Some(payload) = choices.get(&block.id) {
                    value["hideable"] = json!(payload.kind);
                }
                value
            })
            .collect();
        Ok(
            json!({"blocks":index,"next":next,"revision":memory.number,"note":memory.state.note,
                  "evidence":memory.state.evidence,"unavailable":memory.unavailable}),
        )
    }

    pub(super) fn prepare_excerpts(&self, excerpts: &[Excerpt]) -> Vec<Result<ReadPlan>> {
        // Multiple ranges may refer to the same large, still-pending record.
        let mut blocks = HashMap::new();
        excerpts
            .iter()
            .map(|item| {
                let block = match blocks.entry(&item.id) {
                    std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        Arc::clone(entry.insert(Arc::new(self.block(&item.id)?)))
                    }
                };
                Ok(self.read_plan(ReadRequest::One(block, Operation::Lines(item.clone()))))
            })
            .collect()
    }

    pub(super) fn read_excerpt(&self, excerpt: &Excerpt) -> Result<Value> {
        self.block(&excerpt.id)?
            .lines(self.root, excerpt, &|| false)
    }

    /// Return the saved image bytes and media type for the UI.
    pub fn image(&self, id: &str) -> Result<Option<Value>> {
        let block = self.block(id)?;
        block
            .binary
            .then(|| block.image(self.root, &|| false))
            .transpose()
    }

    /// The preview may omit the middle of a long output. The archive retains it.
    pub fn preview(&self, id: &str) -> Result<String> {
        let block = self.block(id)?;
        preview(block.open(self.root, &|| false)?, block.bytes, block.binary)
    }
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

struct Interruptible<'a> {
    file: Box<dyn Input>,
    cancelled: &'a dyn Fn() -> bool,
}

impl Read for Interruptible<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.cancelled)() {
            return Err(io::Error::other("Cancelled"));
        }
        self.file.read(buffer)
    }
}

impl Block {
    fn read(
        &self,
        root: &Path,
        operation: Operation,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Value> {
        match operation {
            Operation::Command => {
                ensure!(self.bytes <= 2 * 1024 * 1024, "Command too large");
                let mut bytes = Vec::with_capacity(self.bytes as usize);
                self.verify(root, cancelled, &mut bytes)?;
                Ok(json!({"text":String::from_utf8(bytes)?}))
            }
            Operation::MediaInfo(kind) => Ok(json!({
                "source_id":self.id,"start":1,"end":1,
                "text":format!("{kind} {} ({} bytes)", self.label, self.bytes)
            })),
            Operation::Source(_) if self.binary => self.image(root, cancelled),
            Operation::Image => {
                ensure!(self.binary, "This source is text. Use read instead.");
                self.image(root, cancelled)
            }
            Operation::Source(start) => {
                let excerpt = Excerpt {
                    id: self.id.clone(),
                    start: Some(start),
                    end: None,
                };
                let mut result = self.lines(root, &excerpt, cancelled)?;
                result["offset"] = json!(start);
                result["source_id"] = json!(self.id);
                Ok(result)
            }
            Operation::Lines(excerpt) => self.lines(root, &excerpt, cancelled),
            Operation::Recall(request) => self.recall(root, request, cancelled),
            Operation::Bytes { offset, limit } => self.bytes(root, offset, limit, cancelled),
        }
    }

    /// Locate a literal even on very long lines. Collect the excerpt during
    /// verification so its bytes and the bytes used for the digest agree.
    fn recall(&self, root: &Path, request: Recall, cancelled: &dyn Fn() -> bool) -> Result<Value> {
        let size = usize::try_from(self.bytes)?;
        let offset = request.offset.unwrap_or(0);
        let limit = request.limit.unwrap_or(2048);
        let query = request.query.as_deref();
        ensure!(
            !self.binary,
            "This source is binary. Use bytes to select a range."
        );
        ensure!(
            offset <= size && (1..=32_768).contains(&limit),
            "Use an offset within the source and a byte limit from 1 to 32768."
        );
        ensure!(
            query.is_none_or(|q| !q.is_empty() && q.len() <= limit),
            "Use a nonempty literal that fits within the requested byte limit."
        );

        let mut window = Vec::new();
        let mut base = 0;
        let mut answer = None;
        self.verify_chunks(root, cancelled, |chunk| {
            if answer.is_some() {
                return Ok(());
            }
            window.extend_from_slice(chunk);
            let eof = base + window.len() == size;
            let text = match std::str::from_utf8(&window) {
                Ok(text) => text,
                Err(e) if !eof && e.error_len().is_none() => {
                    std::str::from_utf8(&window[..e.valid_up_to()])?
                }
                Err(_) => bail!("Invalid UTF-8. Use bytes for an exact byte range."),
            };
            let from = offset.saturating_sub(base);
            let target = if from > text.len() {
                None
            } else if let Some(q) = query {
                let start = text.ceil_char_boundary(from);
                text[start..].find(q).map(|i| start + i)
            } else {
                Some(text.floor_char_boundary(from))
            };
            if let Some(pos) = target {
                let before = query.map_or(0, |q| (limit - q.len()) / 2);
                let start = text.ceil_char_boundary(pos.saturating_sub(before));
                if eof || start + limit <= text.len() {
                    let end = text.floor_char_boundary(start + limit);
                    ensure!(
                        start < end || base + start == size,
                        "Increase the limit to fit the first character."
                    );
                    answer = Some(json!({
                        "source": self.info(), "text": &text[start..end], "offset": base + start,
                        "match_offset": query.map(|_| base + pos),
                        "next": (base + end < size).then_some(base + end)
                    }));
                    return Ok(());
                }
            }
            // Keep enough context for a match or excerpt split across chunks,
            // including an incomplete trailing UTF-8 character.
            let trim = text.floor_char_boundary(text.len().saturating_sub(limit));
            window.drain(..trim);
            base += trim;
            Ok(())
        })?;
        Ok(answer.unwrap_or_else(|| json!({
            "source": self.info(), "text": "", "offset": offset, "match_offset": null, "next": null
        })))
    }

    fn lines(&self, root: &Path, excerpt: &Excerpt, cancelled: &dyn Fn() -> bool) -> Result<Value> {
        let start = excerpt.start.unwrap_or(1);
        let end = excerpt
            .end
            .unwrap_or(start.saturating_add(39))
            .min(start.saturating_add(499));
        ensure!(
            start > 0 && end >= start,
            "Choose a range starting at line 1 or later."
        );
        ensure!(
            !self.binary,
            "This source is binary. Use bytes to select a range."
        );
        let mut reader = BufReader::new(Interruptible {
            file: self.open(root, cancelled)?,
            cancelled,
        });
        for _ in 1..start {
            ensure!(
                reader.skip_until(b'\n')? > 0,
                "The first requested line does not exist."
            );
        }
        let mut bytes = Vec::new();
        let mut last = start - 1;
        for number in start..=end {
            let mut limited = (&mut reader).take(EXCERPT_BYTES + 1 - bytes.len() as u64);
            if limited.read_until(b'\n', &mut bytes)? == 0 {
                break;
            }
            ensure!(
                bytes.len() as u64 <= EXCERPT_BYTES,
                "Excerpt exceeds 64 KiB. Select fewer lines or use recall with a query or byte offset."
            );
            last = number;
        }
        ensure!(
            last >= start || (self.bytes == 0 && start == 1),
            "The requested line does not exist."
        );
        let text = String::from_utf8(bytes)
            .context("Invalid UTF-8. Use bytes for an exact byte range.")?;
        let next = if reader.fill_buf()?.is_empty() {
            None
        } else {
            Some(last + 1)
        };
        Ok(json!({"source":self.info(),"start":start,"end":last,"text":text,"next":next}))
    }

    fn image(&self, root: &Path, cancelled: &dyn Fn() -> bool) -> Result<Value> {
        ensure!(
            self.bytes <= 12 * 1024 * 1024,
            "Image exceeds the 12 MiB limit."
        );
        let mut bytes = Vec::with_capacity(self.bytes as usize);
        self.verify(root, cancelled, &mut bytes)?;
        let mime = super::media::mime(&bytes)
            .filter(|mime| mime.starts_with("image/"))
            .context("This binary source is not a supported image.")?;
        Ok(json!({"source_id":self.id,"image_base64":STANDARD.encode(bytes),"mime_type":mime}))
    }

    fn bytes(
        &self,
        root: &Path,
        offset: u64,
        limit: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Value> {
        ensure!(
            (1..=32_768).contains(&limit) && offset <= self.bytes,
            "Invalid byte range."
        );
        let mut file = self.open(root, cancelled)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        let end = offset + bytes.len() as u64;
        Ok(
            json!({"source":self.info(),"offset":offset,"next":(end<self.bytes).then_some(end),
                  "base64":STANDARD.encode(&bytes)}),
        )
    }
}

fn search(
    root: &Path,
    staging: &str,
    blocks: &[Block],
    query: &str,
    regex: bool,
    mut next: Option<i64>,
    control: &crate::search::Control<'_>,
) -> Result<(Value, usize)> {
    let cancelled = control.cancelled;
    let mut unavailable = Vec::new();
    let mut hits = Vec::new();
    let mut scanned = 0;
    for page in blocks.chunks(PAGE) {
        let mut files = Vec::new();
        let mut pending = Vec::new();
        let mut needs_rg = regex;
        for block in page {
            ensure!(!cancelled(), "Cancelled");
            scanned += 1;
            let mut verify = |out: &mut dyn Write| {
                block.verify_chunks(root, cancelled, |chunk| {
                    // A literal miss rules out a source only if the entire text
                    // fits this read. Let rg handle split matches and other encodings.
                    if !needs_rg {
                        needs_rg = chunk.len() as u64 != block.bytes
                            || std::str::from_utf8(chunk).map_or(true, |text| text.contains(query));
                    }
                    Ok(out.write_all(chunk)?)
                })
            };
            if block.pending.is_some() {
                // rg needs paths. A pending row may have been deleted since
                // planning, so use a private, crash-reclaimable scratch copy.
                let (active, ticket, mut temp) = Writing::start(root, staging)?;
                if verify(&mut temp).is_ok() {
                    files.push((active.0.clone(), block));
                    pending.push((temp, ticket, active));
                } else {
                    unavailable.push(block.id.clone());
                }
            } else if verify(&mut io::sink()).is_ok() {
                files.push((block.id.clone(), block));
            } else {
                unavailable.push(block.id.clone());
            }
        }
        // Still report a missing executable even on a page with no matches.
        let rg = (!files.is_empty()).then(ripgrep).transpose()?;
        if let Some(rg) = rg.filter(|_| needs_rg) {
            let mut command = Command::new(rg);
            if !regex {
                command.arg("--fixed-strings");
            }
            command
                .current_dir(directory(root, "evidence")?)
                .args([
                    "--no-config",
                    "--text",
                    "--encoding",
                    "none",
                    "--line-number",
                    "--no-heading",
                    "--color=never",
                    "--with-filename",
                    "--threads=1",
                    "--max-count=8",
                    "--max-columns=320",
                    "--max-columns-preview",
                    "-f",
                    "-",
                    "--",
                ])
                .args(files.iter().map(|(name, _)| name));
            let output = crate::search::capture(&mut command, query, control)?;
            for line in String::from_utf8_lossy(&output).lines() {
                let mut parts = line.splitn(3, ':');
                let id = parts.next().unwrap_or_default();
                let number = parts
                    .next()
                    .context("Missing search line number.")?
                    .parse::<u64>()?;
                let text = parts.next().context("Missing search preview.")?;
                let source = files
                    .iter()
                    .find_map(|(name, source)| (name == id).then_some(*source))
                    .context("Unexpected search source.")?;
                let id = &source.id;
                hits.push((
                    source.seq,
                    json!({"id":id,"line":number,"preview":text,"observed":source.observed,
                        "thread":source.thread,"run":source.run,"kind":source.kind,"label":source.label}),
                ));
            }
        }
        if hits.len() >= 32 || unavailable.len() >= PAGE {
            if scanned < blocks.len() {
                next = Some(blocks[scanned - 1].seq);
            }
            break;
        }
    }
    hits.sort_by_key(|(seq, _)| std::cmp::Reverse(*seq));
    if hits.len() > 32 {
        // Continue at a block boundary to avoid losing matches in a file.
        let last = hits[31].0;
        hits.retain(|(seq, _)| *seq >= last);
        next = Some(last);
    }
    let matches: Vec<_> = hits.into_iter().map(|(_, v)| v).collect();
    Ok((
        json!({"matches":matches,"next":next,"unavailable":unavailable,"per_file_limit":8,"searched_blocks":scanned}),
        scanned,
    ))
}

/// The bundled `rg`, or the one on PATH in a development build.
pub fn ripgrep() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let mut directories = Vec::new();
    if let Some(bundle) = executable
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
    {
        directories.push(bundle.to_owned());
    }
    if let Some(path) = std::env::var_os("PATH") {
        directories.extend(std::env::split_paths(&path));
    }
    directories.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    for directory in directories {
        let candidate = directory.join("rg");
        if candidate
            .metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        {
            // Search runs inside the evidence directory, even for relative PATH entries.
            return Ok(std::path::absolute(candidate)?);
        }
    }
    bail!("Search needs ripgrep. Install rg or add it to PATH.")
}

/// Only the derived search file for a message or signal may await sync.
/// The ID and complete replay items commit in the same transaction.
pub struct RecordSync {
    id: String,
    staging: String,
}

impl RecordSync {
    pub fn pending(db: &Connection) -> Result<bool> {
        Ok(db
            .prepare_cached("SELECT 1 FROM memory_pending_sync LIMIT 1")?
            .exists([])?)
    }

    pub fn batch(db: &Connection) -> Result<Vec<Self>> {
        let staging = staging_name(db)?;
        Ok(db
            .prepare_cached("SELECT id FROM memory_pending_sync")?
            .query_map([], |r| {
                Ok(Self {
                    id: r.get(0)?,
                    staging: staging.clone(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn load(&self, db: &Connection) -> Result<Option<(String, String)>> {
        Ok(db
            .prepare_cached(
                "SELECT items,digest FROM memory_blocks WHERE id=? AND id IN memory_pending_sync AND kind IN ('user','signal')"
            )?
            .query_row([&self.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// Called by the blocking worker without a database lock.
    pub fn sync(&self, root: &Path, items: &str, digest: &str) -> Result<()> {
        let path = object_path(root, &self.id)?;
        // A power loss can roll back an unsynced WAL receipt. Keep a
        // store-specific ticket so startup can also reclaim that orphan.
        let ticket = directory(root, &self.staging)?.join(&self.id);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(ticket)
        {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        fill_record(&path, items, digest)?.sync_all()?;
        Ok(())
    }

    /// One WAL commit for the whole drain. A crash before acknowledgement
    /// leaves only replayable work, including any already synced copies.
    pub fn finish_batch(db: &Connection, saved: &[Self]) -> Result<()> {
        let ids = saved.iter().map(|record| &record.id).collect::<Vec<_>>();
        db.prepare_cached(
            "DELETE FROM memory_pending_sync WHERE id IN (SELECT value FROM json_each(?))",
        )?
        .execute([serde_json::to_string(&ids)?])?;
        Ok(())
    }

    fn finish(&self, db: &Connection) -> Result<()> {
        db.prepare_cached("DELETE FROM memory_pending_sync WHERE id=?")?
            .execute([&self.id])?;
        Ok(())
    }

    /// Only at startup under the single-writer lease. A crash can leave a
    /// partially written or absent file. Never rebuild an acknowledged source.
    pub fn recover(db: &Connection, root: &Path) -> Result<()> {
        let mut result = Ok(());
        for record in Self::batch(db)? {
            // Keep the first error for diagnostics, but repair independent copies.
            if let Err(error) = record.recover_one(db, root)
                && result.is_ok()
            {
                result = Err(error);
            }
        }
        result
    }

    fn recover_one(&self, db: &Connection, root: &Path) -> Result<()> {
        if let Some((items, digest)) = self.load(db)? {
            self.sync(root, &items, &digest)?;
        }
        self.finish(db)
    }
}

fn fill_record(path: &Path, items: &str, digest: &str) -> Result<File> {
    // The service serializes publishing a pending copy with unlinking it.
    // The only other caller is startup recovery under the service lease.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "Invalid evidence file."
    );
    if metadata.len() != 0 {
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        if format!("{:x}", hash.finalize()) == digest {
            return Ok(file);
        }
        file.rewind()?;
    }
    {
        let items: Vec<Value> = serde_json::from_str(items)?;
        let bytes = searchable(&items);
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == digest,
            "Cannot recover archive text."
        );
        if metadata.len() != 0 {
            file.set_len(0)?;
        }
        if let Err(error) = file.write_all(&bytes) {
            file.set_len(0)?;
            return Err(error.into());
        }
    }
    Ok(file)
}

/// Settle interrupted writes and committed revocations. Run outside a transaction
/// while the service holds its single-writer lease. Safe to retry.
pub fn collect(db: &Connection, root: &Path) -> Result<()> {
    let plan = Collection::plan(db)?;
    plan.remove(root, |id| Collection::retained(db, id))?;
    plan.finish(db)
}

/// Snapshot committed tombstones. Ticket ownership must be checked later,
/// after observing a completed writer, since a new copy can commit meanwhile.
pub struct Collection {
    staging: String,
    ids: Vec<String>,
}

impl Collection {
    pub fn plan(db: &Connection) -> Result<Self> {
        ensure!(
            db.is_autocommit(),
            "Commit revocations before collecting evidence."
        );
        let ids = db
            .prepare("SELECT id FROM memory_unlink")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            staging: staging_name(db)?,
            ids,
        })
    }

    pub fn retained(db: &Connection, id: &str) -> Result<bool> {
        Ok(db.prepare_cached(
            "SELECT 1 FROM memory_blocks WHERE id=?1 UNION ALL SELECT 1 FROM memory_held WHERE id=?1"
        )?.exists([id])?)
    }

    pub fn remove(&self, root: &Path, retained: impl Fn(&str) -> Result<bool>) -> Result<()> {
        for entry in fs::read_dir(directory(root, &self.staging)?)? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !Uuid::parse_str(&id).is_ok_and(|uuid| uuid.to_string() == id) {
                continue;
            }
            if reservations().contains(&id) {
                continue;
            }
            let ticket = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path())
            {
                Ok(file) => file,
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ELOOP) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let metadata = ticket.metadata()?;
            if !metadata.is_file() || metadata.len() != 0 {
                continue;
            }
            match ticket.try_lock() {
                Ok(()) => (),
                Err(fs::TryLockError::WouldBlock) => continue,
                Err(error) => return Err(error.into()),
            }
            if !retained(&id)? {
                unlink(root, &id)?;
            }
            // A writer that gave up may have removed its own ticket meanwhile.
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => (),
            }
        }
        for id in &self.ids {
            unlink(root, id)?;
        }
        Ok(())
    }

    pub fn finish(self, db: &Connection) -> Result<()> {
        if !self.ids.is_empty() {
            db.execute(
                "DELETE FROM memory_unlink WHERE id IN (SELECT value FROM json_each(?))",
                [serde_json::to_string(&self.ids)?],
            )?;
        }
        Ok(())
    }
}

fn unlink(root: &Path, id: &str) -> Result<()> {
    match fs::remove_file(object_path(root, id)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Move one completed thread inside the service's ownership transaction.
/// Children use their own thread keys. The service moves each child separately.
pub fn reassign_thread(db: &Connection, from: &str, to: &str, thread: &str) -> Result<()> {
    ensure!(
        !thread.is_empty() && !from.is_empty() && !to.is_empty(),
        "Missing chat or scope."
    );
    if from == to {
        return Ok(());
    }
    db.execute_batch("SAVEPOINT memory_move")?;
    let result = (|| -> Result<()> {
        let occupied: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_blocks WHERE project=?1 AND thread=?2
             UNION ALL SELECT 1 FROM memory_revisions WHERE project=?1 AND thread=?2)",
            [to, thread],
            |r| r.get(0),
        )?;
        ensure!(
            !occupied,
            "The destination already contains this chat's memory."
        );
        db.execute(
            "UPDATE memory_blocks SET project=?, shared=0 WHERE project=? AND thread=?",
            [to, from, thread],
        )?;
        db.execute(
            "UPDATE memory_revisions SET project=? WHERE project=? AND thread=?",
            [to, from, thread],
        )?;
        db.execute(
            "DELETE FROM memory_scope_limits WHERE project=? AND thread=?",
            [from, thread],
        )?;
        db.execute(
            "INSERT INTO memory_scope_limits(project,thread,through_revision)
             SELECT project,thread,max(revision) FROM memory_revisions
             WHERE project=? AND thread=? GROUP BY project,thread",
            [to, thread],
        )?;
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO memory_move")?;
    }
    db.execute_batch("RELEASE memory_move")?;
    result
}

pub fn delete_thread(db: &Connection, root: &Path, project: &str, thread: &str) -> Result<()> {
    revoke(db, root, project, Some(thread))
}

pub fn delete_project(db: &Connection, root: &Path, project: &str) -> Result<()> {
    revoke(db, root, project, None)
}

fn revoke(db: &Connection, root: &Path, project: &str, thread: Option<&str>) -> Result<()> {
    db.execute_batch("SAVEPOINT memory_delete")?;
    let result = (|| -> Result<()> {
        db.execute(
            "DELETE FROM memory_scope_limits WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        db.execute(
            "DELETE FROM memory_revisions WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        db.execute(
            "DELETE FROM memory_blocks WHERE project=?1 AND (?2 IS NULL OR thread=?2)",
            params![project, thread],
        )?;
        Ok(())
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO memory_delete")?;
    }
    db.execute_batch("RELEASE memory_delete")?;
    result?;
    if db.is_autocommit() {
        collect(db, root)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
