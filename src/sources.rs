//! Plan an archive read under the database lock, then release it for file I/O
//! and ripgrep. Recheck the owner and revision before returning the result.
use crate::*;

async fn read(
    plan: helix_memory::ReadPlan,
    cancel: &CancellationToken,
) -> Result<helix_memory::ReadResult> {
    let child = cancel.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let result =
        tokio::task::spawn_blocking(move || plan.execute(|| child.is_cancelled())).await??;
    ensure!(!cancel.is_cancelled(), "Cancelled");
    Ok(result)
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
        json!({"revision":revision,"note":memory.note(revision)?})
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

/// Preserve all output already captured, including on cancellation. The spool
/// remains available to recovery until the archive transaction commits.
pub async fn spool(
    app: &App,
    run: &Run,
    path: &Path,
    image: bool,
    data: &mut Value,
) -> Result<helix_memory::PreparedFile> {
    let slot = run.history(&app.db.lock(), &app.root).reserve_file()?;
    let path = path.to_owned();
    let failed = data["ok"] == false;
    let (file, field, body, diagnostics) = tokio::task::spawn_blocking(move || -> Result<_> {
        if image {
            let bytes = std::fs::read(path)?;
            let output = slot.binary(&bytes)?;
            Ok((output, "image_base64", STANDARD.encode(bytes), None))
        } else {
            let output = slot.copy(&path)?;
            let preview = output.preview()?;
            let diagnostics = if failed { output.diagnostics()? } else { None };
            Ok((output, "preview", preview, diagnostics))
        }
    })
    .await??;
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
    let slot = run.history(&app.db.lock(), &app.root).reserve_file()?;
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
