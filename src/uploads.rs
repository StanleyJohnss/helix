//! Capture files when the owner sends a message. While queued they are not
//! part of the model's history, even through memory search. Intake archives
//! exactly those bytes. Folder selections are live references, not uploads.
use crate::*;
use helix_memory::{
    FileSlot, PreparedFile,
    media::{self, mime},
};

const FILE_LIMIT: u64 = 12 * 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;
// Queued video snapshots are SQLite blobs. Budget the captured bytes, not
// the video duration. Only individual reads enter the model request.
const MEDIA_LIMIT: usize = 512 * 1024 * 1024;
const PREVIEW: usize = 16 * 1024;

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_uploads(
           run TEXT NOT NULL, source TEXT NOT NULL, position INTEGER NOT NULL,
           path TEXT NOT NULL, body BLOB, excerpt TEXT,
           PRIMARY KEY(run,source,position),
           FOREIGN KEY (run,source) REFERENCES inbox(run,source) ON DELETE CASCADE
         ) WITHOUT ROWID;",
    )?;
    let current: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('pending_uploads') WHERE name='excerpt')",
        [],
        |row| row.get(0),
    )?;
    if !current {
        db.execute_batch("ALTER TABLE pending_uploads ADD COLUMN excerpt TEXT")?;
    }
    Ok(())
}

pub struct Upload {
    path: PathBuf,
    body: Option<Vec<u8>>,
    /// The start of a document's text, as the model gets it.
    excerpt: Option<String>,
    /// The archive copy, if it was written before a run could own it.
    archived: Option<PreparedFile>,
}

/// An attachment read from disk that no chat has accepted yet.
pub struct Loaded {
    requested: PathBuf,
    /// Where each parent of the requested path led before it was read.
    folders: Vec<PathBuf>,
    file: Upload,
}

impl Upload {
    pub fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("/")
    }

    /// Never searched as text.
    fn binary(&self, bytes: &[u8]) -> bool {
        mime(bytes).is_some() || document(&self.path, bytes).is_some()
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

/// Read the attachments of a command, and with `archive` also write their
/// archive copies. A large file or a slow volume takes a while, so call this
/// before the database is locked. An error belongs to the command and is
/// reported by [`capture`], after its receipt was checked.
pub async fn prepare(app: &App, args: &Value, archive: bool) -> Result<Vec<Loaded>> {
    let files = args["files"].clone();
    if files.as_array().is_none_or(Vec::is_empty) {
        return load(&files);
    }
    let mut files = tokio::task::spawn_blocking(move || load(&files)).await??;
    if !archive {
        return Ok(files);
    }
    let mut slots = {
        let db = app.db.lock();
        files
            .iter()
            .map(|item| {
                let body = item.file.body.as_ref();
                body.map(|_| FileSlot::unowned(&db, &app.root)).transpose()
            })
            .collect::<Result<Vec<_>>>()?
    };
    tokio::task::spawn_blocking(move || {
        for (Loaded { file, .. }, slot) in files.iter_mut().zip(&mut slots) {
            if let Some((bytes, slot)) = file.body.as_ref().zip(slot.take()) {
                file.archived = Some(slot.bytes(bytes, file.binary(bytes))?);
            }
        }
        Ok(files)
    })
    .await?
}

pub fn load(files: &Value) -> Result<Vec<Loaded>> {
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
        let body = if path.is_dir() {
            None
        } else {
            let bytes = commands::read_local(&path, (MEDIA_LIMIT - captured) as u64)
                .context("Choose regular files totaling at most 512 MiB.")?;
            captured += bytes.len();
            let kind = mime(&bytes);
            // Only the start of a document's text enters the request.
            let document = document(&path, &bytes).is_some();
            if let Some(audio) = kind.filter(|m| m.starts_with("audio/")) {
                media::check_audio(audio, bytes.len())?;
            } else if !document && !kind.is_some_and(|m| m.starts_with("video/")) {
                total += bytes.len();
                ensure!(
                    bytes.len() as u64 <= FILE_LIMIT && total <= TOTAL_LIMIT,
                    "Text and images must be at most 12 MiB each and 16 MiB together."
                );
                ensure!(
                    kind.is_some() || std::str::from_utf8(&bytes).is_ok(),
                    "Attach text, an image, PDF, Word, Excel, PowerPoint, WAV, MP3, M4A, Ogg, WebM audio, MP4, MOV, M4V or a folder."
                );
            }
            if document {
                text = Some(excerpt(&path, &bytes));
            }
            Some(bytes)
        };
        saved.push(Loaded {
            requested: requested.to_owned(),
            folders,
            file: Upload {
                path,
                body,
                excerpt: text,
                archived: None,
            },
        });
    }
    Ok(saved)
}

