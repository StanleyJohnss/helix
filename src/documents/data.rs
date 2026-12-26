//! Data Studio reads windows directly from the chosen file. It neither imports
//! its contents into document history nor changes the model's tool schema.
use super::*;
use helix_data::Studio;

const IDLE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Data {
    studio: Studio,
    active: Mutex<HashMap<String, CancellationToken>>,
    evicting: Mutex<bool>,
}

/// Dropping the outer future (including a disconnected socket) stops the
/// blocking worker even if the UI had no opportunity to send a cancel command.
struct Active<'a> {
    data: &'a Data,
    id: String,
    cancel: CancellationToken,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.data.active.lock().remove(&self.id);
    }
}

fn evict_after_idle(app: &App) {
    let mut evicting = app.documents.data.evicting.lock();
    if *evicting {
        return;
    }
    *evicting = true;
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(IDLE).await;
            let Some(app) = weak.upgrade() else { break };
            let data = &app.documents.data;
            let mut evicting = data.evicting.lock();
            if data.studio.evict_idle(IDLE) && data.active.lock().is_empty() {
                *evicting = false;
                break;
            }
        }
    });
}

pub async fn command(app: &App, op: &str, args: Value) -> Result<Value> {
    let data = &app.documents.data;
    if op == "data_cancel" {
        let id = required(&args, "request")?;
        let active = data.active.lock();
        if let Some(cancel) = active.get(id) {
            cancel.cancel();
        }
        return Ok(json!({"cancelled":active.contains_key(id)}));
    }
    if op == "data_close" {
        let app = app.clone();
        return tokio::task::spawn_blocking(move || {
            let path = resolve(&app, None, required(&args, "path")?)?;
            app.documents.data.studio.close(&path);
            Ok(json!({}))
        })
        .await?;
    }
    let id = args["request"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(uuid);
    let cancel = app.shutdown.child_token();
    {
        let mut active = data.active.lock();
        ensure!(
            !active.contains_key(&id),
            "This data query is already running."
        );
        active.insert(id.clone(), cancel.clone());
    }
    let _active = Active {
        data,
        id,
        cancel: cancel.clone(),
    };
    evict_after_idle(app);
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let path = existing(&app, None, required(&args, "path")?)?;
        let opening = args["open"] == true;
        let sql = args["sql"].is_string();
        let mut page =
            app.documents
                .data
                .studio
                .page(&path, serde_json::from_value(args)?, &cancel)?;
        if sql {
            // A service restart drops any materialized result, even if the
            // source file itself and the next per-process query ID match.
            page.revision.push_str(&format!(":{}", app.instance));
        }
        if opening {
            // Only update Recent. A previous CSV edit, review baseline, or
            // pending recovery belongs to the existing editor.
            store::with(&app, &store::path_id(&path), |doc| {
                doc.state.seen = now();
                doc.state.path = Some(path.to_string_lossy().into_owned());
                doc.state.kind.get_or_insert(match page.format {
                    "csv" | "tsv" => Kind::Csv,
                    "jsonl" | "log" => Kind::Text,
                    _ => Kind::Other,
                });
                doc.save()
            })?;
        }
        Ok(serde_json::to_value(page)?)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::setup;

    #[tokio::test]
    async fn opening_a_table_records_recent_but_leaves_edit_history_alone() -> Result<()> {
        let (_home, app, _) = setup().await?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().canonicalize()?.join("table.csv");
        fs::write(&path, "name,value\nАнна,2\n")?;
        let args = json!({"path":path,"open":true,"request":"preview","preview":true});
        let result = super::command(&app, "data", args.clone()).await?;
        assert_eq!(result["rows"][0][0], "Анна");
        assert_eq!(recent(&app)?["documents"][0]["path"], json!(path));
        let history = store::folder(&app.root, &store::path_id(&path));
        assert!(!history.join("blobs").exists());
        let first = open(&app, &args)?;
        fs::write(&path, "name,value\nPeter,4\n")?;
        let current = super::command(&app, "data", args.clone()).await?;
        assert_eq!(current["rows"][0][0], "Peter");
        let state = store::Doc::load(&app.documents, history)?.state;
        assert_eq!(json!(state.versions), first["versions"]);
        assert_eq!(open(&app, &args)?["versions"].as_array().unwrap().len(), 2);
        assert!(
            super::command(
                &app,
                "data",
                json!({"path":app.root.join("history.sqlite3")})
            )
            .await
            .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_a_query_frees_its_request_id_and_preserves_other_reads() -> Result<()> {
        let (_home, app, _) = setup().await?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("empty.db");
        Connection::open(&path)?;
        let args = json!({"path":path,"request":"test","sql":
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n) SELECT sum(x) FROM n"});
        let mut query = Box::pin(super::command(&app, "data", args));
        tokio::select! {
            biased;
            result = &mut query => panic!("Unexpected early result: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        let stopped = super::command(&app, "data_cancel", json!({"request":"test"})).await?;
        assert_eq!(stopped["cancelled"], true);
        assert_eq!(
            query.await.unwrap_err().to_string(),
            "Data query cancelled."
        );
        let result = super::command(
            &app,
            "data",
            json!({"path":path,"request":"test","sql":"SELECT 42"}),
        )
        .await?;
        assert_eq!(result["rows"][0][0], "42");
        super::command(&app, "data_close", json!({"path":path})).await?;
        assert!(app.documents.data.studio.evict_idle(IDLE));
        Ok(())
    }
}
