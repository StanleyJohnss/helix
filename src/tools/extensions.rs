//! Run the extension in its task session and archive any MCP diagnostics.
use crate::{
    App, CancellationToken, Result, Run, Value, clip, json, policy::Authorized, s, workspace,
};
use std::fs;

pub(super) async fn execute(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
) -> Result<Value> {
    if matches!(s(&auth.args()["op"]), "tools" | "schema" | "call") {
        workspace::baseline(app, r, cancel).await?;
    }
    let sessions = {
        let db = app.db.lock();
        r.check_effect(&db)?;
        app.extensions
            .lock()
            .for_run_with_home(&r.id, &app.root, &r.cwd, &app.home)
    };
    let spool = app.root.join("spool");
    fs::create_dir_all(&spool)?;
    let path = spool.join(id);
    let slots = if r.job.is_some() {
        &app.background_processes
    } else {
        &app.processes
    };
    let result = sessions
        .execute_signed_in(
            auth.into_args(),
            cancel.clone(),
            &path,
            slots,
            &app.sign_ins,
        )
        .await;
    if !path.exists() {
        return result;
    }
    let mut data =
        result.unwrap_or_else(|e| json!({"error":clip(&e.to_string(),2048),"operation_id":id}));
    let archived = async {
        if path.metadata()?.len() == 0 {
            return Ok(None);
        }
        let slot = r
            .history(&app.db.lock(), &app.root)
            .reserve_file()?
            .on_discard(crate::store::discard_copy);
        let stderr = path.clone();
        let copy = tokio::task::spawn_blocking(move || slot.copy(&stderr)).await??;
        app.transaction(|db| {
            copy.finish(
                &Run::get(db, &r.id)?.history(db, &app.root),
                id,
                "MCP stderr",
                false,
            )
        })
        .map(Some)
    };
    // The call has ended. Losing its log must not hide its result.
    match archived.await {
        Ok(None) => {}
        Ok(Some(source)) => data["source_id"] = json!(source),
        Err::<_, anyhow::Error>(error) => {
            data["stderr_error"] = json!(clip(&error.to_string(), 2048));
        }
    }
    let _ = fs::remove_file(path);
    Ok(data)
}
