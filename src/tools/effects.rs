//! Durable action receipts shared by screen input, Gmail and schedules.
use crate::{
    App, Connection, Context, Result, Run, Value, calendar, event_once, json, now, params,
    policy::Authorized, required, triggers,
};
use helix_gmail::WriteOutcome;

pub(crate) fn intent(
    db: &Connection,
    r: &Run,
    id: &str,
    account: &str,
    request: &Value,
) -> Result<()> {
    r.check_effect(db)?;
    db.execute(
        "INSERT INTO effects(id,run,revision,account,request,status) VALUES(?,?,?,?,?,'executing')",
        params![id, r.id, r.revision, account, request.to_string()],
    )?;
    Ok(())
}

pub(super) fn confirmed(
    app: &App,
    r: &Run,
    id: &str,
    outcome: WriteOutcome,
    result: Result<Value>,
) -> Result<Value> {
    let status = match outcome {
        WriteOutcome::NotStarted => return result,
        WriteOutcome::Confirmed => "confirmed",
        WriteOutcome::Rejected => "rejected",
        WriteOutcome::Partial => "partial",
        WriteOutcome::Unknown => "unknown",
    };
    let uncertain = app.transaction(|db| {
        let confirmation = result.as_ref().ok().map(|v| {
            json!({"id":v["id"],"thread_id":v["thread_id"],"ok":v["ok"],"partial":v["partial"]})
                .to_string()
        });
        let changed = db.execute(
            "UPDATE effects SET status=?,confirmation=? WHERE id=? AND run=? AND revision=?
             AND status IN ('executing','unknown')",
            params![status, confirmation, id, r.id, r.revision],
        )?;
        // An interrupted input may still have been queued locally. Without
        // dispatch there is no external action to investigate.
        if changed == 0 || outcome != WriteOutcome::Unknown {
            return Ok(false);
        }
        event_once(
            db,
            &r.id,
            "error",
            "Outcome unknown. Check the external result before retrying.",
            json!({"operation_id":id}),
            Some(&format!("unknown:{id}")),
        )?;
        Ok(true)
    })?;
    if uncertain {
        return result
            .with_context(|| {
                format!("Outcome unknown for {id}. Verify the result before retrying.")
            })
            .map_err(|e| anyhow::anyhow!("{e:#}"));
    }
    result
}

// The calendar change, operation ID and receipt commit together.
pub(super) async fn schedule(app: &App, r: &Run, id: &str, auth: Authorized) -> Result<Value> {
    let mut args = auth.into_args();
    match args.get("op").map(Value::as_str) {
        Some(Some("list" | "get")) => {
            let db = app.db.lock();
            r.check(&db)?;
            args["account"] = json!(r.account);
            if args["op"] == "get" {
                return helix_calendar::command(&db, "get", args, now());
            }
            let mut list = helix_calendar::command(&db, "list", args, now())?;
            for task in list.as_array_mut().context("Missing schedule list")? {
                task.as_object_mut()
                    .context("Invalid schedule")?
                    .retain(|key, _| {
                        matches!(
                            key.as_str(),
                            "id" | "project"
                                | "title"
                                | "status"
                                | "next_due"
                                | "zone"
                                | "repeat"
                                | "trigger"
                        )
                    });
            }
            return Ok(list);
        }
        None | Some(Some("create")) => {}
        _ => anyhow::bail!("Use schedule list, get or create."),
    }
    let mut request = json!({
        "title":required(&args,"title")?,"prompt":required(&args,"prompt")?,
        "wake":args["wake"]==true,"mode":r.mode,"model":r.model,"effort":r.effort,
        "project":if r.standalone() { calendar::TASK_FOLDER } else { &r.project },
        "account":r.account,"gmail":r.gmail
    });
    if args["trigger"].is_null() {
        for key in ["zone", "time", "date", "repeat"] {
            request[key] = json!(required(&args, key)?);
        }
    } else {
        request["trigger"] = args["trigger"].clone();
        if r.gmail.is_none() {
            request["gmail"] = json!(triggers::mailbox(app));
        }
        triggers::resolve(app, &mut request).await?;
    }
    let result = app.transaction(|db| {
        r.check_effect(db)?;
        calendar::check_mode(app, db, "create", &request)?;
        intent(db, r, id, &r.account, &request)?;
        let task = helix_calendar::command(db, "create", request, now())?;
        db.execute(
            "UPDATE effects SET status='confirmed',confirmation=? WHERE id=?",
            params![json!({"schedule":task["id"]}).to_string(), id],
        )?;
        let mut receipt =
            json!({"schedule":task["id"],"next_due":task["next_due"],"zone":task["zone"]});
        if !task["trigger"].is_null() {
            receipt["trigger"] = task["trigger"].clone();
        }
        Ok(receipt)
    })?;
    app.schedule.notify_one();
    app.triggers.notify();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CancellationToken, tools, uuid};

    #[tokio::test]
    async fn schedule_reads_require_no_creation_fields_or_side_effects() -> Result<()> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let cancel = CancellationToken::new();
        let read = async |args| tools::execute(&app, &r, &uuid(), "schedule", args, &cancel).await;
        let task = helix_calendar::command(
            &app.db.lock(),
            "create",
            json!({
                "title":"Monday","prompt":"Prepare the report","date":"2039-01-03",
                "time":"09:00","zone":"UTC","repeat":"weekly","account":r.account,"project":r.project
            }),
            now(),
        )?;
        let list = read(json!({"op":"list"})).await?;
        assert_eq!(list[0]["id"], task["id"]);
        assert!(list[0].get("prompt").is_none());
        assert_eq!(
            read(json!({"op":"get","id":task["id"]})).await?["prompt"],
            task["prompt"]
        );
        let mut invalid = task.clone();
        invalid["op"] = json!("remove");
        assert!(read(invalid).await.is_err());
        assert!(!app.db.lock().prepare("SELECT 1 FROM effects")?.exists([])?);
        Ok(())
    }
}
