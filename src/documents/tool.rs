//! The `document` tool. It works with the interface closed; only `show`
//! reaches the panel.
use super::*;
use serde_json::Map;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Instant,
};

const READ_BYTES: usize = 24 * 1024;
const MATCHES: usize = 40;
const FOLDER_FILES: usize = 2000;
const FOLDER_ENTRIES: usize = 50_000;
const PLAIN_BYTES: u64 = 5 * 1024 * 1024;
const PACKED_BYTES: u64 = 100 * 1024 * 1024;
const FOLDER_TIME: Duration = Duration::from_secs(90);
const SHOW_TIMEOUT: Duration = Duration::from_secs(5);

pub fn title(args: &Value) -> &'static str {
    match s(&args["op"]) {
        "search" => "Searching documents",
        "show" => "Showing a document",
        "edit" | "restore" => "Editing a document",
        "create" => "Creating a document",
        "image" => "Looking at a page",
        "comments" | "reply" => "Working with comments",
        "versions" => "Checking versions",
        "check" | "simulate" => "Checking a model",
        "export" => "Exporting a model",
        _ => "Reading a document",
    }
}

pub fn help(topic: &str) -> Value {
    if topic == "hcad" {
        return json!({"format":helix_cad::GUIDE});
    }
    json!({
        "read":"{op:'read',path,at?}. Text with a location before each unit. Continue with at:next.",
        "search":"{op:'search',query, path | paths:[..] | folder, limit?}. Literal, ignores case. A folder is searched recursively without hidden folders.",
        "show":"{op:'show', path | url, at?, note?}. Opens it for the owner. shown:false means no window is open.",
        "edit":"{op:'edit',path,changes:[..],note?}. All changes apply or none, addressed as before the edit. {at,text} replaces a paragraph, shape, table cell or lines; {at,insert:'after'|'before',text}; {at,delete:true}; whole rows or columns, at:'cells=Sheet1!5:7' or 'cells=Sheet1!C:D', take delete and insert too; {at:'cells=Sheet1!B2',value|formula} or values:[[..]] for a range; {find,replace,all?}.",
        "create":"{op:'create',path,content}. The extension picks the format. Markdown for docx, md and text; {sheets:[{name,rows:[[..]],widths?}]} for xlsx, strings starting with = are formulas; {slides:[{title,body?,notes?,table?,image?}]} for pptx.",
        "image":"{op:'image',path,at?}. See a PDF page (at:'page=3', optionally &rect=x,y,w,h as fractions), an image or a 3D model.",
        "models":{
            "files":"Parametric .hcad models are text: create with content as a string, edit with {at:'param=wall',value:2.4} or {find,replace}. stl, 3mf, obj, glb, gltf and step are for looking, checking and exporting. Get help with {name:'document',topic:'hcad'} before you write a model.",
            "check":"{op:'check',path,set?}. Sizes, mass, overhangs, thin walls, gaps between parts and the parts list. set:{wall:3} tries values without writing them, also in image and export.",
            "simulate":"{op:'simulate',path,case?,seconds?,set?}. The .hcad file's stress cases (peak stress, safety factor, bending), whether the assembly stands and tips, and where moving parts end up. case names one stress case and skips the motion.",
            "image":"{op:'image',path,at?,views?,set?}. Six views by default. at:'part=lid' shows one part, at:'view=right' one large view. views: iso, front, right, back, left, top, bottom, 'az,el', 'section x=5', exploded, overhangs, 'stress' or 'stress CASE'.",
            "export":"{op:'export',path,to,part?,replace?}. The extension of to picks stl, 3mf, step or glb.",
            "locations":"part=lid, part=lid&face=lid.top, param=wall, view=top"
        },
        "comments":"{op:'comments', path | url}",
        "reply":"{op:'reply', path | url, id, text, resolve?}",
        "versions":"{op:'versions',path}",
        "restore":"{op:'restore',path,version}. Writes an earlier version back as a new one.",
        "locations":"page=3, p=12 or p=12-15, p=12&cell=2,3, header=1&p=2, footer=1&p=1, note=3 (Word text outside the body; only {at,text} edits it), cells=Sheet1!B2:D5, slide=3&shape=5, line=10-20, rect=x,y,w,h. Add &text=quoted%20words to highlight them.",
        "links":"Cite as a Markdown link beside the claim: the result's link, with #location appended to point at one place."
    })
}

