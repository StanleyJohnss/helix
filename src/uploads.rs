//! Capture files when the owner sends a message. While queued they are not
//! part of the model's history, even through memory search. Intake archives
//! exactly those bytes. Folder selections are live references, not uploads.
use crate::*;
use helix_memory::{
    FileSlot, Held, PreparedFile,
    media::{self, mime},
};
use rusqlite::OptionalExtension;
use std::os::unix::fs::OpenOptionsExt;

const FILE_LIMIT: u64 = 12 * 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;
// Budget the captured bytes, not the video duration. Only individual reads
// enter the model request.
const MEDIA_LIMIT: usize = 512 * 1024 * 1024;
const PREVIEW: usize = 16 * 1024;
/// Enough to recognize a file. See [`mime`] and [`helix_documents::kind`].
const HEAD: u64 = 64 * 1024;

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_uploads(
           run TEXT NOT NULL, source TEXT NOT NULL, position INTEGER NOT NULL,
           path TEXT NOT NULL, body BLOB, excerpt TEXT,
           PRIMARY KEY(run,source,position),
           FOREIGN KEY (run,source) REFERENCES inbox(run,source) ON DELETE CASCADE
         ) WITHOUT ROWID;",
    )?;
    let columns = [
        "excerpt TEXT",
        // The archive copy of a file that waits on disk instead of in `body`.
        "file TEXT",
        "size INTEGER",
        "digest TEXT",
        "binary INTEGER",
    ];
    for column in columns {
        let name = column.split(' ').next().unwrap_or_default();
        let current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('pending_uploads') WHERE name=?)",
            [name],
            |row| row.get(0),
        )?;
        if !current {
            db.execute_batch(&format!("ALTER TABLE pending_uploads ADD COLUMN {column}"))?;
        }
    }
    // However a waiting message goes away, its copy goes with it, unless the
    // chat's history has taken it over.
    db.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS pending_upload_release AFTER DELETE ON pending_uploads
         WHEN old.file IS NOT NULL
         BEGIN
           DELETE FROM memory_held WHERE id=old.file;
           INSERT OR IGNORE INTO memory_unlink(id) SELECT old.file
           WHERE NOT EXISTS(SELECT 1 FROM memory_blocks WHERE id=old.file);
         END;",
    )?;
    Ok(())
}

pub struct Upload {
    path: PathBuf,
    /// None for a selected folder.
    file: Option<Contents>,
    /// The start of a document's text, as the model gets it.
    excerpt: Option<String>,
}

struct Contents {
    /// What a request needs: the whole file, except for a video or a
    /// document that is already on disk, where its first bytes are enough.
    bytes: Vec<u8>,
    copy: Copy,
}

enum Copy {
    /// Nothing on disk yet: `bytes` is the whole file.
    Memory,
    /// Written before the lock. No run owns it yet.
    Prepared(Option<Box<PreparedFile>>),
    /// Saved with a message that waited for its run.
    Held(Held),
}

impl Contents {
    fn digest(&self) -> Option<String> {
        match &self.copy {
            Copy::Memory => Some(digest(&self.bytes)),
            Copy::Prepared(copy) => copy.as_ref().map(|copy| copy.digest().to_owned()),
            Copy::Held(held) => Some(held.digest.clone()),
        }
    }
}

/// An attachment read from disk that no chat has accepted yet.
pub struct Loaded {
    requested: PathBuf,
    /// Where each parent of the requested path led before it was read.
    folders: Vec<PathBuf>,
    /// The saved cwd and its resolved location when attaching to a live run.
    workspace: Option<(PathBuf, PathBuf)>,
    file: Upload,
}

impl Upload {
    pub fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("/")
    }
}

pub fn text(args: &Value) -> Result<&str> {
    let value = args["text"].as_str().unwrap_or_default();
    ensure!(
        !value.trim().is_empty()
            || ["files", "context"]
                .iter()
                .any(|key| { args[*key].as_array().is_some_and(|items| !items.is_empty()) }),
        "Enter a message or add an attachment."
    );
    ensure!(value.len() <= 256 * 1024, "Message exceeds 256 KiB");
    Ok(value)
}

