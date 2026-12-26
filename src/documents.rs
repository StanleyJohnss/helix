//! Files and web pages the user and Astra work on together: versions, comments,
//! reading, search and editing. See docs/design/workspace/DESIGN.md.
use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use helix_documents::{Change, Kind, LIMIT, Location, Match, Opened, address};
use std::{fs, os::unix::fs::PermissionsExt};

pub mod context;
mod data;
mod pdf;
mod solid;
mod store;
pub mod tool;
mod windows;

#[cfg(test)]
mod tests;

use store::{Doc, Stamp};
pub use store::{Documents, sweep};

/// Matches counted in one file before the total is reported as a lower bound.
const COUNTED: usize = 200;
const COMMENTS: usize = 500;

/// A path as the user or Astra wrote it, resolved through links, outside
/// Helix's own data. The file may not exist yet.
fn resolve(app: &Service, cwd: Option<&Path>, raw: &str) -> Result<PathBuf> {
    ensure!(!raw.trim().is_empty(), "Missing path");
    let mut path = PathBuf::from(raw);
    for prefix in ["~", "$HOME", "${HOME}"] {
        if let Ok(rest) = Path::new(raw).strip_prefix(prefix) {
            path = std::env::home_dir()
                .context("Missing home folder")?
                .join(rest);
        }
    }
    if path.is_relative() {
        path = cwd.context("Use an absolute path")?.join(path);
    }
    // Resolve the part that exists. The rest must be plain names.
    let mut existing = path.as_path();
    let mut rest = Vec::new();
    let mut resolved = loop {
        match existing.canonicalize() {
            Ok(found) => break found,
            Err(e) => {
                ensure!(
                    fs::symlink_metadata(existing).is_err(),
                    "Could not open {}: {e}",
                    existing.display()
                );
                rest.push(existing.file_name().context("Choose a file path")?);
                existing = existing.parent().context("Choose a file path")?;
            }
        }
    };
    resolved.extend(rest.into_iter().rev());
    allowed(app, &resolved)?;
    Ok(resolved)
}

/// An existing file.
fn existing(app: &Service, cwd: Option<&Path>, raw: &str) -> Result<PathBuf> {
    let path = resolve(app, cwd, raw)?;
    ensure!(path.is_file(), "No file at {}", path.display());
    Ok(path)
}

/// Keychain, the database, the app bundle and Helix's own data are refused.
/// Workspaces that Helix manages for the user are not its data.
fn allowed(app: &Service, path: &Path) -> Result<()> {
    helix_worker::check_install_path(path)?;
    let root = app.root.canonicalize().unwrap_or_else(|_| app.root.clone());
    let Ok(inside) = path.strip_prefix(&root) else {
        return Ok(());
    };
    let mut parts = inside.components().map(|c| c.as_os_str().to_string_lossy());
    let managed = match parts.next().as_deref() {
        Some("chats" | "schedules" | "projects" | "forks.noindex") => {
            parts.nth(1).as_deref() == Some("workspace")
        }
        Some("draft-images" | "draft-attachments") => true,
        _ => false,
    };
    ensure!(managed, "This file is private to Helix.");
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let size = fs::metadata(path)?.len();
    ensure!(
        size <= LIMIT,
        "This file is {} MiB. Helix opens documents up to {} MiB.",
        size >> 20,
        LIMIT >> 20
    );
    commands::read_local(path, LIMIT)
}

fn has_model(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Docx | Kind::Xlsx | Kind::Csv | Kind::Pptx | Kind::Text | Kind::Model
    )
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Record the file's current contents and return them.
fn sync(app: &Service, doc: &mut Doc, path: &Path) -> Result<Vec<u8>> {
    let bytes = read(path)?;
    doc.state.path = Some(path.to_string_lossy().into_owned());
    doc.state.kind = Some(helix_documents::kind(path, &bytes));
    doc.sync(&app.documents, &bytes, Stamp::outside())?;
    Ok(bytes)
}

/// Sync, then run `work` with the contents, all under the document's lock.
fn locked<T>(
    app: &Service,
    path: &Path,
    work: impl FnOnce(&mut Doc, Vec<u8>) -> Result<T>,
) -> Result<T> {
    store::with(app, &store::path_id(path), |doc| {
        let bytes = sync(app, doc, path)?;
        work(doc, bytes)
    })
}