/// Accept attachments for a chat that works in `cwd`.
pub fn capture(root: &Path, cwd: &Path, files: Result<Vec<Loaded>>) -> Result<Vec<Upload>> {
    let files = files?;
    // Jobs can write in these folders, so a link there is not the owner's.
    let shared = [cwd, root].map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()));
    for item in &files {
        let path = &item.file.path;
        ensure!(
            item.folders.iter().all(|folder| shared
                .iter()
                .all(|area| !folder.starts_with(area) || path.starts_with(area))),
            "{} is a link to a file outside its folder. Attach the original file.",
            item.requested.display()
        );
        let paste = path
            .strip_prefix(root.join("draft-images"))
            .ok()
            .is_some_and(|p| {
                p.components().count() == 2
                    && p.file_name().is_some_and(|name| name == "Pasted image.png")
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

/// The model sees these contents, so its first edit counts places from them.
pub fn seen(app: &Service, thread: &str, files: &[Upload]) {
    for file in files {
        if let Some(bytes) = &file.body
            && document(&file.path, bytes).is_some()
        {
            app.documents.saw(thread, &file.path, &digest(bytes));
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
    if files.is_empty() && selected.is_empty() {
        return memory.user(key, text);
    }
    let mut parts = Vec::new();
    if !text.trim().is_empty() {
        parts.push(json!({"type":"input_text","text":text}));
    } else if !files.is_empty() {
        parts.push(json!({"type":"input_text","text":"Attachments"}));
    }
    // Keep upload labels next to their bodies. Replay uses the source ID to
    // compact and restore an individual body without losing user instructions.
    for (index, item) in files.iter_mut().enumerate() {
        let archived = item.archived.take();
        let Some(bytes) = &item.body else { continue };
        let name = item.name();
        let media = mime(bytes);
        let document = document(&item.path, bytes);
        let place = format!("upload:{key}:{index}");
        let source = match archived {
            Some(copy) => copy.finish(&memory, &place, name, false)?,
            None => memory.archive_bytes(&place, bytes, name, item.binary(bytes))?,
        };
        if let Some(kind) = document {
            let mut text = format!(
                "Attachment {name}: a {kind} at {} (copy as sent: source {source}). Read, search or edit it with the document tool.",
                item.path.display()
            );
            match &item.excerpt {
                Some(start) => text.push_str(start),
                // Queued by a version that did not save it.
                None => text.push_str(&excerpt(&item.path, bytes)),
            }
            parts.push(json!({"type":"input_text","text":text}));
        } else if let Some(mime) = media {
            let kind = media::label(mime);
            parts.push(
                json!({"type":"input_text","text":format!("{kind} {name}, source {source}")}),
            );
            parts.push(media::part(mime, bytes, &source)?);
        } else {
            let content = preview(std::str::from_utf8(bytes)?, &source);
            parts.push(json!({"type":"input_text","text":format!("Attachment {name} (source {source}):\n{content}")}));
        }
    }
    for item in files.iter().filter(|item| item.body.is_none()) {
        parts.push(json!({"type":"input_text","text":format!("Selected folder on this Mac: {}",item.path.display())}));
    }
    // Selections follow the attachments, whose bodies replay finds by position.
    if !selected.is_empty() {
        parts.push(json!({"type":"input_text","text":documents::context::render(selected)}));
    }
    let mut item = json!({"role":"user"});
    item["content"] = Value::Array(parts);
    memory.user_item(key, &item)
}

pub fn stage(db: &Connection, run: &str, source: &str, files: &[Upload]) -> Result<()> {
    for (index, file) in files.iter().enumerate() {
        db.execute(
            "INSERT INTO pending_uploads(run,source,position,path,body,excerpt) VALUES(?,?,?,?,?,?)",
            params![run, source, index, file.path.to_str(), file.body, file.excerpt],
        )?;
    }
    Ok(())
}

pub fn discard(db: &Connection, run: &str, source: &str) -> Result<()> {
    db.execute(
        "DELETE FROM pending_uploads WHERE run=? AND source=?",
        [run, source],
    )?;
    Ok(())
}

pub fn include(
    app: &Service,
    db: &Connection,
    r: &Run,
    source: &str,
    text: &str,
    selected: &[Value],
) -> Result<String> {
    let mut statement = db.prepare_cached(
        "SELECT path,body,excerpt FROM pending_uploads WHERE run=? AND source=? ORDER BY position",
    )?;
    let mut files = statement
        .query_map(params![r.id, source], |row| {
            Ok(Upload {
                path: PathBuf::from(row.get::<_, String>(0)?),
                body: row.get(1)?,
                excerpt: row.get(2)?,
                archived: None,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let key = format!("signal:{source}");
    let id = record(r, db, &app.root, &key, text, &mut files, selected)?;
    seen(app, &r.thread, &files);
    discard(db, &r.id, source)?;
    Ok(id)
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
    let loaded = prepare(&app, &args, false).await;
    // Nothing after this point goes back to the disk or parses the document.
    std::fs::remove_file(&path)?;
    app.transaction(|db| {
        let files = capture(&app.root, &r.cwd, loaded)?;
        notify(db, &r.id, "one", "steer", &json!({"text":"Check this"}))?;
        stage(db, &r.id, "one", &files)?;
        let start = "UPDATE pending_uploads SET excerpt=replace(excerpt,'Quarterly','Saved')";
        assert_eq!(db.execute(start, [])?, 1);
        let kept = include(&app, db, &r, "one", "Check this", &[])?;
        let request = inference::request(&r, db, &app)?.to_string();
        assert!(!kept.is_empty() && request.contains("Its text:\\n[p=1] Saved numbers"));
        Ok(())
    })?;
    // A new run takes over the copy written before it existed. A command that
    // fails leaves nothing behind.
    let evidence = || fs_count(&app.root.join("evidence"));
    std::fs::write(&path, &body)?;
    let before = evidence()?;
    drop(prepare(&app, &args, true).await?);
    assert_eq!(evidence()?, before);
    let loaded = prepare(&app, &args, true).await;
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
    let missing = capture(&app.root, &r.cwd, prepare(&app, &args, true).await);
    assert!(missing.is_err_and(|e| e.to_string().contains("Could not open")));
    Ok(())
}

#[cfg(test)]
fn fs_count(dir: &Path) -> Result<usize> {
    Ok(std::fs::read_dir(dir)?.count())
}
