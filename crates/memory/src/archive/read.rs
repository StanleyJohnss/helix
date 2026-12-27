//! Plan authorized reads and recheck access after the blocking work finishes.
use super::query::search;
use super::{
    Block, EXCERPT_BYTES, Excerpt, Input, Operation, Owner, PAGE, ReadRequest, Recall, auto_recall,
    object_path, preview, staging_name,
};
use crate::{FAMILY_BLOCK, Memory};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A snapshot of authorized metadata. No database connection, open file or
/// lock travels with it to the blocking worker.
pub struct ReadPlan {
    owner: Owner,
    request: ReadRequest,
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

/// Read results can only be unwrapped after checking for moves or deletions
/// that happened while the database was unlocked.
pub struct ReadResult {
    owner: Owner,
    digests: String,
    revision: Option<i64>,
    value: Value,
}

impl ReadResult {
    pub(crate) fn encoded_len(&self) -> Result<usize> {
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

impl Memory<'_> {
    pub(super) fn block(&self, id: &str) -> Result<Block> {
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

    pub(super) fn read_plan(&self, request: ReadRequest) -> ReadPlan {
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

    pub(crate) fn index(&self, args: &Value) -> Result<Value> {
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

    pub(crate) fn prepare_excerpts(&self, excerpts: &[Excerpt]) -> Vec<Result<ReadPlan>> {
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

    pub(crate) fn read_excerpt(&self, excerpt: &Excerpt) -> Result<Value> {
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
        let mime = crate::media::mime(&bytes)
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