fn info(doc: &Doc, path: &Path) -> Result<Value> {
    let meta = fs::metadata(path)?;
    let kind = doc.state.kind.unwrap_or(Kind::Other);
    let editable = has_model(kind) && meta.permissions().mode() & 0o222 != 0;
    // PDF, images and other formats without a model are for reading, so only a
    // locked file needs an explanation.
    let reason = if has_model(kind) && !editable {
        Some("This file is read-only.")
    } else {
        None
    };
    let mut info = json!({"id":store::path_id(path),"path":path,"name":name(path),"kind":kind,
        "size":meta.len(),
        "modified":meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        "version":doc.current().map(|v| &v.id),"editable":editable});
    if let Some(reviewed) = &doc.state.reviewed {
        info["reviewed"] = json!(reviewed);
    }
    if let Some(reason) = reason {
        info["reason"] = json!(reason);
    }
    Ok(info)
}

fn reply(doc: &Doc, path: &Path) -> Result<Value> {
    Ok(json!({"document":info(doc, path)?,"versions":doc.state.versions}))
}

/// Package images the viewer loads by name.
fn write_media(dir: &Path, opened: &Opened) -> Result<()> {
    let media = dir.join("media");
    for (name, bytes) in &opened.media {
        ensure!(
            Path::new(name).file_name() == Some(std::ffi::OsStr::new(name)),
            "Unsupported picture name"
        );
        store::write_private(&media.join(name), bytes)?;
    }
    for entry in fs::read_dir(&media).into_iter().flatten().flatten() {
        if !opened
            .media
            .contains_key(&*entry.file_name().to_string_lossy())
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn open(app: &Service, args: &Value) -> Result<Value> {
    let path = existing(app, None, required(args, "path")?)?;
    let id = store::path_id(&path);
    if fs::metadata(&path)?.len() > LIMIT {
        let meta = fs::metadata(&path)?;
        return store::with(app, &id, |doc| {
            Ok(
                json!({"document":{"id":id,"path":path,"name":name(&path),"kind":Kind::Other,
                "size":meta.len(),"editable":false,"reason":"Too large to open in Helix."},
                "comments":doc.state.comments,"versions":[]}),
            )
        });
    }
    locked(app, &path, |doc, mut bytes| {
        doc.state.seen = now();
        // Opening is seeing it. Later changes are measured from here.
        if doc.state.reviewed.is_none() {
            doc.state.reviewed = doc.current().map(|v| v.id.clone());
        }
        doc.save()?;
        let mut document = info(doc, &path)?;
        let earlier = args["version"]
            .as_str()
            .filter(|v| doc.current().is_some_and(|c| c.id != *v));
        if let Some(version) = earlier {
            bytes = doc.bytes(version)?;
            document["version"] = json!(version);
            document["editable"] = json!(false);
            document["reason"] = json!("This is an earlier version.");
            // PDFs and images are drawn from the file itself.
            document["source"] = json!(doc.blob(&doc.version(version)?.digest));
        }
        let mut out = json!({"comments":doc.state.comments,"versions":doc.state.versions});
        if has_model(helix_documents::kind(&path, &bytes)) {
            match helix_documents::open(&path, &bytes) {
                Ok(opened) => {
                    write_media(&doc.dir, &opened)?;
                    if !opened.media.is_empty() {
                        out["media"] = json!(doc.dir.join("media"));
                    }
                    out["model"] = opened.model;
                }
                // The viewer can still offer the original app and history.
                Err(error) => {
                    document["editable"] = json!(false);
                    document["reason"] = json!(error.to_string());
                }
            }
        }
        // Told only by a reply that reaches the interface, so this comes last.
        if let Some(notice) = doc.state.notice.take() {
            document["notice"] = json!(notice);
            doc.save()?;
        }
        out["document"] = document;
        Ok(out)
    })
}

fn state(app: &Service, args: &Value) -> Result<Value> {
    let path = existing(app, None, required(args, "path")?)?;
    locked(app, &path, |doc, _| {
        let mut out = reply(doc, &path)?;
        out["comments"] = json!(doc.state.comments);
        Ok(out)
    })
}

fn changes(args: &Value) -> Result<Vec<Change>> {
    let changes: Vec<Change> = serde_json::from_value(args["changes"].clone())
        .context("Expected changes as a list. See help for document.")?;
    ensure!(
        !changes.is_empty() && changes.len() <= 1000,
        "Send 1 to 1000 changes"
    );
    Ok(changes)
}

/// Apply `changes` to the current version. A `base` must name that version.
/// `check` runs last before the file is written.
fn edit(
    app: &Service,
    path: &Path,
    base: Option<&str>,
    seen: Option<&str>,
    changes: &[Change],
    stamp: Stamp,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    locked(app, path, |doc, bytes| {
        ensure!(
            base.is_none_or(|base| doc.current().is_some_and(|v| v.id == base)),
            "document changed since it was opened. Reload it and try again."
        );
        ensure!(
            seen.is_none_or(|seen| doc.current().is_some_and(|v| v.digest == seen)),
            "document changed since you read it, so this location may point elsewhere. Read it again."
        );
        let next = helix_documents::edit(path, &bytes, changes)?;
        doc.replace(&app.documents, path, &next, stamp, check)?;
        reply(doc, path)
    })
}

/// A `base` must name the current version.
fn restore(
    app: &Service,
    path: &Path,
    base: Option<&str>,
    version: &str,
    mut stamp: Stamp,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    locked(app, path, |doc, _| {
        ensure!(
            base.is_none_or(|base| doc.current().is_some_and(|v| v.id == base)),
            "document changed since it was opened. Reload it and try again."
        );
        let bytes = doc.bytes(version)?;
        stamp.note.get_or_insert(format!("Restored {version}"));
        let user = stamp.author == "user";
        doc.replace(&app.documents, path, &bytes, stamp, check)?;
        // Undoing leaves nothing waiting for review.
        if user {
            doc.state.reviewed = doc.current().map(|v| v.id.clone());
            doc.save()?;
        }
        reply(doc, path)
    })
}

fn compare(app: &Service, args: &Value) -> Result<Value> {
    let path = existing(app, None, required(args, "path")?)?;
    let from = required(args, "from")?;
    let (before, after, to) = locked(app, &path, |doc, _| {
        let to = match args["to"].as_str() {
            Some(to) => to.to_owned(),
            None => doc.current().context("No versions yet")?.id.clone(),
        };
        Ok((doc.bytes(from)?, doc.bytes(&to)?, to))
    })?;
    let differences =
        helix_documents::compare_with_model(&path, &before, &after, helix_cad::revise::compare)?;
    Ok(json!({"differences":differences,"from":from,"to":to}))
}

/// One document by path or web page by URL, without reading the file.
struct Target {
    id: String,
    path: Option<PathBuf>,
    url: Option<String>,
}

fn target(app: &Service, cwd: Option<&Path>, args: &Value) -> Result<Target> {
    if let Some(url) = args["url"].as_str() {
        ensure!(
            args["path"].is_null() && !url.trim().is_empty() && url.len() <= 4096,
            "Choose one path or URL"
        );
        return Ok(Target {
            id: store::id(url.as_bytes()),
            path: None,
            url: Some(url.to_owned()),
        });
    }
    let path = resolve(app, cwd, required(args, "path")?)?;
    Ok(Target {
        id: store::path_id(&path),
        path: Some(path),
        url: None,
    })
}

fn bounded(args: &Value, key: &str, limit: usize) -> Result<Option<String>> {
    let Some(text) = args[key].as_str() else {
        return Ok(None);
    };
    ensure!(text.len() <= limit, "The {key} is too long");
    Ok(Some(text.to_owned()))
}

/// The ids named by `ids` or `id`, all of which must exist.
fn chosen(comments: &[Value], args: &Value) -> Result<Vec<String>> {
    let ids: Vec<String> = match args["ids"].as_array() {
        Some(ids) => ids.iter().map(|id| s(id).to_owned()).collect(),
        None => vec![required(args, "id")?.to_owned()],
    };
    ensure!(
        ids.iter()
            .all(|id| comments.iter().any(|c| c["id"] == **id)),
        "This comment no longer exists."
    );
    Ok(ids)
}

fn change_comments(comments: &mut Vec<Value>, args: &Value, author: &str) -> Result<()> {
    let op = required(args, "op")?;
    let text = bounded(args, "text", 16 * 1024)?.filter(|t| !t.trim().is_empty());
    let quote = bounded(args, "quote", 4096)?;
    let at = bounded(args, "at", 2048)?;
    let thread = bounded(args, "thread", 64)?;
    if op == "add" {
        ensure!(
            comments.len() < COMMENTS,
            "This document has too many comments"
        );
        let mut comment = json!({"id":uuid(),"text":text.context("Write the comment")?,
            "author":author,"at":now(),"state":"draft","replies":[]});
        for (key, value) in [("at_place", at), ("quote", quote), ("thread", thread)] {
            if let Some(value) = value {
                comment[key] = json!(value);
            }
        }
        comments.push(comment);
        return Ok(());
    }
    let ids = chosen(comments, args)?;
    if op == "delete" {
        comments.retain(|c| !ids.iter().any(|id| c["id"] == **id));
        return Ok(());
    }
    for comment in comments
        .iter_mut()
        .filter(|c| ids.iter().any(|id| c["id"] == **id))
    {
        match op {
            "edit" => {
                for (key, value) in [("text", &text), ("at_place", &at), ("quote", &quote)] {
                    if let Some(value) = value {
                        comment[key] = json!(value);
                    }
                }
            }
            "resolve" => comment["state"] = json!("resolved"),
            "reopen" => comment["state"] = json!("draft"),
            "sent" => {
                if comment["state"] == "draft" {
                    comment["state"] = json!("sent");
                }
                if let Some(thread) = &thread {
                    comment["thread"] = json!(thread);
                }
            }
            _ => bail!("Unknown comment operation"),
        }
    }
    Ok(())
}

fn with_comments<T>(
    app: &Service,
    target: &Target,
    work: impl FnOnce(&mut Doc) -> Result<T>,
) -> Result<T> {
    store::with(app, &target.id, |doc| {
        if let Some(path) = &target.path {
            doc.state.path = Some(path.to_string_lossy().into_owned());
        }
        if let Some(url) = &target.url {
            doc.state.url = Some(url.clone());
        }
        work(doc)
    })
}

fn comment(app: &Service, args: &Value) -> Result<Value> {
    let target = target(app, None, args)?;
    with_comments(app, &target, |doc| {
        change_comments(&mut doc.state.comments, args, "user")?;
        if let Some(title) = bounded(args, "title", 500)? {
            doc.state.title = Some(title);
        }
        doc.save()?;
        Ok(json!({"comments":doc.state.comments}))
    })
}

fn comments(app: &Service, cwd: Option<&Path>, args: &Value) -> Result<Value> {
    let target = target(app, cwd, args)?;
    with_comments(app, &target, |doc| {
        Ok(json!({"comments":doc.state.comments}))
    })
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A line of `text` around the first occurrence of `query`, already normalized.
fn snippet(text: &str, query: &str) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = flat.to_lowercase();
    let found = lower.find(query)?;
    // Lowercasing may change byte lengths, so count characters.
    let start = lower[..found].chars().count().saturating_sub(60);
    let length = query.chars().count() + 120;
    Some(flat.chars().skip(start).take(length).collect())
}

fn search_pdf(
    app: &Service,
    path: &Path,
    bytes: &[u8],
    query: &str,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<(Vec<Match>, usize)> {
    let digest = digest(bytes);
    let dir = store::folder(&app.root, &store::path_id(path));
    let wanted = normalized(query);
    let (mut matches, mut total, mut own_text) = (Vec::new(), 0, Vec::new());
    let (mut from, mut pages) = (1, 1);
    while from <= pages.min(pdf::MAX_PAGES) && total < COUNTED {
        ensure!(!cancel.is_cancelled(), "Cancelled");
        let batch = pdf::batch(app, &dir, path, &digest, from, cancel)?;
        let Some(last) = batch.last() else { break };
        (from, pages) = (last.page + 1, last.pages);
        for page in batch {
            let found = normalized(&page.text).matches(&wanted).count();
            if found == 0 {
                continue;
            }
            total += found;
            if matches.len() >= limit {
                continue;
            }
            let lines: Vec<_> = page
                .lines
                .iter()
                .filter(|line| normalized(&line.text).contains(&wanted))
                .collect();
            if lines.is_empty() {
                if !page.ocr {
                    own_text.push(page.page);
                }
                matches.push((page.page, None, snippet(&page.text, &wanted)));
            }
            for line in lines.into_iter().take(limit - matches.len()) {
                matches.push((page.page, Some(line.rect), Some(line.text.clone())));
            }
        }
    }
    // Positions are a convenience. Without them the page and quote still work.
    let found = if own_text.is_empty() {
        Vec::new()
    } else {
        pdf::find(app, path, query, &own_text, cancel).unwrap_or_default()
    };
    let matches = matches
        .into_iter()
        .map(|(page, rect, text)| {
            let rect = rect.or_else(|| found.iter().find(|f| f.page == page).map(|f| f.rect));
            let location = Location {
                place: address::Place::Page(
                    page,
                    rect.map(|[x, y, w, h]| address::Rect { x, y, w, h }),
                ),
                text: Some(query.to_owned()),
            };
            Match {
                at: location.to_string(),
                text: text.unwrap_or_default(),
            }
        })
        .collect();
    Ok((matches, total))
}

/// Up to `limit` matches and the number found in the file.
fn search_file(
    app: &Service,
    path: &Path,
    bytes: &[u8],
    query: &str,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<(Vec<Match>, usize)> {
    if helix_documents::kind(path, bytes) == Kind::Pdf {
        return search_pdf(app, path, bytes, query, limit, cancel);
    }
    let mut matches = helix_documents::search(path, bytes, query, COUNTED)?;
    let total = matches.len();
    matches.truncate(limit);
    Ok((matches, total))
}

fn query(args: &Value) -> Result<&str> {
    let query = required(args, "query")?.trim();
    ensure!(query.len() <= 1024, "The query is too long");
    Ok(query)
}

fn search(app: &Service, args: &Value) -> Result<Value> {
    let path = existing(app, None, required(args, "path")?)?;
    let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
    let bytes = read(&path)?;
    let (matches, _) = search_file(
        app,
        &path,
        &bytes,
        query(args)?,
        limit,
        &app.shutdown.child_token(),
    )?;
    Ok(json!({"matches":matches}))
}

fn recent(app: &Service) -> Result<Value> {
    let mut found = Vec::new();
    for entry in fs::read_dir(app.root.join("documents"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(bytes) = fs::read(entry.path().join("state.json")) else {
            continue;
        };
        let Ok(state) = serde_json::from_slice::<store::State>(&bytes) else {
            continue;
        };
        if let Some(path) = state
            .path
            .filter(|p| state.seen > 0 && Path::new(p).is_file())
        {
            found.push((state.seen, path, state.kind.unwrap_or(Kind::Other)));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let documents: Vec<_> = found
        .into_iter()
        .take(30)
        .map(|(at, path, kind)| json!({"path":path,"name":name(Path::new(&path)),"kind":kind,"at":at}))
        .collect();
    Ok(json!({"documents":documents}))
}

fn run(app: &Service, op: &str, args: &Value) -> Result<Value> {
    match op {
        "open" => open(app, args),
        "state" => state(app, args),
        "cells" => {
            let path = existing(app, None, required(args, "path")?)?;
            let row = |key| {
                args[key]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| n as usize)
                    .with_context(|| format!("Missing {key}"))
            };
            windows::rows(windows::Request {
                sheet: required(args, "sheet")?.to_owned(),
                from: row("from")?,
                to: row("to")?,
                path,
            })
        }
        "edit" => {
            let path = existing(app, None, required(args, "path")?)?;
            let stamp = Stamp {
                author: "user",
                thread: bounded(args, "thread", 64)?,
                ..Stamp::default()
            };
            let base = Some(required(args, "base")?);
            edit(app, &path, base, None, &changes(args)?, stamp, &|| Ok(()))
        }
        "compare" => compare(app, args),
        "review" => {
            let path = existing(app, None, required(args, "path")?)?;
            let version = required(args, "version")?;
            locked(app, &path, |doc, _| {
                doc.version(version)?;
                doc.state.reviewed = Some(version.to_owned());
                doc.save()?;
                reply(doc, &path)
            })
        }
        "restore" => {
            let path = existing(app, None, required(args, "path")?)?;
            let stamp = Stamp {
                author: "user",
                ..Stamp::default()
            };
            let base = args["base"].as_str();
            let version = required(args, "version")?;
            restore(app, &path, base, version, stamp, &|| Ok(()))
        }
        "comment" => comment(app, args),
        "comments" => comments(app, None, args),
        "search" => search(app, args),
        "solid" => solid::show(app, args),
        "check" => solid::check(app, args),
        "export" => solid::save(app, args),
        "stress" => solid::strain(app, args),
        "motion" => solid::motion(app, args),
        "recent" => recent(app),
        _ => bail!("Unknown service command"),
    }
}

/// `document.*` commands of the interface. Files are read and parsed off the
/// database lock and off the async executor.
pub async fn command(app: &App, op: &str, args: Value) -> Result<Value> {
    if matches!(op, "data" | "data_cancel" | "data_close") {
        return data::command(app, op, args).await;
    }
    let (app, op) = (app.clone(), op.to_owned());
    tokio::task::spawn_blocking(move || run(&app, &op, &args)).await?
}
