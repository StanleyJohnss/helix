//! One chat as a file to keep or share. It holds what was said: messages,
//! answers, replies and their sources. Reasoning summaries, tool calls, command
//! output, account names and file paths on this Mac stay in Helix.
use crate::*;
use rusqlite::OptionalExtension;
use std::collections::HashSet;

struct Upload {
    id: String,
    key: String,
    name: String,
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
        read(&db, &app.root, &thread, folder.as_deref())?
    };
    let (cancel, started) = (app.shutdown.clone(), now());
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&parent)?;
        sweep(&parent);
        let staging = tempfile::Builder::new()
            .prefix("chat-")
            .tempdir_in(&parent)?;
        if let Some(folder) = folder.as_ref().filter(|_| !copies.is_empty()) {
            let folder = staging.path().join(folder);
            std::fs::create_dir(&folder)?;
            for (file, copy) in copies {
                let mut out = std::fs::File::create_new(folder.join(&file))?;
                copy.write(&mut out, || cancel.is_cancelled())
                    .with_context(|| format!("Could not export the attachment {file}."))?;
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

/// Exports the interface never collected.
fn sweep(parent: &Path) {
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
    folder: Option<&str>,
) -> Result<(Value, Vec<(String, helix_memory::CopyPlan)>)> {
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
           AND e.kind IN ('user','answer','assistant','ask','artifact','error') ORDER BY e.id",
        [thread],
    )?;
    let mut uploads: HashMap<String, Vec<Upload>> = HashMap::new();
    let (mut used, mut copies) = (HashSet::new(), vec![]);
    let mut messages = vec![];
    for event in &events {
        let (kind, data, run) = (s(&event["kind"]), &event["data"], s(&event["run"]));
        let mut message =
            json!({"at":time(event["at"].as_i64().unwrap_or_default()),"text":event["text"]});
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
            let mut file = json!({"name":name});
            if let Some(folder) = folder {
                if !uploads.contains_key(run) {
                    uploads.insert(run.into(), archived(db, run)?);
                }
                let owner = key(db, s(&data["source_id"]))?;
                if let Some(id) = claim(uploads.get_mut(run).unwrap(), owner, index, s(name)) {
                    let saved = unique(s(name), &mut used);
                    file["file"] = json!(format!("{folder}/{saved}"));
                    copies.push((
                        saved,
                        Run::get(db, run)?.history(db, root).prepare_copy(&id)?,
                    ));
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

/// Files as they were sent, oldest first. Folders have no copy.
fn archived(db: &Connection, run: &str) -> Result<Vec<Upload>> {
    Ok(db
        .prepare_cached(
            "SELECT id,event_key,label FROM memory_blocks
             WHERE run=? AND kind='file' AND event_key LIKE 'upload:%' ORDER BY seq",
        )?
        .query_map([run], |row| {
            Ok(Upload {
                id: row.get(0)?,
                key: row.get(1)?,
                name: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn key(db: &Connection, source: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT event_key FROM memory_blocks WHERE id=?",
            [source],
            |row| row.get(0),
        )
        .optional()?)
}

/// A message sent while Helix worked does not name its archived copy. Its
/// files follow in the same order, so take the first one of that name.
fn claim(
    uploads: &mut Vec<Upload>,
    owner: Option<String>,
    index: usize,
    name: &str,
) -> Option<String> {
    let position = match owner {
        Some(owner) => {
            let key = format!("upload:{owner}:{index}");
            uploads.iter().position(|upload| upload.key == key)
        }
        None => uploads.iter().position(|upload| upload.name == name),
    }?;
    Some(uploads.remove(position).id)
}

fn unique(name: &str, used: &mut HashSet<String>) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut result = name.to_owned();
    let mut number = 2;
    // The default macOS volume ignores case.
    while !used.insert(result.to_lowercase()) {
        result = format!("{stem} {number}{extension}");
        number += 1;
    }
    result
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
            _ => "Error",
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
                    // Angle brackets allow spaces in a link.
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn export(app: &App, run: &Run, format: &str) -> Result<(String, PathBuf)> {
        let args =
            json!({"thread":run.thread,"name":"My chat","format":format,"attachments":"My files"});
        let result = commands::handle(app, "chat.export", &args, &uuid()).await?;
        let path = PathBuf::from(s(&result["path"]));
        Ok((
            std::fs::read_to_string(path.join(s(&result["file"])))?,
            path,
        ))
    }

    #[tokio::test]
    async fn an_export_holds_the_words_and_files_but_not_the_work() -> Result<()> {
        let (tmp, app, run) = crate::tests::setup().await?;
        // The service refuses attachments from its own folder.
        let outside = tempfile::tempdir()?;
        let mut sent = vec![];
        for (folder, body) in [("a", "first"), ("b", "second"), ("c", "third")] {
            let path = outside
                .path()
                .canonicalize()?
                .join(folder)
                .join("notes.txt");
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, body)?;
            sent.push(path);
        }
        let one = uploads::capture(&app.root, &run.cwd, &json!({"files":[sent[0],sent[1]]}))?;
        let two = uploads::capture(&app.root, &run.cwd, &json!({"files":[sent[2]]}))?;
        app.transaction(|db| {
            let source =
                uploads::record(&run, db, &app.root, "both", "Compare [these]", &one, &[])?;
            event(
                db,
                &run.id,
                "user",
                "Compare [these]",
                json!({"source_id":source,"files":["notes.txt","notes.txt"],"paths":sent[..2]}),
            )?;
            // Sent while Helix worked: the event does not name its archived copy.
            event(
                db,
                &run.id,
                "user",
                "",
                json!({"correction":true,"files":["notes.txt"],"paths":[sent[2]]}),
            )?;
            uploads::record(&run, db, &app.root, "signal:x", "", &two, &[])?;
            event(db, &run.id, "summary", "private thoughts", json!({}))?;
            event(
                db,
                &run.id,
                "tool",
                "SECRET=1",
                json!({"tool":"workspace","command":"SECRET=1"}),
            )?;
            let source =
                json!({"title":"IANA","url":"https://iana.org","start_index":0,"end_index":1});
            event(
                db,
                &run.id,
                "assistant",
                "They differ.",
                json!({"citations":[source,source]}),
            )
        })?;

        let (text, folder) = export(&app, &run, "markdown").await?;
        assert!(text.contains("Compare [these]") && text.contains("They differ."));
        assert_eq!(text.matches("[IANA](<https://iana.org>)").count(), 1);
        for (name, body) in [
            ("notes.txt", "first"),
            ("notes 2.txt", "second"),
            ("notes 3.txt", "third"),
        ] {
            assert!(text.contains(&format!("(<My files/{name}>)")), "{text}");
            assert_eq!(
                std::fs::read_to_string(folder.join("My files").join(name))?,
                body
            );
        }
        let (data, _) = export(&app, &run, "json").await?;
        for hidden in [
            "private thoughts",
            "SECRET",
            &run.account,
            tmp.path().to_str().unwrap(),
            outside.path().to_str().unwrap(),
        ] {
            assert!(!text.contains(hidden) && !data.contains(hidden), "{hidden}");
        }
        let data: Value = serde_json::from_str(&data)?;
        let last = data["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(
            (&last["role"], &last["text"]),
            (&json!("assistant"), &json!("They differ."))
        );

        let args = json!({"thread":run.thread,"name":"../chat","format":"json"});
        assert!(
            commands::handle(&app, "chat.export", &args, &uuid())
                .await
                .is_err()
        );
        Ok(())
    }
}