fn link(path: &Path, at: Option<&str>) -> String {
    address::link(path, at)
}

/// The exact location Astra wrote, checked, if any.
fn location(args: &Value) -> Result<Option<Location>> {
    match args["at"].as_str().filter(|at| !at.trim().is_empty()) {
        Some(at) => Location::parse(at).map(Some),
        None => Ok(None),
    }
}

/// One deadline covers the whole folder. The last worker closes the channel,
/// including if it unwinds. The thread scope joins them all on either path.
fn search_workers(
    count: usize,
    stop: &CancellationToken,
    limit: Duration,
    search: impl Fn() + Sync,
) {
    let runtime = tokio::runtime::Handle::current();
    let start = Instant::now();
    std::thread::scope(|scope| {
        let (running, done) = mpsc::channel::<()>();
        for _ in 0..count {
            let (running, search, runtime) = (running.clone(), &search, &runtime);
            scope.spawn(move || {
                // PDF helpers listen for child exits on the service runtime.
                let _runtime = runtime.enter();
                search();
                drop(running);
            });
        }
        drop(running);
        if let Err(mpsc::RecvTimeoutError::Timeout) =
            done.recv_timeout(limit.saturating_sub(start.elapsed()))
        {
            stop.cancel();
        }
    });
}

struct Call {
    app: App,
    run: Run,
    cancel: CancellationToken,
}

impl Call {
    fn file(&self, raw: &str) -> Result<PathBuf> {
        existing(&self.app, Some(&self.run.cwd), raw)
    }

    fn path(&self, args: &Value) -> Result<PathBuf> {
        self.file(required(args, "path")?)
    }

    fn stamp(&self, note: Option<String>) -> Stamp {
        Stamp {
            author: "astra",
            note,
            run: Some(self.run.id.clone()),
            thread: Some(self.run.thread.clone()),
        }
    }

