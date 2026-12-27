use super::*;

pub(crate) async fn request(
    app: &App,
    command: &str,
    thread: &str,
) -> Result<BufReader<UnixStream>> {
    let (mut socket, other) = UnixStream::pair()?;
    tokio::spawn(serve(app.clone(), other));
    let request = json!({"cmd":command,"id":uuid(),"args":{"thread":thread}});
    socket.write_all(format!("{request}\n").as_bytes()).await?;
    Ok(BufReader::new(socket))
}

pub(crate) async fn frame(connection: &mut BufReader<UnixStream>) -> Result<Value> {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), connection.read_line(&mut line)).await??;
    Ok(serde_json::from_str(&line)?)
}

#[tokio::test]
async fn lagged_subscriber_disconnects_and_reconnects_at_the_latest_cursor() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let mut client = request(&app, "snapshot.subscribe", &run.thread).await?;
    let before = snapshot::read(&app, json!({"thread":run.thread})).await?;
    let ready = frame(&mut client).await?;
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["cursor"], before["cursor"]);
    // A current-thread runtime guarantees the reader cannot drain the ring here.
    for _ in 0..512 {
        app.changed();
    }
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut rest)).await??;
    assert!(rest.is_empty());
    let mut client = request(&app, "snapshot.subscribe", &run.thread).await?;
    let current = frame(&mut client).await?;
    assert_eq!(current["cursor"], before["cursor"].as_i64().unwrap() + 512);
    app.changed();
    let change = frame(&mut client).await?;
    assert_eq!(change["type"], "changed");
    assert_eq!(change["cursor"], current["cursor"].as_i64().unwrap() + 1);
    app.shutdown.cancel();
    assert!(client.fill_buf().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn result_wait_only_ends_for_an_owner_decision_or_a_finished_task() -> Result<()> {
    let (_tmp, app, run) = crate::tests::setup().await?;
    let args = json!({"thread":run.thread});
    let id = uuid();
    let waiting = commands::handle(&app, "thread.wait", &args, &id);
    tokio::pin!(waiting);
    app.transaction(|db| {
        store::ask(db, &run, &json!([{"id":"scope","title":"Which period?"}]))?;
        Ok(())
    })?;
    // An open question does not stop independent work.
    tokio::select! {
        biased;
        result = &mut waiting => panic!("Premature result: {result:?}"),
        _ = std::future::ready(()) => {}
    }
    app.transaction(|db| {
        db.execute("UPDATE runs SET status='waiting' WHERE id=?", [&run.id])?;
        Ok(())
    })?;
    let result = tokio::time::timeout(Duration::from_secs(1), waiting).await??;
    assert_eq!(result["status"], "waiting");
    assert_eq!(result["questions"], json!(["Which period?"]));
    app.transaction(|db| {
        event(db, &run.id, "assistant", "Done", json!({}))?;
        db.execute("UPDATE runs SET status='completed' WHERE id=?", [&run.id])?;
        Ok(())
    })?;
    let mut client = request(&app, "thread.wait", &run.thread).await?;
    assert_eq!(frame(&mut client).await?["data"]["text"], "Done");
    Ok(())
}
