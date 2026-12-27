use super::{Repeats, drive, enqueue_calls, execute_turn, receive};
use crate::{Service, commands, followups, inference, required, s, store::Run, tools, uuid};
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::params;
use serde_json::{Value, json};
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
async fn a_clock_change_rechecks_the_persistent_deadline_during_backoff() -> Result<()> {
    let (_tmp, app, mut r) = crate::tests::setup().await?;
    r.deadline = Some(crate::now() + 3600);
    let cancel = CancellationToken::new();
    let retry = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let wait = super::wait_for_retry(&app, &r, retry, &cancel);
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    app.power.signal();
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
async fn followups_between_calls_keep_live_work_and_pair_every_result() -> Result<()> {
    for delivery in ["next_safe", "after_turn"] {
        let (_tmp, app, r) = crate::tests::setup().await?;
        app.broker.arrived(&app, &uuid())?;
        let cancel = CancellationToken::new();
        let child = uuid();
        if delivery == "next_safe" {
            tools::execute(
                &app,
                &r,
                &child,
                "agent",
                json!({"task":"Check a source"}),
                &cancel,
            )
            .await?;
        }
        let turn = uuid();
        let script = r#"const r = tool("screen",{surface:"browser",action:"snapshot",tab:"fixture"});
                return r._user_message_pending ? "yield" : "continue";"#;
        let calls = [
            json!({"type":"function_call","name":"workspace","arguments":json!({"op":"code","script":script}).to_string(),"call_id":"first"}),
            json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"second"}),
            json!({"type":"function_call","name":"jobs","arguments":"{}","call_id":"third"}),
        ];
        let before = app.transaction(|db| {
            db.execute(
                "INSERT INTO turns VALUES(?,?,1,?)",
                params![turn, r.id, serde_json::to_string(&calls)?],
            )?;
            enqueue_calls(db, &r, &turn, &calls)?;
            inference::request(&r, db, &app)
        })?;
        let inbound = async {
            let next = app.broker.next(&app, Some(15000)).await;
            assert_eq!(next["request"]["action"], "snapshot");
            let message = json!({"run":r.id,"account":r.account,"revision":r.revision,"text":"Change course","delivery":delivery});
            commands::handle(&app, "followup.queue", &message, &uuid()).await?;
            app.broker
                .reply(json!({"id":next["id"],"result":{"ok":true}}))?;
            Ok::<_, anyhow::Error>(())
        };
        let mut repeats = Repeats::default();
        let (more, _) = tokio::try_join!(
            execute_turn(&app, &r, &turn, &mut repeats, &cancel),
            inbound
        )?;
        assert!(more && !cancel.is_cancelled());
        let safe = delivery == "next_safe";
        app.transaction(|db| {
            receive(&app, db, &r)?;
            let next = inference::request(&r, db, &app)?;
            assert_eq!(before["instructions"], next["instructions"]);
            let input = next["input"].as_array().unwrap();
            assert!(input.starts_with(before["input"].as_array().unwrap()));
            let results: Vec<_> = input
                .iter()
                .filter(|item| item["type"] == "function_call_output")
                .collect();
            assert_eq!(results.len(), 3);
            for (i, item) in results.iter().enumerate() {
                assert_eq!(item["call_id"], calls[i]["call_id"]);
                let result: Value = serde_json::from_str(s(&item["output"]))?;
                assert_eq!(result["deferred"] == true, safe && i > 0);
                if i == 0 {
                    assert!(
                        s(&result["preview"]).contains(if safe { "yield" } else { "continue" }),
                        "{result}"
                    );
                }
            }
            assert_eq!(
                input
                    .iter()
                    .filter(|item| item["content"] == "Change course")
                    .count(),
                usize::from(safe)
            );
            if safe {
                assert_eq!(Run::get(db, &child)?.status, "ready");
            }
            Ok(())
        })?;
        if !safe {
            let final_turn = uuid();
            let output = json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}]);
            app.transaction(|db| {
                db.execute(
                    "INSERT INTO turns VALUES(?,?,1,?)",
                    params![final_turn, r.id, output.to_string()],
                )?;
                Ok(())
            })?;
            assert!(execute_turn(&app, &r, &final_turn, &mut repeats, &cancel).await?);
            app.transaction(|db| {
                receive(&app, db, &r)?;
                let next = inference::request(&r, db, &app)?;
                assert_eq!(
                    next["input"].as_array().unwrap().last().unwrap()["content"],
                    "Change course"
                );
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn code_mode_returns_printed_snapshots_as_images_in_the_next_request() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    app.broker.arrived(&app, &uuid())?;
    let turn = uuid();
    let script = r#"
            const grab = () => screen({surface:"browser",action:"snapshot",tab:"fixture"});
            const skipped = {frame: grab()};
            skipped.cycle = skipped;
            try { print(skipped) } catch {}
            const frame = grab();
            print("Frame", frame);
            return {view: frame, bytes: frame.image_base64.length};
        "#;
    let args = json!({"op":"code","script":script});
    let calls = [json!({"type":"function_call","name":"workspace",
                        "arguments":args.to_string(),"call_id":"visual"})];
    app.transaction(|db| {
        db.execute(
            "INSERT INTO turns VALUES(?,?,1,?)",
            params![turn, r.id, serde_json::to_string(&calls)?],
        )?;
        enqueue_calls(db, &r, &turn, &calls)
    })?;
    let image = STANDARD.encode(include_bytes!("../../docs/images/helix-icon.png"));
    let interface = async {
        for index in 0..2 {
            let next = app.broker.next(&app, Some(15000)).await;
            assert_eq!(next["request"]["action"], "snapshot");
            let result = json!({"ok":true,"mime_type":"image/png","image_base64":image,
                                "scale_x":2,"rect":{"x":index,"y":0,"width":128,"height":128}});
            app.broker.reply(json!({"id":next["id"],"result":result}))?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let mut repeats = Repeats::default();
    let cancel = CancellationToken::new();
    let script = execute_turn(&app, &r, &turn, &mut repeats, &cancel);
    tokio::try_join!(script, interface)?;
    let db = app.db.lock();
    let request = inference::request(&r, &db, &app)?;
    let result = request["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output" && item["call_id"] == "visual")
        .unwrap();
    let parts = result["output"]
        .as_array()
        .context("Code Mode returned only text")?;
    assert_eq!(parts.len(), 2, "Send only the printed capture, once");
    let text: Value = serde_json::from_str(s(&parts[0]["text"]))?;
    let preview = s(&text["preview"]);
    assert!(!preview.contains("image_base64") && !preview.contains("omitted"));
    let returned: Value = serde_json::from_str(preview.lines().last().unwrap())?;
    assert_eq!(returned["bytes"], image.len());
    assert_eq!(returned["view"]["rect"]["x"], 1);
    let source = required(&returned["view"], "source_id")?;
    assert_eq!(text["frames"][0]["source_id"], source);
    assert_eq!(text["frames"][0]["rect"], returned["view"]["rect"]);
    assert_eq!(
        r.history(&db, &app.root).image(source)?.unwrap()["image_base64"],
        image
    );
    assert_eq!(parts[1]["type"], "input_image");
    assert_eq!(
        parts[1]["image_url"],
        format!("data:image/png;base64,{image}")
    );
    Ok(())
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