    /// Last check before a user's file changes.
    fn current(&self) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "Cancelled");
        self.run.check_effect(&self.app.db.lock())
    }

    fn read(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let bytes = super::read(&path)?;
        let at = location(args)?;
        let kind = helix_documents::kind(&path, &bytes);
        let mut out = json!({"path":path,"kind":kind,
            "link":link(&path, args["at"].as_str())});
        if let Some(at) = &at {
            out["at"] = json!(at.to_string());
        }
        let documents = &self.app.documents;
        let digest = digest(&bytes);
        if documents
            .seen(&self.run.thread, &path)
            .is_some_and(|seen| seen != digest)
        {
            out["changed"] = json!(
                "This file changed since you last read it. Locations you noted before may have moved."
            );
        }
        match kind {
            Kind::Pdf => self.read_pdf(&path, &bytes, at.as_ref(), &mut out)?,
            Kind::Image => bail!("This is an image. Use document op:'image' to see it."),
            Kind::Mesh => bail!(
                "This is a 3D file. Use document op:'check' to measure it and op:'image' to see it."
            ),
            _ => {
                let excerpt = helix_documents::read(&path, &bytes, at.as_ref(), READ_BYTES)?;
                out["total"] = json!(excerpt.total);
                out["text"] = json!(excerpt.text);
                if let Some(next) = excerpt.next {
                    out["next"] = json!(next);
                }
            }
        }
        // Only what was returned counts as read.
        documents.saw(&self.run.thread, &path, &digest);
        Ok(out)
    }

    fn read_pdf(
        &self,
        path: &Path,
        bytes: &[u8],
        at: Option<&Location>,
        out: &mut Value,
    ) -> Result<()> {
        let from = match at.map(|at| &at.place) {
            None | Some(address::Place::Whole) => 1,
            Some(address::Place::Page(page, _)) => *page,
            _ => bail!("Read a PDF from a location such as page=3."),
        };
        let digest = digest(bytes);
        let dir = store::folder(&self.app.root, &store::path_id(path));
        let mut text = String::new();
        let (mut page, mut pages) = (from, from);
        'pages: while page <= pages {
            let batch = pdf::batch(&self.app, &dir, path, &digest, page, &self.cancel)?;
            let count = batch.first().context("The document reader failed.")?.pages;
            ensure!(page <= count, "The PDF has {count} pages.");
            for item in batch.into_iter().filter(|item| item.page >= from) {
                pages = item.pages;
                let head = if item.ocr {
                    format!("[page={}] (ocr)\n", item.page)
                } else {
                    format!("[page={}]\n", item.page)
                };
                if !text.is_empty() && text.len() + head.len() + item.text.len() > READ_BYTES {
                    out["next"] = json!(format!("page={}", item.page));
                    break 'pages;
                }
                text.push_str(&head);
                if item.text.len() > READ_BYTES {
                    text.push_str(&clip(&item.text, READ_BYTES));
                    text.push_str("\n[The rest of this page is cut. Use search or image.]");
                } else {
                    text.push_str(item.text.trim_end());
                }
                text.push('\n');
                page = item.page + 1;
            }
        }
        out["total"] = json!(pages);
        out["text"] = json!(text);
        Ok(())
    }

    /// Files under `folder` worth searching, in a stable order, and how many
    /// were left out.
    fn walk(&self, folder: &Path) -> Result<(Vec<PathBuf>, usize, bool)> {
        let (mut files, mut skipped, mut seen) = (Vec::new(), 0, 0);
        let mut pending = vec![folder.to_owned()];
        while let Some(folder) = pending.pop() {
            ensure!(!self.cancel.is_cancelled(), "Cancelled");
            let Ok(entries) = fs::read_dir(&folder) else {
                skipped += 1;
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            let mut folders = Vec::new();
            for entry in entries {
                seen += 1;
                if seen > FOLDER_ENTRIES || files.len() == FOLDER_FILES {
                    return Ok((files, skipped, true));
                }
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                // Links can loop or leave the folder.
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if name.starts_with('.') || meta.is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    let package = path
                        .extension()
                        .is_some_and(|e| ["app", "photoslibrary"].iter().any(|skip| e == *skip));
                    if !package
                        && !crate::workspace::BUILD_DIRS.contains(&name.as_str())
                        && allowed_folder(&self.app, &path)
                    {
                        folders.push(path);
                    }
                    continue;
                }
                let extension = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let packed = matches!(
                    extension.as_str(),
                    "pdf" | "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm"
                );
                let limit = if packed { PACKED_BYTES } else { PLAIN_BYTES };
                if meta.is_file() && meta.len() <= limit && allowed(&self.app, &path).is_ok() {
                    files.push(path);
                } else {
                    skipped += 1;
                }
            }
            pending.extend(folders.into_iter().rev());
        }
        Ok((files, skipped, false))
    }

    fn search(&self, args: &Value) -> Result<Value> {
        let query = query(args)?;
        let limit = args["limit"]
            .as_u64()
            .unwrap_or(MATCHES as u64)
            .clamp(1, 100) as usize;
        // `folder` and `paths` go before a path given with them.
        let single = !args["folder"].is_string() && !args["paths"].is_array();
        let (files, mut skipped, mut partial) = if let Some(folder) = args["folder"].as_str() {
            let folder = resolve(&self.app, Some(&self.run.cwd), folder)?;
            ensure!(folder.is_dir(), "No folder at {}", folder.display());
            self.walk(&folder)?
        } else if let Some(paths) = args["paths"].as_array() {
            ensure!(
                (1..=100).contains(&paths.len()),
                "Search 1 to 100 paths, or a folder"
            );
            let files = paths
                .iter()
                .map(|p| self.file(s(p)))
                .collect::<Result<_>>()?;
            (files, 0, false)
        } else {
            let path = resolve(&self.app, Some(&self.run.cwd), required(args, "path")?)?;
            ensure!(!path.is_dir(), "This is a folder. Pass it as folder.");
            (vec![self.path(args)?], 0, false)
        };
        let next = AtomicUsize::new(0);
        let stop = self.cancel.child_token();
        type Found = (usize, Result<(Vec<Match>, usize)>);
        let found: Mutex<Vec<Found>> = Mutex::default();
        let search = || {
            while !stop.is_cancelled() {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(index) else {
                    break;
                };
                let result = super::read(path).and_then(|bytes| {
                    // Folder searches pass over pictures and binaries.
                    let kind = helix_documents::kind(path, &bytes);
                    if !single && matches!(kind, Kind::Image | Kind::Mesh | Kind::Other) {
                        return Ok((Vec::new(), usize::MAX));
                    }
                    let found = search_file(&self.app, path, &bytes, query, limit, &stop)?;
                    // Matches give Astra places it may edit by.
                    let documents = &self.app.documents;
                    if found.1 > 0 && documents.seen(&self.run.thread, path).is_none() {
                        documents.saw(&self.run.thread, path, &digest(&bytes));
                    }
                    Ok(found)
                });
                found.lock().push((index, result));
            }
        };
        if single {
            search();
        } else {
            search_workers(files.len().min(4), &stop, FOLDER_TIME, search);
        }
        ensure!(!self.cancel.is_cancelled(), "Cancelled");
        partial |= stop.is_cancelled();
        let mut found = found.into_inner();
        found.sort_by_key(|(index, _)| *index);
        let (mut matches, mut errors) = (Vec::new(), Vec::new());
        let (mut total, mut searched, mut matched) = (0, 0, 0);
        let mut more = false;
        for (index, result) in found {
            let path = &files[index];
            match result {
                Ok((_, usize::MAX)) => skipped += 1,
                Ok((found, count)) => {
                    searched += 1;
                    matched += usize::from(count > 0);
                    total += count;
                    more |= count >= COUNTED;
                    for hit in found.into_iter().take(limit - matches.len()) {
                        matches.push(json!({"path":path,"at":hit.at,
                            "text":clip(&hit.text, 300),"link":link(path, Some(&hit.at))}));
                    }
                }
                Err(error) if single => return Err(error),
                Err(error) => {
                    skipped += 1;
                    if errors.len() < 5 {
                        errors.push(json!({"path":path,"error":clip(&error.to_string(), 200)}));
                    }
                }
            }
        }
        let mut out = json!({"matches":matches,"total":total,"files_matched":matched,
            "files_searched":searched});
        if single {
            out["path"] = json!(files[0]);
            out["link"] = json!(link(&files[0], None));
        }
        if more {
            out["total_is_minimum"] = json!(true);
        }
        if skipped > 0 {
            out["skipped"] = json!(skipped);
        }
        if partial {
            out["partial"] = json!("Stopped at the file or time limit. Search a smaller folder.");
        }
        if !errors.is_empty() {
            out["errors"] = json!(errors);
        }
        Ok(out)
    }

    fn edit(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let changes = changes(args)?;
        let note = bounded(args, "note", 500)?;
        // Words are found where they are now. A location counts from what was read.
        let seen = self.app.documents.seen(&self.run.thread, &path);
        let placed = changes.iter().any(|c| c.at.is_some() && c.find.is_none());
        // Also after a restart: places in older messages may be out of date.
        ensure!(
            !placed || seen.is_some(),
            "Read this document first, so the locations you use are current."
        );
        let reply = edit(
            &self.app,
            &path,
            None,
            seen.as_deref().filter(|_| placed),
            &changes,
            self.stamp(note),
            &|| self.current(),
        )?;
        self.app.documents.reach("edited");
        // An unread change from outside stays unread, also one made before or
        // after this edit: judge by the versions, not by the file now.
        let mut versions = reply["versions"].as_array().into_iter().flatten().rev();
        let (written, edited) = (versions.next(), versions.next());
        if let (Some(seen), Some(written), Some(edited)) = (seen, written, edited)
            && edited["digest"] == seen.as_str()
        {
            let documents = &self.app.documents;
            documents.saw(&self.run.thread, &path, s(&written["digest"]));
        }
        Ok(self.written(&path, &reply, changes.iter().find_map(|c| c.at.clone())))
    }

    fn saw(&self, path: &Path) {
        if let Ok(bytes) = super::read(path) {
            let documents = &self.app.documents;
            documents.saw(&self.run.thread, path, &digest(&bytes));
        }
    }

    /// What changed, with links, after an edit or restore.
    fn written(&self, path: &Path, reply: &Value, at: Option<String>) -> Value {
        let versions = reply["versions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let previous = versions.iter().rev().nth(1).map(|v| v["id"].clone());
        let mut out = json!({"path":path,"version":reply["document"]["version"],
            "link":link(path, at.as_deref())});
        if let Some(at) = at {
            out["at"] = json!(at);
        }
        let Some(previous) = previous else {
            return out;
        };
        out["previous"] = previous.clone();
        // A summary only. The edit already succeeded.
        let compared = compare(&self.app, &json!({"path":path,"from":previous}));
        if let Ok(compared) = compared {
            let all = compared["differences"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            out["changed"] = json!(all.len());
            out["changes"] = all
                .iter()
                .take(10)
                .map(|d| json!({"at":d["at"],"change":d["change"],"label":d["label"]}))
                .collect();
            if out["at"].is_null()
                && let Some(first) = all.first().and_then(|d| d["at"].as_str())
            {
                out["at"] = json!(first);
                out["link"] = json!(link(path, Some(first)));
            }
        }
        out
    }

    fn create(&self, args: &Value) -> Result<Value> {
        let path = resolve(&self.app, Some(&self.run.cwd), required(args, "path")?)?;
        let content = args
            .get("content")
            .filter(|v| !v.is_null())
            .context("Missing content")?;
        ensure!(
            fs::symlink_metadata(&path).is_err(),
            "{} already exists. Use edit, or choose another name.",
            path.display()
        );
        let images = |name: &str| {
            let image = self.file(name)?;
            commands::read_local(&image, 20 * 1024 * 1024)
        };
        let bytes = helix_documents::create(&path, content, &images)?;
        ensure!(bytes.len() as u64 <= LIMIT, "The document is too large");
        self.current()?;
        fs::create_dir_all(path.parent().context("Choose a file path")?)?;
        let version = store::with(&self.app, &store::path_id(&path), |doc| {
            doc.state.path = Some(path.to_string_lossy().into_owned());
            doc.state.kind = Some(helix_documents::kind(&path, &bytes));
            doc.create(
                &self.app.documents,
                &path,
                &bytes,
                self.stamp(None),
                &|| self.current(),
            )?;
            Ok(doc.current().map(|v| v.id.clone()))
        })?;
        self.saw(&path);
        Ok(json!({"path":path,"version":version,"link":link(&path, None)}))
    }

    fn solid<'a>(&'a self, path: &'a Path, args: &'a Value) -> solid::Ask<'a> {
        solid::Ask {
            app: &self.app,
            path,
            args,
        }
    }

    fn check(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let mut out = self.solid(&path, args).check()?;
        out["path"] = json!(path);
        out["link"] = json!(link(&path, None));
        Ok(out)
    }

    fn simulate(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let mut out = self.solid(&path, args).simulate()?;
        out["path"] = json!(path);
        out["link"] = json!(link(&path, None));
        Ok(out)
    }

    fn export(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let to = resolve(&self.app, Some(&self.run.cwd), required(args, "to")?)?;
        self.current()?;
        let mut out = self.solid(&path, args).export(to)?;
        let to = PathBuf::from(s(&out["path"]));
        out["link"] = json!(link(&to, None));
        Ok(out)
    }

    fn image(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        let at = location(args)?;
        let bytes = super::read(&path)?;
        let kind = helix_documents::kind(&path, &bytes);
        if matches!(kind, Kind::Model | Kind::Mesh) {
            let picture = self.solid(&path, args).picture(at.as_ref())?;
            return Ok(
                json!({"ok":true,"path":path,"link":link(&path, args["at"].as_str()),
                "mime_type":"image/png","image_base64":STANDARD.encode(picture)}),
            );
        }
        let (page, rect) = match at.as_ref().map(|at| &at.place) {
            None | Some(address::Place::Whole) => (1, None),
            Some(address::Place::Page(page, rect)) => (*page, *rect),
            Some(address::Place::Area(rect)) => (1, Some(*rect)),
            _ => bail!("Use page=3 or rect=x,y,width,height."),
        };
        ensure!(
            matches!(kind, Kind::Pdf | Kind::Image),
            "Only PDFs, images and 3D models have pages to see. Use read."
        );
        let dir = store::folder(&self.app.root, &store::path_id(&path)).join("render");
        store::private_dir(&dir)?;
        let area = rect.map(|r| format!("{},{},{},{}", r.x, r.y, r.w, r.h));
        let render = |extension: &str| -> Result<Vec<u8>> {
            let out = dir.join(format!("{}.{extension}", uuid()));
            let page = page.to_string();
            let mut command = vec![
                "image".as_ref(),
                path.as_os_str(),
                page.as_ref(),
                out.as_os_str(),
            ];
            if let Some(area) = &area {
                command.push(area.as_ref());
            }
            let result = pdf::run(&self.app, &command, &self.cancel)
                .and_then(|_| fs::read(&out).context("The page could not be drawn."));
            let _ = fs::remove_file(out);
            result
        };
        let mut picture = render("png")?;
        let mut mime = "image/png";
        if picture.len() > 12 * 1024 * 1024 {
            picture = render("jpg")?;
            mime = "image/jpeg";
        }
        ensure!(
            picture.len() <= 12 * 1024 * 1024,
            "The picture is too large"
        );
        let mut out = json!({"ok":true,"path":path,"link":link(&path, args["at"].as_str()),
            "mime_type":mime,"image_base64":STANDARD.encode(picture)});
        if let Some(at) = at {
            out["at"] = json!(at.to_string());
        }
        Ok(out)
    }

    fn comments(&self, args: &Value) -> Result<Value> {
        let target = target(&self.app, Some(&self.run.cwd), args)?;
        let reply = args["op"] == "reply";
        with_comments(&self.app, &target, |doc| {
            if reply {
                let id = required(args, "id")?;
                let text = bounded(args, "text", 16 * 1024)?
                    .filter(|t| !t.trim().is_empty())
                    .context("Write the reply")?;
                let comment = doc
                    .state
                    .comments
                    .iter_mut()
                    .find(|c| c["id"] == id)
                    .context("This comment no longer exists.")?;
                let replies = comment["replies"]
                    .as_array_mut()
                    .context("This comment cannot take replies.")?;
                ensure!(replies.len() < 100, "This comment has too many replies");
                replies.push(json!({"author":"astra","text":text,"at":now()}));
                if args["resolve"] == true {
                    comment["state"] = json!("resolved");
                }
                doc.save()?;
                return Ok(json!({"ok":true,"id":id}));
            }
            let comments: Vec<Value> = doc
                .state
                .comments
                .iter()
                .map(|comment| {
                    let mut comment = comment.clone();
                    let at = comment["at_place"].as_str().map(str::to_owned);
                    if let Some(path) = &target.path {
                        comment["link"] = json!(link(path, at.as_deref()));
                    }
                    comment
                })
                .collect();
            Ok(json!({"comments":comments}))
        })
    }

    fn versions(&self, args: &Value) -> Result<Value> {
        let path = self.path(args)?;
        locked(&self.app, &path, |doc, _| {
            Ok(json!({"path":path,"link":link(&path, None),
                "current":doc.current().map(|v| &v.id),
                "reviewed":doc.state.reviewed,"versions":doc.state.versions}))
        })
    }

    fn run(&self, args: &Value) -> Result<Value> {
        match required(args, "op")? {
            "read" => self.read(args),
            "search" => self.search(args),
            "edit" => self.edit(args),
            "create" => self.create(args),
            "image" => self.image(args),
            "check" => self.check(args),
            "simulate" => self.simulate(args),
            "export" => self.export(args),
            "comments" | "reply" => self.comments(args),
            "versions" => self.versions(args),
            "restore" => {
                let path = self.path(args)?;
                let reply = restore(
                    &self.app,
                    &path,
                    None,
                    required(args, "version")?,
                    self.stamp(None),
                    &|| self.current(),
                )?;
                // The restored text has not been read, so places need a read.
                Ok(self.written(&path, &reply, None))
            }
            _ => bail!("Unknown document operation. See help for document."),
        }
    }
}

