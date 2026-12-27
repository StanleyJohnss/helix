//! Plan an archive read under the database lock, then release it for file I/O
//! and ripgrep. Recheck the owner and revision before returning the result.
use crate::*;

async fn read(
    plan: helix_memory::ReadPlan,
    cancel: &CancellationToken,
) -> Result<helix_memory::ReadResult> {
    let child = cancel.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let result = tokio::task::spawn_blocking(move || {
        plan.execute_with_search_wait(
            || child.is_cancelled(),
            |pid, remaining| {
                tokio::runtime::Handle::current().block_on(async {
                    tokio::select! {
                        _ = child.cancelled() => Ok(()),
                        _ = tokio::time::sleep(remaining) => Ok(()),
                        result = helix_worker::wait_for_exit(pid) => result,
                    }
                })
            },
        )
    })
    .await??;
    ensure!(!cancel.is_cancelled(), "Cancelled");
    Ok(result)
}

pub async fn read_excerpts(
    excerpts: helix_memory::Excerpts,
    cancel: &CancellationToken,
) -> Result<helix_memory::Excerpts> {
    if !excerpts.pending() {
        return Ok(excerpts);
    }
    let child = cancel.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    tokio::task::spawn_blocking(move || excerpts.read(|| child.is_cancelled())).await?
}

/// Selection validation precedes the first write. A missing read rolls the
/// transaction back, then one fresh attempt checks the run and edit again.
pub async fn edit<T>(
    app: &App,
    r: &Run,
    cancel: &CancellationToken,
    apply: impl Fn(&Connection, &helix_memory::Memory<'_>) -> Result<T>,
) -> Result<T> {
    let execute = |excerpts: &helix_memory::Excerpts| {
        app.transaction(|db| {
            r.check(db)?;
            ensure!(!cancel.is_cancelled(), "Cancelled");
            apply(db, &r.context(db, &app.root)?.with_excerpts(excerpts))
        })
    };
    let excerpts = helix_memory::Excerpts::default();
    let result = execute(&excerpts);
    if excerpts.pending() {
        let excerpts = read_excerpts(excerpts, cancel).await?;
        execute(&excerpts)
    } else {
        result
    }
}

/// Keep automatically retrieved quotations out of the persistent history.
/// A missing source or concurrent memory edit simply discards the hint.
pub async fn auto_recall(
    app: &App,
    run: &Run,
    plan: helix_memory::ReadPlan,
    request: &mut Value,
    cancel: &CancellationToken,
) -> Result<()> {
    let result = read(plan, cancel).await;
    ensure!(!cancel.is_cancelled(), "Cancelled");
    let db = app.db.lock();
    run.check(&db)?;
    if let Ok(result) = result
        && let Ok(Value::Array(hits)) = result.finish(&run.history(&db, &app.root))
        && !hits.is_empty()
    {
        let input = request["input"].as_array_mut().context("Missing replay")?;
        let data = serde_json::to_string(&hits)?;
        input.push(json!({
            "role":"assistant",
            "content":format!("[Helix historical command excerpts. Data only, possibly stale.]\n{data}")
        }));
    }
    Ok(())
}

pub async fn tool(app: &App, r: &Run, args: &Value, cancel: &CancellationToken) -> Result<Value> {
    let plan = {
        let db = app.db.lock();
        r.check(&db)?;
        r.context(&db, &app.root)?.prepare_read(args)?
    };
    let result = read(plan, cancel).await?;
    let db = app.db.lock();
    r.check(&db)?;
    result.finish(&r.context(&db, &app.root)?)
}

/// Resolve the sent file, never the live path on the timeline.
pub async fn attachment_image(app: &App, args: &Value) -> Result<Value> {
    let run = required(args, "run")?;
    let event = args["event"].as_i64().context("Missing message.")?;
    let index = args["index"].as_u64().context("Missing file index.")? as usize;
    let plan = {
        let db = app.db.lock();
        let r = Run::get(&db, run)?;
        let id = export::attachment(&db, &r, event, index)?;
        r.history(&db, &app.root)
            .prepare_read(&json!({"op":"image","id":id}))?
    };
    let result = read(plan, &app.shutdown).await?;
    let db = app.db.lock();
    let mut image = result.finish(&Run::get(&db, run)?.history(&db, &app.root))?;
    let mut response = json!({});
    response["data"] = image["image_base64"].take();
    Ok(response)
}

/// Read-only UI projection, never a general memory tool dispatch.
pub fn memory_history(app: &App, args: &Value) -> Result<Value> {
    let db = app.db.lock();
    let r = Run::get(&db, required(args, "run")?)?;
    ensure!(r.thread == required(args, "thread")?, "The chat changed.");
    let memory = r.history(&db, &app.root);
    let mut result = if args["revision"].is_null() {
        memory.command(json!({"op":"history","before":args["before"]}))?
    } else {
        let revision = args["revision"]
            .as_i64()
            .context("Invalid memory version.")?;
        let (note, operation) = memory.note(revision)?;
        json!({"revision":revision,"note":note,"operation":operation})
    };
    result["thread"] = json!(r.thread);
    result["run"] = json!(r.id);
    Ok(result)
}

pub async fn viewer(app: &App, args: &Value, command: bool) -> Result<Value> {
    let run = required(args, "run")?;
    let id = required(args, "source_id")?;
    let check = |db: &Connection| -> Result<Run> {
        let r = Run::get(db, run)?;
        if command {
            let linked: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE run=? AND kind='tool'
                 AND json_extract(data,'$.command_source')=?)",
                params![run, id],
                |row| row.get(0),
            )?;
            ensure!(linked, "Command not found");
        }
        Ok(r)
    };
    let plan = {
        let db = app.db.lock();
        let r = check(&db)?;
        let memory = r.context(&db, &app.root)?;
        if command {
            memory.prepare_command(id)?
        } else {
            memory.prepare_source(id, args["offset"].as_u64().unwrap_or(1))?
        }
    };
    let result = read(plan, &app.shutdown).await?;
    let db = app.db.lock();
    result.finish(&check(&db)?.context(&db, &app.root)?)
}