/// Read the attachments of a command and write their archive copies. A large
/// file or a slow volume takes a while, so call this before the database is
/// locked. An error belongs to the command and is reported by [`capture`],
/// after its receipt was checked.
pub async fn prepare(app: &App, args: &Value) -> Result<Vec<Loaded>> {
    let files = args["files"].clone();
    let count = files.as_array().map_or(0, Vec::len);
    if count == 0 {
        return load(&files);
    }
    let (slots, workspace) = {
        let db = app.db.lock();
        let workspace = match args["run"].as_str() {
            Some(run) => find(&db, "SELECT cwd FROM runs WHERE id=?", [run])?.map(PathBuf::from),
            None => None,
        };
        // A longer list is refused below.
        let slots = (0..count.min(8))
            .map(|_| {
                FileSlot::unowned(&db, &app.root)
                    .map(|slot| slot.on_discard(crate::store::discard_copy))
            })
            .collect::<Result<Vec<_>>>()?;
        (slots, workspace)
    };
    let shutdown = app.shutdown.clone();
    tokio::task::spawn_blocking(move || {
        let mut loaded = read_all(&files, Some(slots), &|| shutdown.is_cancelled())?;
        if let Some(first) = loaded.first_mut()
            && let Some(cwd) = workspace
        {
            let resolved = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
            first.workspace = Some((cwd, resolved));
        }
        Ok(loaded)
    })
    .await?
}

/// Read attachments into memory. The service uses [`prepare`] for files.
pub fn load(files: &Value) -> Result<Vec<Loaded>> {
    read_all(files, None, &|| false)
}

