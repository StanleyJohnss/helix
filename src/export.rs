//! One chat as a file to keep or share. It holds what was said: messages,
//! answers, replies and their sources. Reasoning summaries, tool calls, command
//! output, account names and file paths on this Mac stay in Helix.
use crate::*;

struct Upload {
    id: String,
    key: String,
    name: String,
}

/// An archived file and the attachment entry that will link to it.
struct Copy {
    message: usize,
    file: usize,
    name: String,
    plan: helix_memory::CopyPlan,
}

/// Build the export in a private folder. The interface moves it to the place
/// the user chose, which only the interface has permission to write to.
pub async fn chat(app: &App, args: &Value) -> Result<Value> {
    let thread = required(args, "thread")?.to_owned();
    let name = required(args, "name")?.to_owned();
    let folder = args["attachments"].as_str().map(str::to_owned);
    for name in [Some(&name), folder.as_ref()].into_iter().flatten() {
        ensure!(
            Path::new(name)
                .file_name()
                .is_some_and(|n| n == name.as_str()),
            "Choose another file name."
        );
    }
    let markdown = match required(args, "format")? {
        "markdown" => true,
        "json" => false,
        _ => bail!("Choose Markdown or JSON."),
    };
    let parent = app.root.join("exports");
    let (mut chat, copies) = {
        let db = app.db.lock();
        read(&db, &app.root, &thread, folder.is_some())?
    };
    let (cancel, started) = (app.shutdown.clone(), now());
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&parent)?;
        sweep(&parent);
        let staging = tempfile::Builder::new()
            .prefix("chat-")
            .tempdir_in(&parent)?;
        if let Some(folder) = folder.as_ref().filter(|_| !copies.is_empty()) {
            let place = staging.path().join(folder);
            std::fs::create_dir(&place)?;
            for copy in copies {
                let (saved, mut out) = create(&place, &copy.name)?;
                copy.plan
                    .write(&mut out, || cancel.is_cancelled())
                    .with_context(|| format!("Could not export the attachment {saved}."))?;
                chat["messages"][copy.message]["attachments"][copy.file]["file"] =
                    json!(format!("{folder}/{saved}"));
            }
        }
        let (file, text) = if markdown {
            (format!("{name}.md"), render(&chat))
        } else {
            chat["exported"] = json!(time(started));
            (format!("{name}.json"), serde_json::to_string_pretty(&chat)?)
        };
        std::fs::write(staging.path().join(&file), text)?;
        let folder = folder.filter(|name| staging.path().join(name).is_dir());
        Ok(json!({"path":staging.keep(),"file":file,"attachments":folder}))
    })
    .await?
}

/// The disk decides which names are the same, whatever their case or accents.
fn create(folder: &Path, name: &str) -> Result<(String, std::fs::File)> {
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut saved = name.to_owned();
    let mut number = 2;
    loop {
        match std::fs::File::create_new(folder.join(&saved)) {
            Ok(file) => return Ok((saved, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                saved = format!("{stem} {number}{extension}");
                number += 1;
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Could not export the attachment {name}."));
            }
        }
    }
}

/// Exports the interface never collected.
pub fn sweep(parent: &Path) {
    let old = Duration::from_secs(24 * 60 * 60);
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|m| m.modified()).ok();
        if age
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > old)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn read(
    db: &Connection,
    root: &Path,
    thread: &str,
    attachments: bool,
) -> Result<(Value, Vec<Copy>)> {
    let title = one(
        db,
        "SELECT json_quote(title) FROM threads WHERE id=?",
        [thread],
    )
    .context("This chat no longer exists.")?;
    let events = rows(
        db,
        "SELECT json_object('run',e.run,'at',e.at,'kind',e.kind,'text',e.text,'data',json(e.data))
         FROM events e JOIN runs r ON r.id=e.run
         WHERE r.thread=? AND r.parent IS NULL
           AND e.kind IN ('user','answer','assistant','ask','artifact')
           -- Text still arriving may turn out to be a progress message.
           AND NOT (r.status IN ('ready','running','paused','waiting')
                    AND coalesce(json_extract(e.data,'$.streaming'),0))
         ORDER BY e.id",
        [thread],
    )?;
    let mut uploads: HashMap<String, Vec<Upload>> = HashMap::new();
    let mut copies = vec![];
    let mut messages = vec![];
    for event in &events {
        let (kind, data, run) = (s(&event["kind"]), &event["data"], s(&event["run"]));
        let sent = data["sent_at"]
            .as_i64()
            .filter(|at| *at > 0)
            .or_else(|| event["at"].as_i64());
        let mut message = json!({"at":time(sent.unwrap_or_default()),"text":event["text"]});
        message["role"] = json!(match kind {
            "user" | "answer" => "user",
            "assistant" => "assistant",
            other => other,
        });
        if kind == "ask" {
            // An approval has no wording of its own beyond the event.
            let items = find(
                db,
                "SELECT items FROM questions WHERE id=?",
                [s(&data["question"])],
            )?;
            let items: Value = items.map_or(Ok(Value::Null), |v| serde_json::from_str(&v))?;
            let titles: Vec<_> = items
                .as_array()
                .into_iter()
                .flatten()
                .map(|q| s(&q["title"]))
                .collect();
            if !titles.is_empty() {
                message["text"] = json!(titles.join("\n"));
            }
        }
        let sources: Vec<_> = data["citations"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| json!({"title":c["title"],"url":c["url"]}))
            .fold(vec![], |mut list, source| {
                if !list.contains(&source) {
                    list.push(source);
                }
                list
            });
        if !sources.is_empty() {
            message["sources"] = json!(sources);
        }
        let selected: Vec<_> = data["context"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                json!({"title":documents::context::title(item),"at":item["at"],
                "quote":item["quote"],"comment":item["comment"]})
            })
            .collect();
        if !selected.is_empty() {
            message["selected"] = json!(selected);
        }
        let mut files = vec![];
        for (index, name) in data["files"].as_array().into_iter().flatten().enumerate() {
            let file = json!({"name":name});
            if attachments {
                if !uploads.contains_key(run) {
                    uploads.insert(run.into(), archived(db, &Run::get(db, run)?)?);
                }
                if let Some(id) = find_copy(db, &uploads[run], data, index, s(name))? {
                    copies.push(Copy {
                        message: messages.len(),
                        file: index,
                        name: s(name).into(),
                        plan: Run::get(db, run)?.history(db, root).prepare_copy(&id)?,
                    });
                }
            }
            files.push(file);
        }
        if !files.is_empty() {
            message["attachments"] = json!(files);
        }
        messages.push(message);
    }
    Ok((
        json!({"format":"helix-chat","version":1,"title":title,"messages":messages}),
        copies,
    ))
}