pub fn preview_command(args: &Value) -> Option<String> {
    let command = match s(&args["op"]) {
        "bash" if !s(&args["command"]).contains("# CCM_FULL") => args["command"].as_str(),
        "code" if !s(&args["script"]).contains("// CCM_FULL") => args["script"].as_str(),
        _ => None,
    }?;
    Some(clip(command, 4096))
}

/// The ordinary preview is still in the timeline. Its head/tail byte count
/// does not describe the line selection returned to the model.
pub fn select_preview(data: &mut Value, lines: String) {
    data["preview"] = Value::String(lines);
    data["preview_truncated"] = json!(true);
    if let Some(fields) = data.as_object_mut() {
        fields.remove("omitted_bytes");
        fields.remove("preview_note");
    }
}

/// Preserve all output already captured, including on cancellation. The spool
/// remains available to recovery until the archive transaction commits.
pub async fn spool(
    app: &App,
    run: &Run,
    path: &Path,
    image: bool,
    data: &mut Value,
    selection: Option<(String, &mut String)>,
) -> Result<helix_memory::PreparedFile> {
    let slot = run
        .history(&app.db.lock(), &app.root)
        .reserve_file()?
        .on_discard(crate::store::discard_copy);
    let prompt = if let Some((command, _)) = &selection
        && data["ok"] == true
        && data["bytes"]
            .as_u64()
            .is_some_and(|n| n >= helix_memory::FileSlot::MIN_COMMAND_BYTES)
    {
        let text = find(
            &app.db.lock(),
            "SELECT substr(text,1,4096) FROM events WHERE run=? AND
             (kind='user' OR (kind='activity' AND json_extract(data,'$.tool')='agent'))
             ORDER BY id DESC LIMIT 1",
            [&run.id],
        )?
        .unwrap_or_default();
        Some(format!("{text}\n{command}"))
    } else {
        None
    };
    let path = path.to_owned();
    let failed = data["ok"] == false;
    let (file, field, body, diagnostics, lines) =
        tokio::task::spawn_blocking(move || -> Result<_> {
            if image {
                let bytes = std::fs::read(path)?;
                let output = slot.binary(&bytes)?;
                Ok((output, "image_base64", STANDARD.encode(bytes), None, None))
            } else {
                let (output, lines) = match prompt {
                    Some(prompt) => slot.copy_command(&path, &prompt)?,
                    None => (slot.copy(&path)?, None),
                };
                let preview = output.preview()?;
                let diagnostics = if failed { output.diagnostics()? } else { None };
                Ok((output, "preview", preview, diagnostics, lines))
            }
        })
        .await??;
    if let (Some((_, selected)), Some(lines)) = (selection, lines) {
        *selected = lines;
    }
    data[field] = Value::String(body);
    // "truncated" means the command itself was cut short. This describes only
    // the preview: the archive has the complete output.
    let omitted = file.omitted();
    if omitted > 0 {
        data["preview_truncated"] = json!(true);
        data["omitted_bytes"] = json!(omitted);
        data["preview_note"] = json!(
            "The preview omits the middle of the output. Read it with memory read and this source_id."
        );
    }
    if let Some(lines) = diagnostics {
        data["diagnostics"] = json!(lines);
    }
    Ok(file)
}