fn read_all(
    files: &Value,
    mut slots: Option<Vec<FileSlot>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Loaded>> {
    if files.is_null() {
        return Ok(Vec::new());
    }
    let files = files
        .as_array()
        .context("Expected a list of attachments.")?;
    ensure!(files.len() <= 8, "Attach up to eight items");
    let mut total = 0;
    let mut captured = 0;
    let mut saved = Vec::with_capacity(files.len());
    for entry in files {
        let requested = Path::new(entry.as_str().context("Missing attachment")?);
        ensure!(
            requested.is_absolute(),
            "Choose an attachment with an absolute path"
        );
        let path = requested
            .canonicalize()
            .with_context(|| format!("Could not open {}", requested.display()))?;
        helix_worker::check_install_path(&path)?;
        ensure!(path.to_str().is_some(), "Unsupported filename");
        // Resolve each parent, because the given spelling may itself use links.
        let folders = requested
            .ancestors()
            .filter_map(|p| p.canonicalize().ok())
            .collect();
        let mut text = None;
        let file = if path.is_dir() {
            None
        } else {
            let limit = (MEDIA_LIMIT - captured) as u64;
            let slot = slots.as_mut().and_then(Vec::pop);
            // With a slot, the file goes to disk and only its start is read.
            let (mut head, mut copy, size) = match slot {
                Some(slot) => {
                    let copy = copy(slot, &path, limit, cancelled)?;
                    let size = copy.size() as usize;
                    (copy.read(HEAD)?, Some(copy), size)
                }
                None => {
                    let bytes = commands::read_local(&path, limit).context(TOO_LARGE)?;
                    let size = bytes.len();
                    (bytes, None, size)
                }
            };
            captured += size;
            let kind = mime(&head);
            // Only the start of a document's text enters the request.
            let document = document(&path, &head);
            let video = document.is_none() && kind.is_some_and(|m| m.starts_with("video/"));
            if let Some(audio) = kind.filter(|m| m.starts_with("audio/")) {
                media::check_audio(audio, size)?;
            } else if document.is_none() && !video {
                total += size;
                ensure!(
                    size as u64 <= FILE_LIMIT && total <= TOTAL_LIMIT,
                    "Text and images must be at most 12 MiB each and 16 MiB together."
                );
            }
            // A mesh has no text to quote.
            let mesh = helix_documents::kind(&path, &head) == helix_documents::Kind::Mesh;
            if !video
                && !mesh
                && let Some(copy) = &copy
            {
                head = copy.read(u64::MAX)?;
            }
            if document.is_some() {
                text = Some(excerpt(&path, &head));
                if copy.is_some() {
                    head.truncate(HEAD as usize);
                    head.shrink_to_fit();
                }
            } else if !video && !kind.is_some_and(|m| m.starts_with("audio/")) {
                ensure!(
                    kind.is_some() || std::str::from_utf8(&head).is_ok(),
                    "Attach text, an image, PDF, Word, Excel, PowerPoint, 3D model, WAV, MP3, M4A, Ogg, WebM audio, MP4, MOV, M4V or a folder."
                );
            }
            // Never searched as text.
            if let Some(copy) = &mut copy
                && (kind.is_some() || document.is_some())
            {
                copy.mark_binary();
            }
            let copy = match copy {
                Some(copy) => Copy::Prepared(Some(Box::new(copy))),
                None => Copy::Memory,
            };
            Some(Contents { bytes: head, copy })
        };
        saved.push(Loaded {
            requested: requested.to_owned(),
            workspace: None,
            folders,
            file: Upload {
                path,
                file,
                excerpt: text,
            },
        });
    }
    Ok(saved)
}

const TOO_LARGE: &str = "Choose regular files totaling at most 512 MiB.";

/// The streaming form of [`commands::read_local`].
fn copy(
    slot: FileSlot,
    path: &Path,
    limit: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<PreparedFile> {
    let source = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY)
        .open(path)?;
    let meta = source.metadata()?;
    ensure!(meta.is_file() && meta.len() <= limit, TOO_LARGE);
    let copy = slot.stream(std::io::Read::take(source, limit + 1), cancelled)?;
    ensure!(
        copy.size() <= limit,
        "File grew beyond the attachment size limit"
    );
    Ok(copy)
}

/// Accept attachments for a chat that works in `cwd`.
pub fn capture(root: &Path, cwd: &Path, files: Result<Vec<Loaded>>) -> Result<Vec<Upload>> {
    let files = files?;
    // Service storage and a new run's workspace are already canonical at
    // admission. Revalidate a live run's saved path before using its snapshot.
    let workspace = match files.first().and_then(|item| item.workspace.as_ref()) {
        Some((saved, resolved)) => {
            ensure!(
                saved == cwd,
                "The task folder changed. Attach the file again."
            );
            resolved.as_path()
        }
        None => cwd,
    };
    let shared = [workspace, root];
    for item in &files {
        let path = &item.file.path;
        ensure!(
            item.folders.iter().all(|folder| shared
                .iter()
                .all(|area| !folder.starts_with(area) || path.starts_with(area))),
            "{} is a link to a file outside its folder. Attach the original file.",
            item.requested.display()
        );
        let restored = path.starts_with(root.join("draft-attachments"));
        let paste = path
            .strip_prefix(root.join(if restored {
                "draft-attachments"
            } else {
                "draft-images"
            }))
            .ok()
            .is_some_and(|p| {
                p.components().count() == 2
                    && (restored || p.file_name().is_some_and(|name| name == "Pasted image.png"))
                    && p.iter()
                        .next()
                        .and_then(|v| v.to_str())
                        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            });
        ensure!(
            !path.starts_with(root) || path.starts_with(cwd) || paste,
            "This attachment is private to the service"
        );
    }
    Ok(files.into_iter().map(|item| item.file).collect())
}

/// Empty if the document cannot be read. The tool then reports why.
fn excerpt(path: &Path, bytes: &[u8]) -> String {
    let Ok(start) = helix_documents::read(path, bytes, None, PREVIEW) else {
        return String::new();
    };
    let label = if start.next.is_some() {
        " It starts with:\n"
    } else {
        " Its text:\n"
    };
    format!("{label}{}", start.text)
}

/// Files that the document tool reads and changes where they are.
fn document(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    use helix_documents::Kind;
    Some(match helix_documents::kind(path, bytes) {
        Kind::Pdf => "PDF",
        Kind::Docx => "Word document",
        Kind::Xlsx => "Excel workbook",
        Kind::Pptx => "PowerPoint presentation",
        Kind::Model => "parametric 3D model",
        Kind::Mesh => "3D file",
        _ => return None,
    })
}

/// Names and places of attachments for the timeline.
pub fn listed(files: &[Upload]) -> (Vec<&str>, Vec<&Path>) {
    (
        files.iter().map(Upload::name).collect(),
        files.iter().map(|file| file.path.as_path()).collect(),
    )
}

/// Timeline image numbers must follow the captured content even if a file
/// has a misleading name or no longer exists when the chat is opened.
pub fn screens(files: &[Upload]) -> Vec<usize> {
    files
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let bytes = &item.file.as_ref()?.bytes;
            (media::label(mime(bytes)?) == "Image" && document(&item.path, bytes).is_none())
                .then_some(index)
        })
        .collect()
}

