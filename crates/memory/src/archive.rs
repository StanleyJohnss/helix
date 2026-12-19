use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::Builder;
use uuid::Uuid;

use super::{Memory, redact, scrub};

const PAGE: usize = 48;
const EXCERPT_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
struct Block {
    seq: i64,
    id: String,
    kind: String,
    label: String,
    run: String,
    observed: i64,
    bytes: u64,
    digest: String,
    shared: bool,
    binary: bool,
    redacted: bool,
}

impl Block {
    fn from_row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            seq: r.get("seq")?,
            id: r.get("id")?,
            kind: r.get("kind")?,
            label: r.get("label")?,
            run: r.get("run")?,
            observed: r.get("observed")?,
            bytes: r.get("bytes")?,
            digest: r.get("digest")?,
            shared: r.get("shared")?,
            binary: r.get("binary")?,
            redacted: r.get("redacted")?,
        })
    }

    fn info(&self) -> Value {
        json!({
            "id":self.id,"kind":self.kind,"label":self.label,"run":self.run,
            "observed":self.observed,"bytes":self.bytes,"shared":self.shared,
            "binary":self.binary,"redacted":self.redacted
        })
    }

    fn open(&self, root: &Path) -> Result<File> {
        let path = object_path(root, &self.id)?;
        let mut file =
            regular_file(&path).context("Source unavailable. The archive is incomplete.")?;
        let mut digest = Sha256::new();
        let size = io::copy(&mut file, &mut digest)?;
        ensure!(
            size == self.bytes && format!("{:x}", digest.finalize()) == self.digest,
            "Source changed. The archive is incomplete."
        );
        file.rewind()?;
        Ok(file)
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

pub(super) fn regular_file(path: &Path) -> Result<File> {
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

fn pending_dir(db: &Connection, root: &Path) -> Result<PathBuf> {
    let nonce: String = db.query_row(
        "SELECT nonce FROM memory_store WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid evidence store."
    );
    directory(root, &format!(".staging-{nonce}"))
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
fn searchable(items: &[Value]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for item in items {
        if item["type"] == "reasoning" {
            continue;
        }
        if let Some(content) = item["content"].as_str() {
            out.write_all(content.as_bytes())?;
        } else if let Some(parts) = item["content"].as_array() {
            for part in parts {
                if let Some(text) = part["text"].as_str() {
                    writeln!(out, "{text}")?;
                }
                if let Some(annotations) = part["annotations"].as_array() {
                    for annotation in annotations {
                        writeln!(out, "{annotation}")?;
                    }
                }
            }
        } else if let Some(result) = item["output"].as_str() {
            out.write_all(result.as_bytes())?;
        } else if let Some(parts) = item["output"].as_array() {
            for part in parts {
                if let Some(text) = part["text"].as_str() {
                    writeln!(out, "{text}")?;
                }
            }
        } else {
            let mut visible = item.clone();
            if let Some(object) = visible.as_object_mut() {
                object.remove("encrypted_content");
            }
            serde_json::to_writer(&mut out, &visible)?;
        }
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
    }
    Ok(out)
}

struct Blob<'a> {
    kind: &'a str,
    label: &'a str,
    shared: bool,
    items: Option<String>,
    redacted: bool,
}

struct Writer<'a> {
    file: &'a mut File,
    hash: Sha256,
    size: u64,
    binary: bool,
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
    pub(super) fn record(&self, key: &str, kind: &str, items: &[Value]) -> Result<String> {
        let mut safe = items.to_vec();
        safe.iter_mut().for_each(scrub::item);
        let blob = Blob {
            kind,
            label: kind,
            shared: false,
            items: Some(serde_json::to_string(&safe)?),
            redacted: safe != items,
        };
        let id = self.save(key, blob, |file| {
            io::copy(&mut Cursor::new(searchable(&safe)?), file)?;
            Ok(false)
        })?;
        if matches!(kind, "signal" | "user") {
            super::replay::register(self.db, &id)?;
        }
        Ok(id)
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
        ensure!(
            !shared || self.project_access,
            "Project sharing is unavailable in this run."
        );
        let blob = Blob {
            kind: "file",
            label,
            shared,
            items: None,
            redacted: false,
        };
        self.save(key, blob, |to| scrub::copy(regular_file(path)?, to))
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
            redacted: false,
        };
        self.save(key, blob, |to| {
            if binary {
                to.binary = true;
                to.write_all(bytes)?;
                Ok(false)
            } else {
                scrub::copy(bytes, to)
            }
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
            redacted: false,
        };
        self.save(key, blob, |to| {
            to.binary = true;
            io::copy(&mut regular_file(path)?, to)?;
            Ok(false)
        })
    }

    fn save(
        &self,
        key: &str,
        blob: Blob<'_>,
        write: impl FnOnce(&mut Writer<'_>) -> Result<bool>,
    ) -> Result<String> {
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
            return Ok(id);
        }

        let id = Uuid::new_v4().to_string();
        let dir = directory(self.root, "evidence")?;
        // The same connection may be inside a larger service transaction.
        // A zero-byte ticket lets recovery distinguish an interrupted write
        // from a committed object, without deleting any untracked source.
        let mut files = Builder::new();
        files.prefix(&id).rand_bytes(0);
        let ticket = files.tempfile_in(pending_dir(self.db, self.root)?)?;
        let mut temp = files.tempfile_in(&dir)?;
        let mut writer = Writer {
            file: temp.as_file_mut(),
            hash: Sha256::new(),
            size: 0,
            binary: false,
        };
        let redacted = write(&mut writer)? || blob.redacted;
        writer.flush()?;
        let size = writer.size;
        let binary = writer.binary;
        let digest = format!("{:x}", writer.hash.finalize());
        temp.as_file()
            .sync_all()
            .context("Could not save evidence. Check available storage.")?;
        temp.keep()?;
        let label: String = redact(blob.label).chars().take(200).collect();
        let result = self.db.execute(
            "INSERT INTO memory_blocks
             (id,project,thread,run,event_key,kind,label,shared,items,bytes,digest,binary,redacted)
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                self.project,
                self.thread,
                self.run,
                key,
                blob.kind,
                label,
                blob.shared,
                blob.items,
                size,
                digest,
                binary,
                redacted
            ],
        );
        if let Err(err) = result {
            if fs::remove_file(dir.join(&id)).is_err() {
                ticket.keep()?;
            }
            return Err(err.into());
        }
        if !self.db.is_autocommit() {
            ticket.keep()?;
        }
        Ok(id)
    }

    fn block(&self, id: &str) -> Result<Block> {
        self.db
            .query_row(
                "SELECT seq,id,kind,label,run,observed,bytes,digest,shared,binary,redacted
             FROM memory_blocks WHERE id=? AND project=? AND (thread=? OR (? AND shared=1))",
                params![id, self.project, self.thread, self.project_access],
                Block::from_row,
            )
            .optional()?
            .context("Unknown or unavailable source.")
    }

    fn page(&self, args: &Value) -> Result<(Vec<Block>, Option<i64>)> {
        let before = args["before"].as_i64().unwrap_or(i64::MAX);
        let mut statement = self.db.prepare(
            "SELECT seq,id,kind,label,run,observed,bytes,digest,shared,binary,redacted
             FROM memory_blocks WHERE project=? AND (thread=? OR (? AND shared=1))
               AND seq < ? ORDER BY seq DESC LIMIT ?",
        )?;
        let mut blocks = statement
            .query_map(
                params![
                    self.project,
                    self.thread,
                    self.project_access,
                    before,
                    PAGE + 1
                ],
                Block::from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next = if blocks.len() > PAGE {
            blocks.pop();
            blocks.last().map(|b| b.seq)
        } else {
            None
        };
        Ok((blocks, next))
    }

    pub(super) fn index(&self, args: &Value) -> Result<Value> {
        let (blocks, next) = self.page(args)?;
        let memory = self.current()?;
        let choices = self.hideable()?;
        let index: Vec<Value> = blocks
            .iter()
            .map(|block| {
                let mut value = block.info();
                value["hidden"] = json!(memory.state.hidden.contains(&block.id));
                if let Some(kind) = choices.get(&block.id) {
                    value["hideable"] = json!(kind);
                }
                value
            })
            .collect();
        Ok(
            json!({"blocks":index,"next":next,"revision":memory.number,"note":memory.state.note,
                  "evidence":memory.state.evidence,"unavailable":memory.unavailable}),
        )
    }

    pub(super) fn read_excerpt(&self, excerpt: &Excerpt) -> Result<Value> {
        let start = excerpt.start.unwrap_or(1);
        let end = excerpt.end.unwrap_or(start.saturating_add(39));
        ensure!(
            start > 0 && end >= start && end - start < 500,
            "Choose 1 to 500 lines, starting at line 1 or later."
        );
        let block = self.block(&excerpt.id)?;
        ensure!(
            !block.binary,
            "This source is binary. Use bytes to select a range."
        );
        let mut reader = BufReader::new(block.open(self.root)?);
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
                "Excerpt exceeds 64 KiB. Select fewer lines or read a byte range."
            );
            last = number;
        }
        ensure!(
            last >= start || (block.bytes == 0 && start == 1),
            "The requested line does not exist."
        );
        ensure!(
            excerpt.end.is_none() || last == end,
            "The last requested line does not exist."
        );
        let text = String::from_utf8(bytes)
            .context("Invalid UTF-8. Use bytes for an exact byte range.")?;
        let next = if reader.fill_buf()?.is_empty() {
            None
        } else {
            Some(last + 1)
        };
        Ok(json!({"source":block.info(),"start":start,"end":last,"text":text,"next":next}))
    }

    /// For the authenticated UI only. Return an inert byte snapshot, never a
    /// filesystem path or a URL for an external image loader.
    pub fn image(&self, id: &str) -> Result<Option<Value>> {
        let block = self.block(id)?;
        if !block.binary {
            return Ok(None);
        }
        const MAX: u64 = 12 * 1024 * 1024;
        ensure!(block.bytes <= MAX, "Image exceeds the 12 MiB limit.");
        let mut bytes = Vec::new();
        block
            .open(self.root)?
            .take(MAX + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == block.bytes, "Image snapshot changed.");
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            bail!("This binary source is not a supported image.");
        };
        Ok(Some(
            json!({"source_id":id,"image_base64":STANDARD.encode(bytes),"mime_type":mime}),
        ))
    }

    /// Derive a preview after redaction, so a crop never exposes a partial
    /// credential that was only recognizable in the complete transcript.
    pub fn preview(&self, id: &str) -> Result<String> {
        let block = self.block(id)?;
        if block.binary {
            return Ok(format!(
                "Binary output ({} bytes). Read a byte range instead.",
                block.bytes
            ));
        }
        let mut file = block.open(self.root)?;
        let mut bytes = Vec::new();
        if block.bytes > 8192 {
            (&mut file).take(4096).read_to_end(&mut bytes)?;
            bytes.extend_from_slice(b"\n[... see archived output ...]\n");
            file.seek(SeekFrom::End(-4096))?;
        }
        file.take(8192).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub(super) fn read_bytes(&self, args: &Value) -> Result<Value> {
        let id = args["id"].as_str().context("Specify a source ID.")?;
        let block = self.block(id)?;
        let offset = args["offset"].as_u64().unwrap_or(0);
        let limit = args["limit"].as_u64().unwrap_or(16_384);
        ensure!(
            (1..=32_768).contains(&limit) && offset <= block.bytes,
            "Invalid byte range."
        );
        let mut file = block.open(self.root)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        let end = offset + bytes.len() as u64;
        Ok(
            json!({"source":block.info(),"offset":offset,"next":(end<block.bytes).then_some(end),
                  "base64":STANDARD.encode(&bytes)}),
        )
    }

    pub(super) fn search(&self, args: &Value) -> Result<Value> {
        let query = args["query"].as_str().context("Specify a literal query.")?;
        ensure!(
            !query.is_empty() && query.len() <= 4096 && !query.contains(['\n', '\r', '\0']),
            "Search for a single line of up to 4096 bytes."
        );
        let mut before = args["before"].as_i64();
        let mut unavailable = Vec::new();
        let mut hits = Vec::new();
        let mut scanned = 0;
        let mut bytes = 0u64;
        let mut next = loop {
            let (blocks, more) = self.page(&json!({"before":before}))?;
            let mut files = Vec::new();
            before = more;
            for block in &blocks {
                if block.binary {
                    continue;
                }
                if scanned > 0 && bytes.saturating_add(block.bytes) > 128 * 1024 * 1024 {
                    before = Some(block.seq.saturating_add(1));
                    break;
                }
                scanned += 1;
                bytes = bytes.saturating_add(block.bytes);
                if block.open(self.root).is_ok() {
                    files.push(&block.id);
                } else {
                    unavailable.push(block.id.clone());
                }
            }
            if !files.is_empty() {
                // Pass the pattern on stdin. Explicit, validated filenames prevent
                // ripgrep from walking unrelated projects or reading its config.
                let mut child = Command::new(ripgrep()?)
                    .env_clear()
                    .current_dir(directory(self.root, "evidence")?)
                    .args([
                        "--no-config",
                        "--fixed-strings",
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
                    .args(&files)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .context("Could not launch ripgrep.")?;
                let written = child.stdin.take().unwrap().write_all(query.as_bytes());
                let output = child.wait_with_output()?;
                written?;
                ensure!(
                    matches!(output.status.code(), Some(0 | 1)),
                    "Archive search did not finish."
                );
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    let mut parts = line.splitn(3, ':');
                    let id = parts.next().unwrap_or_default();
                    let number = parts
                        .next()
                        .context("Missing search line number.")?
                        .parse::<u64>()?;
                    let text = parts.next().context("Missing search preview.")?;
                    let source = blocks
                        .iter()
                        .find(|b| b.id == id)
                        .context("Unexpected search source.")?;
                    hits.push((
                        source.seq,
                        json!({"id":id,"line":number,"preview":text,"observed":source.observed}),
                    ));
                }
            }
            if before.is_none()
                || hits.len() >= 32
                || scanned >= 480
                || bytes >= 128 * 1024 * 1024
                || before != more
                || unavailable.len() >= 48
            {
                break before;
            }
        };
        hits.sort_by_key(|(seq, _)| std::cmp::Reverse(*seq));
        if hits.len() > 32 {
            // Continue at a block boundary to avoid losing matches in a file.
            let last = hits[31].0;
            hits.retain(|(seq, _)| *seq >= last);
            next = Some(last);
        }
        let matches: Vec<_> = hits.into_iter().map(|(_, v)| v).collect();
        Ok(
            json!({"matches":matches,"next":next,"unavailable":unavailable,"per_file_limit":8,"searched_blocks":scanned}),
        )
    }
}

fn ripgrep() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let bundled = executable.with_file_name("rg");
    if executable
        .parent()
        .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        && bundled.is_file()
    {
        return Ok(bundled);
    }
    let homebrew = PathBuf::from("/opt/homebrew/bin/rg");
    if homebrew.is_file() {
        return Ok(homebrew);
    }
    bail!("Archive search needs the bundled ripgrep executable.")
}

/// Settle interrupted writes and committed revocations. Run outside a transaction
/// while the service holds its single-writer lease. Safe to retry.
pub fn collect(db: &Connection, root: &Path) -> Result<()> {
    ensure!(
        db.is_autocommit(),
        "Commit revocations before collecting evidence."
    );
    let mut exists = db.prepare("SELECT EXISTS(SELECT 1 FROM memory_blocks WHERE id=?)")?;
    for entry in fs::read_dir(pending_dir(db, root)?)? {
        let entry = entry?;
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !entry.file_type()?.is_file()
            || entry.metadata()?.len() != 0
            || !Uuid::parse_str(&id).is_ok_and(|uuid| uuid.to_string() == id)
        {
            continue;
        }
        if !exists.query_row([&id], |row| row.get::<_, bool>(0))? {
            unlink(root, &id)?;
        }
        fs::remove_file(entry.path())?;
    }
    let ids = db
        .prepare("SELECT id FROM memory_unlink")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        unlink(root, &id)?;
        db.execute("DELETE FROM memory_unlink WHERE id=?", [id])?;
    }
    Ok(())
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
