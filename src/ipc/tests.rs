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