/// The model sees these contents, so its first edit counts places from them.
pub fn seen(app: &Service, thread: &str, files: &[Upload]) {
    for file in files {
        if let Some(contents) = &file.file
            && document(&file.path, &contents.bytes).is_some()
            && let Some(digest) = contents.digest()
        {
            app.documents.saw(thread, &file.path, &digest);
        }
    }
}

fn preview(content: &str, id: &str) -> String {
    if content.len() <= PREVIEW {
        return content.to_owned();
    }
    let begin = content.floor_char_boundary(PREVIEW / 2);
    let end = content.ceil_char_boundary(content.len() - PREVIEW / 2);
    format!(
        "[Preview of {} bytes. Full source_id={id}. Use memory read, search or bytes with this ID.]\n{}\n[… {} bytes omitted …]\n{}",
        content.len(),
        &content[..begin],
        end - begin,
        &content[end..]
    )
}

pub fn record(
    r: &Run,
    db: &Connection,
    root: &Path,
    key: &str,
    text: &str,
    files: &mut [Upload],
    selected: &[Value],
) -> Result<String> {
    let memory = r.history(db, root);
    let item = user_item(text, files, selected, Some((&memory, key)))?;
    memory.user_item(key, &item)
}

/// A steer uses the same captured source IDs and wire content as replay.
/// Only the transaction that includes it can transfer ownership to memory.
fn user_item(
    text: &str,
    files: &mut [Upload],
    selected: &[Value],
    archive: Option<(&helix_memory::Memory<'_>, &str)>,
) -> Result<Value> {
    if files.is_empty() && selected.is_empty() {
        return Ok(json!({"role":"user","content":text}));
    }
    let mut parts = Vec::new();
    if !text.trim().is_empty() {
        parts.push(json!({"type":"input_text","text":text}));
    } else if !files.is_empty() {
        parts.push(json!({"type":"input_text","text":"Attachments"}));
    }
    let mut screen = 0;
    // Keep upload labels next to their bodies. Replay uses the source ID to
    // compact and restore an individual body without losing user instructions.
    for (index, item) in files.iter_mut().enumerate() {
        // Taken apart so that the name stays readable while the copy moves.
        let name = item.name().to_owned();
        let Some(Contents { bytes, copy }) = &mut item.file else {
            continue;
        };
        let media = mime(bytes);
        let document = document(&item.path, bytes);
        let source = if let Some((memory, key)) = archive {
            let place = format!("upload:{key}:{index}");
            // A digest taken after the copy moves would be lost to `seen`.
            let binary = media.is_some() || document.is_some();
            match copy {
                Copy::Memory => memory.archive_bytes(&place, bytes, &name, binary)?,
                Copy::Prepared(prepared) => {
                    let prepared = prepared
                        .take()
                        .context("This attachment was already sent.")?;
                    let digest = prepared.digest().to_owned();
                    let size = prepared.size();
                    let id = prepared.finish(memory, &place, &name, false)?;
                    *copy = Copy::Held(Held {
                        id: id.clone(),
                        size,
                        digest,
                        binary,
                    });
                    id
                }
                Copy::Held(held) => memory.adopt(held, &place, &name)?,
            }
        } else {
            let Copy::Held(held) = copy else {
                bail!("Attachment is not ready for steering")
            };
            held.id.clone()
        };
        if let Some(kind) = document {
            let mut text = format!(
                "Attachment {name}: a {kind} at {} (copy as sent: source {source}). {} it with the document tool.",
                item.path.display(),
                if kind == "3D file" {
                    "Check, see or export"
                } else {
                    "Read, search or edit"
                }
            );
            match &item.excerpt {
                Some(start) => text.push_str(start),
                // Queued by a version that did not save it, with its bytes.
                None => text.push_str(&excerpt(&item.path, bytes)),
            }
            parts.push(json!({"type":"input_text","text":text}));
        } else if let Some(mime) = media {
            let kind = media::label(mime);
            let mut label = format!("{kind} {name}, source {source}");
            if kind == "Image" {
                screen += 1;
                label = format!("[Screen {screen}] {label}");
            }
            parts.push(json!({"type":"input_text","text":label}));
            parts.push(media::part(mime, bytes, &source)?);
        } else {
            let content = preview(std::str::from_utf8(bytes)?, &source);
            parts.push(json!({"type":"input_text","text":format!("Attachment {name} (source {source}):\n{content}")}));
        }
    }
    for item in files.iter().filter(|item| item.file.is_none()) {
        parts.push(json!({"type":"input_text","text":format!("Selected folder on this Mac: {}",item.path.display())}));
    }
    // Selections follow the attachments, whose bodies replay finds by position.
    if !selected.is_empty() {
        parts.push(json!({"type":"input_text","text":documents::context::render(selected)}));
    }
    let mut item = json!({"role":"user"});
    item["content"] = Value::Array(parts);
    Ok(item)
}

pub fn stage(db: &Connection, run: &str, source: &str, files: &mut [Upload]) -> Result<()> {
    for (index, file) in files.iter_mut().enumerate() {
        let mut body = None;
        let mut held = None;
        match &mut file.file {
            Some(Contents {
                copy: Copy::Prepared(prepared),
                ..
            }) => {
                let prepared = prepared
                    .take()
                    .context("This attachment was already sent.")?;
                held = Some(prepared.hold(db)?);
            }
            Some(Contents {
                bytes,
                copy: Copy::Memory,
            }) => body = Some(&*bytes),
            Some(_) => bail!("This attachment already waits for a task."),
            None => {}
        }
        db.execute(
            "INSERT INTO pending_uploads(run,source,position,path,body,excerpt,file,size,digest,binary)
             VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                run,
                source,
                index,
                file.path.to_str(),
                body,
                file.excerpt,
                held.as_ref().map(|held| &held.id),
                held.as_ref().map(|held| held.size),
                held.as_ref().map(|held| &held.digest),
                held.as_ref().map(|held| held.binary),
            ],
        )?;
    }
    Ok(())
}