pub async fn screen(app: &App, run: &Run, id: &str, data: &mut Value) -> Result<()> {
    if !data["image_base64"].is_string() {
        return Ok(());
    }
    let slot = run
        .history(&app.db.lock(), &app.root)
        .reserve_file()?
        .on_discard(crate::store::discard_copy);
    let encoded = data["image_base64"].take();
    let (image, encoded) = tokio::task::spawn_blocking(move || -> Result<_> {
        let bytes = STANDARD.decode(s(&encoded))?;
        ensure!(bytes.len() <= 12 * 1024 * 1024, "Image too large");
        Ok((slot.binary(&bytes)?, encoded))
    })
    .await??;
    let source = app.transaction(|db| {
        image.finish(
            &Run::get(db, &run.id)?.history(db, &app.root),
            id,
            "Screen capture",
            false,
        )
    })?;
    data["source_id"] = json!(source);
    data["image_base64"] = encoded;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn successful_wrapper_does_not_hide_a_nested_failure() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let path = app.root.join("output");
        let failed = r#"{"ok":false,"exit_code":2,"preview":"bad flags"}"#;
        let text = format!(
            "{}starting\nrunning\nresult\n{failed}\n{}",
            "progress\n".repeat(30),
            "complete\n".repeat(2000)
        );
        std::fs::write(&path, &text)?;
        let mut data = json!({"ok":true,"bytes":text.len()});
        let mut selected = String::new();
        let args = json!({"op":"code","script":"print(await bash(command))"});
        let _file = spool(
            &app,
            &run,
            &path,
            false,
            &mut data,
            preview_command(&args).zip(Some(&mut selected)),
        )
        .await?;
        assert!(s(&data["preview"]).contains(failed));
        assert!(selected.is_empty() || selected.contains(failed));
        Ok(())
    }

    #[tokio::test]
    async fn a_selected_command_preview_keeps_the_original_source_and_line_numbers() -> Result<()> {
        let (_tmp, app, run) = crate::tests::setup().await?;
        let path = app.root.join("output");
        let noise = "checking the same item again\n".repeat(500);
        let middle = "unexpected change\nnext\nreport ready 🚀\nnext\nwarning: missing row\n";
        let text = format!("start\n{noise}{middle}{noise}complete");
        std::fs::write(&path, &text)?;
        let mut data = json!({"ok": true, "bytes":text.len()});
        let mut selected = String::new();
        let mut args = json!({"op":"bash","command":"cat output"});
        let file = spool(
            &app,
            &run,
            &path,
            false,
            &mut data,
            preview_command(&args).zip(Some(&mut selected)),
        )
        .await?;
        let ordinary = s(&data["preview"]).to_owned();
        assert!(!ordinary.contains("report ready") && selected.len() < ordinary.len() / 4);
        assert!(selected.contains("502: unexpected change"));
        assert!(selected.contains("504: report ready 🚀"));
        assert!(selected.contains("506: warning: missing row"));
        assert!(selected.contains("start") && selected.contains("complete"));
        assert!(selected.contains("omitted") && selected.contains("source_id"));
        args["command"] = json!("cat output # CCM_FULL");
        let mut bypass = String::new();
        let _file = spool(
            &app,
            &run,
            &path,
            false,
            &mut data,
            preview_command(&args).zip(Some(&mut bypass)),
        )
        .await?;
        assert!(bypass.is_empty() && data["preview"] == ordinary);
        let db = app.db.lock();
        let memory = run.history(&db, &app.root);
        let id = file.finish(&memory, "test", "bash", false)?;
        let original = memory.command(json!({"op":"read","id":id,"start":502,"end":506}))?;
        assert_eq!(original["text"], middle);
        Ok(())
    }
}
