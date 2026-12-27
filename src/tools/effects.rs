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
    let args = auth.into_args();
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