/// Old versions queued attachment bodies in SQLite. Convert one at a time
/// when the run resumes, without touching the original path or consuming the message.
pub async fn prepare_legacy(app: &App, run: &str, cancel: &CancellationToken) -> Result<()> {
    while !cancel.is_cancelled() {
        let pending = app
            .db
            .lock()
            .prepare_cached(
                "SELECT source,position,path,body,excerpt IS NULL FROM pending_uploads
             WHERE run=? AND file IS NULL AND body IS NOT NULL LIMIT 1",
            )?
            .query_row([run], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .optional()?;
        let Some((source, position, path, bytes, needs_excerpt)) = pending else {
            break;
        };
        let slot =
            FileSlot::unowned(&app.db.lock(), &app.root)?.on_discard(crate::store::discard_copy);
        let (prepared, preview) = tokio::task::spawn_blocking(move || -> Result<_> {
            let path = Path::new(&path);
            let doc = document(path, &bytes).is_some();
            // Intake reads only the header of held documents.
            let preview = (doc && needs_excerpt).then(|| excerpt(path, &bytes));
            Ok((slot.bytes(&bytes, mime(&bytes).is_some() || doc)?, preview))
        })
        .await??;
        app.transaction(|db| {
            // A withdrawal may have deleted this immutable inbox item.
            if cancel.is_cancelled() || !db.prepare(
                "SELECT 1 FROM pending_uploads WHERE run=? AND source=? AND position=? AND file IS NULL"
            )?.exists(params![run, source, position])? {
                return Ok(());
            }
            let held = prepared.hold(db)?;
            db.execute(
                "UPDATE pending_uploads SET file=?,size=?,digest=?,binary=?,body=NULL,excerpt=coalesce(excerpt,?)
                 WHERE run=? AND source=? AND position=?",
                params![held.id, held.size, held.digest, held.binary, preview, run, source, position],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Files are immutable under a held archive ID. Keep failed reads by ID as
/// well, so withdrawing a message while reading it cannot fail the next turn.
#[derive(Default)]
pub struct Intake {
    loaded: HashMap<String, Result<Vec<u8>>>,
    missing: Vec<(PathBuf, Held)>,
}

fn held(row: &rusqlite::Row, id: String) -> Result<Held> {
    Ok(Held {
        id,
        size: row.get("size")?,
        digest: row.get("digest")?,
        binary: row.get("binary")?,
    })
}

impl Intake {
    /// Call only when the current inbox has a steer or follow-up. The
    /// (run,source,position) primary key bounds this scan to one run.
    pub fn ready(&mut self, db: &Connection, run: &str) -> Result<bool> {
        self.ready_for(db, run, None)
    }

    pub fn ready_for(&mut self, db: &Connection, run: &str, source: Option<&str>) -> Result<bool> {
        let mut statement = db.prepare_cached(
            "SELECT path,file,size,digest,binary FROM pending_uploads p
             WHERE run=?1 AND file IS NOT NULL AND (?2 IS NULL OR source=?2)
             AND NOT EXISTS(SELECT 1 FROM inbox WHERE run=?1 AND source=p.source
               AND kind='followup' AND json_extract(payload,'$.delivery')='after_turn')",
        )?;
        let mut rows = statement.query(params![run, source])?;
        // A follow-up can be replaced repeatedly during preparation. Carry
        // over only the files still referenced by the current inbox.
        let mut prior = std::mem::take(&mut self.loaded);
        while let Some(row) = rows.next()? {
            let id: String = row.get("file")?;
            if let Some(bytes) = prior.remove(&id) {
                self.loaded.insert(id, bytes);
            } else {
                self.missing
                    .push((PathBuf::from(row.get::<_, String>("path")?), held(row, id)?));
            }
        }
        Ok(self.missing.is_empty())
    }

    pub fn read(mut self, root: &Path, cancel: &CancellationToken) -> Result<Self> {
        for (path, file) in self.missing.drain(..) {
            ensure!(!cancel.is_cancelled(), "Cancelled");
            let result = file.read(root, HEAD).and_then(|head| {
                if file.size <= HEAD
                    || mime(&head).is_some_and(|m| m.starts_with("video/"))
                    || document(&path, &head).is_some()
                {
                    Ok(head)
                } else {
                    file.read(root, u64::MAX)
                }
            });
            self.loaded.insert(file.id, result);
        }
        Ok(self)
    }
}

/// Attach only what the current transaction still selects. The bytes read
/// for withdrawn messages never enter history.
fn staged(intake: &mut Intake, row: &rusqlite::Row) -> Result<Upload> {
    let path = PathBuf::from(row.get::<_, String>("path")?);
    let file = match row.get::<_, Option<String>>("file")? {
        Some(id) => {
            let bytes = intake
                .loaded
                .remove(&id)
                .context("Missing queued attachment")??;
            Some(Contents {
                bytes,
                copy: Copy::Held(held(row, id)?),
            })
        }
        None => row
            .get::<_, Option<Vec<u8>>>("body")?
            .map(|bytes| Contents {
                bytes,
                copy: Copy::Memory,
            }),
    };
    Ok(Upload {
        path,
        file,
        excerpt: row.get("excerpt")?,
    })
}

fn queued_files(
    intake: &mut Intake,
    db: &Connection,
    run: &str,
    source: &str,
) -> Result<Vec<Upload>> {
    let mut statement = db.prepare_cached(
        "SELECT * FROM pending_uploads WHERE run=? AND source=? ORDER BY position",
    )?;
    let mut rows = statement.query(params![run, source])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        files.push(staged(intake, row)?);
    }
    Ok(files)
}

pub fn for_steer(
    intake: &mut Intake,
    db: &Connection,
    run: &str,
    source: &str,
    message: &Value,
) -> Result<Value> {
    let mut files = queued_files(intake, db, run, source)?;
    let selected = message["context"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let item = user_item(s(&message["text"]), &mut files, selected, None)?;
    // Keep the already verified bytes for the eventual atomic intake.
    for file in files {
        if let Some(Contents {
            bytes,
            copy: Copy::Held(held),
        }) = file.file
        {
            intake.loaded.insert(held.id, Ok(bytes));
        }
    }
    Ok(item)
}

/// A file path can point at different bytes by the time a message is
/// withdrawn. Keep unchanged originals in place, and return a private draft
/// copy when necessary. Only publish the copy after the receipt commits.
#[derive(Default)]
pub struct DraftFiles(Vec<(usize, PathBuf, tempfile::TempDir)>);

impl DraftFiles {
    pub async fn prepare(app: &App, args: &Value) -> Result<Self> {
        let run = required(args, "run")?;
        let source = format!("followup:{}", required(args, "id")?);
        let files = {
            let db = app.db.lock();
            let mut stmt = db.prepare_cached(
                "SELECT position,path,file,size,digest,binary FROM pending_uploads
                 WHERE run=? AND source=? AND file IS NOT NULL",
            )?;
            let mut rows = stmt.query(params![run, source])?;
            let mut files = vec![];
            while let Some(row) = rows.next()? {
                files.push((
                    row.get::<_, usize>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                    held(row, row.get(2)?)?,
                ));
            }
            files
        };
        if files.is_empty() {
            return Ok(Self::default());
        }
        let root = app.root.clone();
        tokio::task::spawn_blocking(move || {
            let mut copies = Self::default();
            for (position, path, held) in files {
                if matches_original(&path, &held).unwrap_or(false) {
                    continue;
                }
                let drafts = root.join("draft-attachments");
                std::fs::create_dir_all(&drafts)?;
                let dir = tempfile::Builder::new()
                    .prefix(&uuid())
                    .rand_bytes(0)
                    .tempdir_in(&drafts)?;
                let restored = dir
                    .path()
                    .join(path.file_name().context("Missing attachment name")?);
                let mut file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&restored)?;
                held.copy_to(&root, &mut file)?;
                copies.0.push((position, restored, dir));
            }
            Ok(copies)
        })
        .await?
    }

    pub fn publish(self, reply: &mut Value) {
        // A replayed receipt only contains the ID.
        if let Some(files) = reply.get_mut("files").and_then(Value::as_array_mut) {
            for (position, path, dir) in self.0 {
                if let Some(file) = files.get_mut(position) {
                    *file = json!(path);
                    let _ = dir.keep();
                }
            }
        }
    }
}

fn matches_original(path: &Path, held: &Held) -> Result<bool> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != held.size {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut std::io::Read::take(file, held.size + 1), &mut hash)?;
    Ok(format!("{:x}", hash.finalize()) == held.digest)
}

pub fn discard(db: &Connection, run: &str, source: &str) -> Result<()> {
    db.execute(
        "DELETE FROM pending_uploads WHERE run=? AND source=?",
        [run, source],
    )?;
    Ok(())
}

pub fn include(
    intake: &mut Intake,
    app: &Service,
    db: &Connection,
    r: &Run,
    source: &str,
    text: &str,
    selected: &[Value],
) -> Result<(String, Vec<usize>)> {
    let mut files = queued_files(intake, db, &r.id, source)?;
    let key = format!("signal:{source}");
    let id = record(r, db, &app.root, &key, text, &mut files, selected)?;
    seen(app, &r.thread, &files);
    discard(db, &r.id, source)?;
    Ok((id, screens(&files)))
}

#[cfg(test)]
#[tokio::test]
async fn legacy_attachment_survives_restart_before_intake() -> Result<()> {
    let (tmp, app, r) = crate::tests::setup().await?;
    let bytes = b"Original contents";
    app.transaction(|db| {
        notify(db, &r.id, "queued", "steer", &json!({"text":"Check this"}))?;
        db.execute(
            "INSERT INTO pending_uploads(run,source,position,path,body) VALUES(?,'queued',0,'report.txt',?)",
            params![r.id, bytes.as_slice()],
        )?;
        Ok(())
    })?;
    prepare_legacy(&app, &r.id, &CancellationToken::new()).await?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    let mut intake = Intake::default();
    assert!(!intake.ready(&app.db.lock(), &r.id)?);
    let mut intake = intake.read(&app.root, &CancellationToken::new())?;
    app.transaction(|db| {
        ensure!(
            db.prepare("SELECT 1 FROM pending_uploads WHERE body IS NULL AND file IS NOT NULL")?
                .exists([])?
        );
        include(&mut intake, &app, db, &r, "queued", "Check this", &[])?;
        let saved = find(
            db,
            "SELECT digest FROM memory_blocks WHERE event_key='upload:signal:queued:0'",
            [],
        )?;
        assert_eq!(saved, Some(digest(bytes)));
        Ok(())
    })
}

#[cfg(test)]
#[tokio::test]
async fn attachments_are_read_and_parsed_before_the_database_is_locked() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let path = r.cwd.join("report.docx");
    let words = json!("Quarterly numbers");
    let body = helix_documents::create(&path, &words, &|_| bail!("No images"))?;
    std::fs::write(&path, &body)?;
    let args = json!({"files":[path]});
    let loaded = prepare(&app, &args).await;
    // Nothing after this point goes back to the disk or parses the document.
    std::fs::remove_file(&path)?;
    app.transaction(|db| {
        let mut files = capture(&app.root, &r.cwd, loaded)?;
        notify(db, &r.id, "one", "steer", &json!({"text":"Check this"}))?;
        stage(db, &r.id, "one", &mut files)?;
        let start = "UPDATE pending_uploads SET excerpt=replace(excerpt,'Quarterly','Saved')";
        assert_eq!(db.execute(start, [])?, 1);
        Ok(())
    })?;
    let mut intake = Intake::default();
    assert!(!intake.ready(&app.db.lock(), &r.id)?);
    let mut intake = intake.read(&app.root, &CancellationToken::new())?;
    app.transaction(|db| {
        let (kept, _) = include(&mut intake, &app, db, &r, "one", "Check this", &[])?;
        let request = inference::request(&r, db, &app)?.to_string();
        assert!(!kept.is_empty() && request.contains("Its text:\\n[p=1] Saved numbers"));
        Ok(())
    })?;
    // A new run takes over the copy written before it existed. A command that
    // fails leaves nothing behind.
    let evidence = || fs_count(&app.root.join("evidence"));
    std::fs::write(&path, &body)?;
    let before = evidence()?;
    drop(prepare(&app, &args).await?);
    // A rejected command waits for its sweep, not the scheduling of Drop.
    store::sweep_archive(&app).await?;
    assert_eq!(evidence()?, before);
    let loaded = prepare(&app, &args).await;
    app.transaction(|db| {
        let mut files = capture(&app.root, &r.cwd, loaded)?;
        record(&r, db, &app.root, "two", "Again", &mut files, &[])?;
        let digest = one(
            db,
            "SELECT json_quote(digest) FROM memory_blocks WHERE event_key='upload:two:0'",
            [],
        )?;
        assert_eq!(digest, super::digest(&body));
        Ok(())
    })?;
    assert!(evidence()? > before);
    std::fs::remove_file(&path)?;
    // The command reports a file that cannot be read.
    let missing = capture(&app.root, &r.cwd, prepare(&app, &args).await);
    assert!(missing.is_err_and(|e| e.to_string().contains("Could not open")));
    Ok(())
}

#[cfg(test)]
fn fs_count(dir: &Path) -> Result<usize> {
    Ok(std::fs::read_dir(dir)?.count())
}