/// A folder may be walked when it is not Helix's own data.
fn allowed_folder(app: &Service, path: &Path) -> bool {
    helix_worker::check_install_path(path).is_ok()
        && (!path.starts_with(&app.root) || allowed(app, &path.join("file")).is_ok())
}

async fn show(app: &App, r: &Run, args: &Value, cancel: &CancellationToken) -> Result<Value> {
    let at = location(args)?.map(|at| at.to_string());
    let mut request = Map::new();
    request.insert("surface".into(), json!("workspace"));
    request.insert("action".into(), json!("show"));
    let mut out = Map::new();
    if let Some(url) = args["url"].as_str() {
        ensure!(
            args["path"].is_null() && !url.trim().is_empty() && url.len() <= 4096,
            "Choose one path or URL"
        );
        request.insert("url".into(), json!(url));
        out.insert("url".into(), json!(url));
    } else {
        let path = existing(app, Some(&r.cwd), required(args, "path")?)?;
        out.insert("link".into(), json!(link(&path, at.as_deref())));
        request.insert("path".into(), json!(path));
        out.insert("path".into(), json!(path));
    }
    if let Some(at) = at {
        request.insert("at".into(), json!(at));
        out.insert("at".into(), json!(at));
    }
    if let Some(note) = bounded(args, "note", 500)? {
        request.insert("note".into(), json!(note));
    }
    request.insert("thread".into(), json!(r.thread));
    request.insert("owner".into(), json!(r.id));
    let reply = app
        .broker
        .notify(Value::Object(request), SHOW_TIMEOUT, cancel)
        .await;
    ensure!(!cancel.is_cancelled(), "Cancelled");
    let shown = reply
        .as_ref()
        .is_some_and(|v| v["ok"] == true && v["shown"] != false);
    out.insert("shown".into(), json!(shown));
    if let Some(error) = reply.as_ref().and_then(|v| v["error"].as_str()) {
        out.insert("error".into(), json!(clip(error, 500)));
    }
    Ok(Value::Object(out))
}

