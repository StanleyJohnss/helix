//! Prepare evidence, then register its contents and owner with the history transaction.
use super::{
    FileSlot, Owner, PREVIEW_HALF, PreparedExchange, PreparedFile, Staged, Writing, diagnostics,
    object_path, preview, private_file, searchable, snapshot_file, staging_name,
};
use crate::Memory;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use tempfile::TempPath;
use uuid::Uuid;

struct Blob<'a> {
    kind: &'a str,
    label: &'a str,
    shared: bool,
    items: Option<String>,
}

pub(super) struct Writer<'a> {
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
    pub(crate) fn record(&self, key: &str, kind: &str, items: &[&Value]) -> Result<String> {
        self.record_prepared(key, kind, items, None)
    }

    pub(crate) fn record_prepared(
        &self,
        key: &str,
        kind: &str,
        items: &[&Value],
        prepared: Option<PreparedFile>,
    ) -> Result<String> {
        let (encoded, size, images) = self.encode_images(items)?;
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
            crate::replay::exchange_view(self.db, &id, items, size)?;
        } else if kind == "user" && !images.is_empty() {
            crate::replay::register_items(
                self.db,
                &id,
                kind,
                items.iter().copied().cloned().collect(),
                size,
            )?;
        } else {
            crate::replay::register(self.db, &id)?;
        }
        self.index_images(&id, images)?;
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
            // An interrupted older build may already have committed inline
            // images under this key. Compare both representations as stored.
            let same = items == blob.items
                || if let (Some(raw), Some(expected)) = (&items, &blob.items) {
                    let legacy: Vec<Value> = serde_json::from_str(raw)?;
                    self.encode_images(&legacy.iter().collect::<Vec<_>>())?.0 == *expected
                } else {
                    false
                };
            ensure!(
                kind == blob.kind && shared == blob.shared && same,
                "This source key is already in use."
            );
            return Ok(Some(id));
        }

        Ok(None)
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
        let observation = meter.map(crate::meter_item);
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

    pub(super) fn write(
        self,
        write: impl FnOnce(&mut Writer<'_>) -> Result<()>,
    ) -> Result<PreparedFile> {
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
