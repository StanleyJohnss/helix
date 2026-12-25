//! Capture files when the owner sends a message. While queued they are not
//! part of the model's history, even through memory search. Intake archives
//! exactly those bytes. Folder selections are live references, not uploads.
use crate::*;
use helix_memory::media::{self, mime};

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
           path TEXT NOT NULL, body BLOB,
           PRIMARY KEY(run,source,position),
           FOREIGN KEY (run,source) REFERENCES inbox(run,source) ON DELETE CASCADE
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

pub struct Upload {
    path: PathBuf,
    body: Option<Vec<u8>>,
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

pub fn capture(root: &Path, cwd: &Path, args: &Value) -> Result<Vec<Upload>> {
    let Some(files) = args.get("files").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let files = files
        .as_array()
        .context("Expected a list of attachments.")?;
    ensure!(files.len() <= 8, "Attach up to eight items");
    // Jobs can write in these folders, so a link there is not the owner's.
    let shared = [cwd, root].map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()));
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
        // Resolve each parent, because the given spelling may itself use links.
        for folder in requested.ancestors().filter_map(|p| p.canonicalize().ok()) {
            ensure!(
                shared
                    .iter()
                    .all(|area| !folder.starts_with(area) || path.starts_with(area)),
                "{} is a link to a file outside its folder. Attach the original file.",
                requested.display()
            );
        }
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
        ensure!(path.to_str().is_some(), "Unsupported filename");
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
                    "Attach text, an image, PDF, Word, Excel, PowerPoint, 3D model, WAV, MP3, M4A, Ogg, WebM audio, MP4, MOV, M4V or a folder."
                );
            }
            Some(bytes)
        };
        saved.push(Upload { path, body });
    }
    Ok(saved)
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
    files: &[Upload],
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
    if !selected.is_empty() {
        parts.push(json!({"type":"input_text","text":documents::context::render(selected)}));
    }
    // Keep upload labels next to their bodies. Replay uses the source ID to
    // compact and restore an individual body without losing user instructions.
    for (index, item) in files.iter().enumerate() {
        let Some(bytes) = &item.body else { continue };
        let name = item.name();
        let media = mime(bytes);
        let document = document(&item.path, bytes);
        let source = memory.archive_bytes(
            &format!("upload:{key}:{index}"),
            bytes,
            name,
            media.is_some() || document.is_some(),
        )?;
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
            if let Ok(excerpt) = helix_documents::read(&item.path, bytes, None, PREVIEW) {
                text.push_str(if excerpt.next.is_some() {
                    " It starts with:\n"
                } else {
                    " Its text:\n"
                });
                text.push_str(&excerpt.text);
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
    let mut item = json!({"role":"user"});
    item["content"] = Value::Array(parts);
    memory.user_item(key, &item)
}

pub fn stage(db: &Connection, run: &str, source: &str, files: &[Upload]) -> Result<()> {
    for (index, file) in files.iter().enumerate() {
        db.execute(
            "INSERT INTO pending_uploads(run,source,position,path,body) VALUES(?,?,?,?,?)",
            params![run, source, index, file.path.to_str(), file.body],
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
        "SELECT path,body FROM pending_uploads WHERE run=? AND source=? ORDER BY position",
    )?;
    let files = statement
        .query_map(params![r.id, source], |row| {
            Ok(Upload {
                path: PathBuf::from(row.get::<_, String>(0)?),
                body: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let key = format!("signal:{source}");
    let id = record(r, db, &app.root, &key, text, &files, selected)?;
    seen(app, &r.thread, &files);
    discard(db, &r.id, source)?;
    Ok(id)
}