pub async fn execute(
    app: &App,
    r: &Run,
    id: &str,
    args: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let op = required(&args, "op")?.to_owned();
    if op == "show" {
        return show(app, r, &args, cancel).await;
    }
    if matches!(op.as_str(), "edit" | "create" | "restore" | "export") {
        // The same starting point as a patch, so the Changes panel sees it.
        crate::workspace::baseline(app, r, cancel).await?;
    }
    let call = Call {
        app: app.clone(),
        run: r.clone(),
        cancel: cancel.child_token(),
    };
    // A dropped turn stops the helper too.
    let _guard = call.cancel.clone().drop_guard();
    let mut out = tokio::task::spawn_blocking(move || call.run(&args)).await??;
    if op == "image" {
        sources::screen(app, r, id, &mut out).await?;
    }
    Ok(out)
}

#[tokio::test]
async fn folder_deadline_cancels_and_joins_each_worker() {
    tokio::task::spawn_blocking(|| {
        let stop = CancellationToken::new();
        let finished = AtomicUsize::new(0);
        search_workers(2, &stop, Duration::ZERO, || {
            // Like a PDF helper, stay in the search until its owner cancels.
            tokio::runtime::Handle::current().block_on(async {
                tokio::time::timeout(Duration::from_secs(5), stop.cancelled())
                    .await
                    .expect("The folder deadline did not stop the search");
            });
            finished.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(finished.into_inner(), 2);
    })
    .await
    .unwrap();
}