/// Look up a single timeline attachment by its position among all files.
pub fn attachment(db: &Connection, run: &Run, event: i64, index: usize) -> Result<String> {
    let data = one(
        db,
        "SELECT data FROM events WHERE run=? AND id=? AND kind='user'",
        params![run.id, event],
    )?;
    let name = data["files"][index]
        .as_str()
        .context("Unknown attachment.")?;
    find_copy(db, &archived(db, run)?, &data, index, name)?
        .context("No archived copy of this attachment.")
}

/// Files as they were sent, oldest first. Folders have no copy.
fn archived(db: &Connection, run: &Run) -> Result<Vec<Upload>> {
    Ok(db
        .prepare_cached(
            "SELECT id,event_key,label FROM memory_blocks
             WHERE project=? AND thread=? AND run=? AND kind='file'
               AND (event_key LIKE 'upload:%' OR event_key GLOB 'file:[0-9]*')
             ORDER BY seq",
        )?
        .query_map([&run.project, &run.thread, &run.id], |row| {
            Ok(Upload {
                id: row.get(0)?,
                key: row.get(1)?,
                name: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// The archived copy of one attachment. The key names the message it came with.
fn find_copy(
    db: &Connection,
    uploads: &[Upload],
    data: &Value,
    index: usize,
    name: &str,
) -> Result<Option<String>> {
    let owner = if let Some(source) = data["source_id"].as_str() {
        find(
            db,
            "SELECT event_key FROM memory_blocks WHERE id=?",
            [source],
        )?
    } else if let Some(source) = data["source"].as_str() {
        Some(format!("signal:{source}"))
    } else if data["correction"] == true {
        // Older corrections do not name their copy. Never guess between two.
        let mut same = uploads.iter().filter(|upload| upload.name == name);
        let only = same.next().filter(|_| same.next().is_none());
        return Ok(only.map(|upload| upload.id.clone()));
    } else {
        None
    };
    let Some(owner) = owner else { return Ok(None) };
    let key = format!("upload:{owner}:{index}");
    // Runs created before follow-ups used file:N for the initial message.
    let legacy = format!("file:{index}");
    Ok(uploads
        .iter()
        .find(|upload| upload.key == key || (owner == "initial" && upload.key == legacy))
        .map(|upload| upload.id.clone()))
}

/// Characters that end a Markdown link or mean something else in a URL.
fn escape(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            '%' | '#' | '?' | '<' | '>' | '\\' | ' ' => format!("%{:02X}", c as u32),
            c if c.is_control() => format!("%{:02X}", c as u32),
            c => c.into(),
        })
        .collect()
}

fn time(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn render(chat: &Value) -> String {
    let line = |v: &Value| s(v).replace(['\n', '\r'], " ");
    let label = |v: &Value| line(v).replace('[', "\\[").replace(']', "\\]");
    let mut out = format!("# {}\n", line(&chat["title"]));
    for message in chat["messages"].as_array().into_iter().flatten() {
        let who = match s(&message["role"]) {
            "user" => "You",
            "assistant" => "Helix",
            "ask" => "Helix asked",
            "artifact" => "Interactive view",
            _ => continue,
        };
        let at = chrono::DateTime::parse_from_rfc3339(s(&message["at"]))
            .map(|at| {
                at.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        out.push_str(&format!("\n## {who} · {at}\n"));
        let text = s(&message["text"]).trim();
        if !text.is_empty() {
            out.push_str(&format!("\n{text}\n"));
        }
        for item in message["selected"].as_array().into_iter().flatten() {
            let place = item["at"]
                .as_str()
                .map(|at| format!(", {at}"))
                .unwrap_or_default();
            out.push_str(&format!("\nSelected: {}{place}\n", line(&item["title"])));
            if let Some(quote) = item["quote"].as_str() {
                out.push('\n');
                quote
                    .lines()
                    .for_each(|text| out.push_str(&format!("> {text}\n")));
            }
            if let Some(comment) = item["comment"].as_str() {
                out.push_str(&format!("\n{comment}\n"));
            }
        }
        let mut list = |title: &str, items: &Value, link: &str, name: &str| {
            let Some(items) = items.as_array() else {
                return;
            };
            out.push_str(&format!("\n{title}:\n\n"));
            for item in items {
                match item[link].as_str() {
                    // Web addresses are encoded already.
                    Some(path) if link == "file" => {
                        out.push_str(&format!("- [{}](<{}>)\n", label(&item[name]), escape(path)))
                    }
                    Some(link) => out.push_str(&format!("- [{}](<{link}>)\n", label(&item[name]))),
                    None => out.push_str(&format!("- {}\n", line(&item[name]))),
                }
            }
        };
        list("Attachments", &message["attachments"], "file", "name");
        list("Sources", &message["sources"], "url", "title");
    }
    out
}
