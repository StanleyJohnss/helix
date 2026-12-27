//! Bind Gmail calls to the chat’s account and check previous deliveries.
use super::effects::{confirmed, intent};
use crate::{
    App, CancellationToken, Connection, Result, Run, Value, ensure, json, params,
    policy::Authorized, required, s, store::find,
};

fn delivery_key(account: &str, mut args: Value) -> String {
    args["account"] = json!(account);
    helix_gmail::delivery_key(&args)
}

// Block duplicate deliveries across recovery and between a task and its agents,
// including display-name changes.
// A label, draft or message can change again in another mail client. Its old
// outcome stays in history without locking future edits to that mailbox.
fn blocked_mail(db: &Connection, r: &Run, account: &str, args: &Value) -> Result<Option<Value>> {
    let action = s(&args["action"]);
    let delivery = matches!(action, "send" | "reply" | "forward" | "draft_send");
    let key = delivery.then(|| delivery_key(account, args.clone()));
    let mut statement = db.prepare_cached(
        "SELECT id,status,run,request FROM effects WHERE account=?1 COLLATE NOCASE
           AND (status='executing' OR (?2 AND (status='unknown' OR (status='confirmed'
             AND run IN (SELECT id FROM runs WHERE root_run=?3)))))
           AND json_extract(request,'$.action')=?4 ORDER BY rowid DESC",
    )?;
    let mut rows = statement.query(params![account, delivery, r.root_run, action])?;
    while let Some(row) = rows.next()? {
        let previous: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        let same = match &key {
            Some(key) => delivery_key(account, previous) == *key,
            None => previous == *args,
        };
        if same {
            let same_owner = row.get::<_, String>(2)? == r.id;
            let operation = same_owner.then(|| row.get::<_, String>(0)).transpose()?;
            let state: String = row.get(1)?;
            return Ok(Some(
                json!({"operation_id":operation,"state":state,"retry_allowed":false,
                "note":"An earlier action already has a recorded intent. Verify the original outcome before repeating it."}),
            ));
        }
    }
    Ok(None)
}

pub(super) async fn execute(
    app: &App,
    r: &Run,
    id: &str,
    auth: Authorized,
    cancel: &CancellationToken,
) -> Result<Value> {
    let a = auth.into_args();
    let account = app.transaction(|db| {
        r.check_effect(db)?;
        let profiles = app.profiles.lock();
        let mailbox = &profiles["gmail"];
        ensure!(mailbox["connected"] == true, "Connect Gmail in Settings.");
        let current = required(mailbox, "account")?;
        let bound = find(
            db,
            "SELECT gmail FROM runs WHERE thread=? AND gmail IS NOT NULL LIMIT 1",
            [&r.thread],
        )?;
        ensure!(
            bound
                .as_deref()
                .is_none_or(|expected| expected.eq_ignore_ascii_case(current)),
            "Reconnect the Gmail account for this chat or start a new chat."
        );
        db.execute(
            "UPDATE runs SET gmail=? WHERE root_run=? AND gmail IS NULL",
            params![current, r.root_run],
        )?;
        Ok(current.to_owned())
    })?;
    let account = account.as_str();
    let request = a;
    let mutation = helix_gmail::is_mutation(&request);
    if mutation && let Some(previous) = blocked_mail(&app.db.lock(), r, account, &request)? {
        return Ok(previous);
    }
    let begin_write = || {
        app.transaction(|db| {
            ensure!(!cancel.is_cancelled(), "Gmail operation cancelled.");
            // Validate again after the connector's preflight reads and writer lock.
            let profiles = app.profiles.lock();
            ensure!(
                profiles["gmail"]["connected"] == true
                    && s(&profiles["gmail"]["account"]).eq_ignore_ascii_case(account),
                "The connected Gmail account changed."
            );
            ensure!(
                blocked_mail(db, r, account, &request)?.is_none(),
                "A matching Gmail operation was already submitted. Verify its result before retrying."
            );
            intent(db, r, id, account, &request)
        })
    };
    let result = if let Some(g) = &app.gmail {
        g.execute_with_intent(account, id, request.clone(), cancel.clone(), begin_write)
            .await
    } else {
        #[cfg(any(feature = "fixture", test))]
        {
            crate::fixture::mail(account, id, &request, begin_write)
        }
        #[cfg(not(any(feature = "fixture", test)))]
        anyhow::bail!("Gmail unavailable")
    };
    if mutation {
        return confirmed(app, r, id, helix_gmail::write_outcome(&result), result);
    }
    if request["action"] == "reconcile" && result.as_ref().is_ok_and(|v| v["state"] == "sent") {
        app.transaction(|db| {
            db.execute("UPDATE effects SET status='confirmed',confirmation=? WHERE account=? COLLATE NOCASE AND id=? AND status='unknown' AND json_extract(request,'$.action') IN ('send','reply','forward','draft_send')", params![json!({"reconciled":true}).to_string(), account, required(&request, "operation_id")?])?;
            Ok(())
        })?;
    }
    result
}
