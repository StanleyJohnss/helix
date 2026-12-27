use super::{Repeats, drive, enqueue_calls, execute_turn, receive};
use crate::{Service, commands, followups, s, uuid};
use anyhow::Result;
use rusqlite::params;
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn pausing_a_run_interrupts_its_network_backoff() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let cancel = CancellationToken::new();
    let retry = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let wait = super::wait_for_retry(&app, &r, retry, &cancel);
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    app.transaction(|db| crate::store::event(db, &r.id, "commentary", "Progress", json!({})))?;
    assert!(futures_util::poll!(&mut wait).is_pending());
    app.transaction(|db| commands::pause_tree(db, &r.id))?;
    assert!(matches!(
        futures_util::poll!(&mut wait),
        std::task::Poll::Ready(Ok(()))
    ));
    Ok(())
}

#[tokio::test]
async fn pending_steer_survives_restart_and_follows_required_tool_results() -> Result<()> {
    let (tmp, app, r) = crate::tests::setup().await?;
    let args =
        json!({"run":r.id, "account":r.account, "revision":r.revision, "text":"Use those results"});
    let id = uuid();
    commands::handle(&app, "followup.queue", &args, &id).await?;
    let turn = uuid();
    let calls =
        [json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"required"})];
    app.transaction(|db| {
        db.execute(
            "UPDATE inbox SET payload=json_set(payload,'$.status','accepted') WHERE source=?",
            [format!("followup:{id}")],
        )?;
        db.execute(
            "INSERT INTO turns VALUES(?,?,1,?)",
            params![turn, r.id, serde_json::to_string(&calls)?],
        )?;
        enqueue_calls(db, &r, &turn, &calls)
    })?;
    drop(app);
    let app = Service::open(tmp.path().canonicalize()?, true).await?;
    app.transaction(|db| {
        db.execute("UPDATE runs SET status='running' WHERE id=?", [&r.id])?;
        assert_eq!(
            followups::list(db, Some(&r.thread))?[0]["status"],
            "accepted"
        );
        Ok(())
    })?;
    assert!(
        execute_turn(
            &app,
            &r,
            &turn,
            &mut Repeats::default(),
            &CancellationToken::new()
        )
        .await?
    );
    app.transaction(|db| {
        receive(&app, db, &r)?;
        let history = r.history(db, &app.root).replay_items()?;
        let result = history
            .iter()
            .position(|v| v["type"] == "function_call_output")
            .unwrap();
        assert_eq!(history[result]["call_id"], "required");
        assert!(!s(&history[result]["output"]).contains("deferred"));
        assert_eq!(history[result + 1]["content"], "Use those results");
        assert_eq!(
            history
                .iter()
                .filter(|v| v["content"] == "Use those results")
                .count(),
            1
        );
        Ok(())
    })
}

#[tokio::test]
async fn cancelled_model_queue_does_not_consume_a_followup() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let _busy = app
        .models
        .acquire_many(app.models.available_permits() as u32)
        .await?;
    let cancel = CancellationToken::new();
    let args = json!({"run":r.id,"revision":r.revision,"account":r.account,"text":"Wait for me."});
    commands::handle(&app, "followup.queue", &args, &uuid()).await?;
    let work = drive(&app, &r.id, &cancel);
    tokio::pin!(work);
    // Poll through to the occupied model semaphore without relying on a timer.
    tokio::select! {
        biased;
        _ = &mut work => panic!("Unexpected dispatch while all models were busy"),
        _ = std::future::ready(()) => cancel.cancel(),
    }
    work.await?;
    assert_eq!(followups::list(&app.db.lock(), Some(&r.thread))?.len(), 1);
    Ok(())
}
