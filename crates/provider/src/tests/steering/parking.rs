//! Exercise the idle socket separately from both adjacent requests.
use super::*;
use tokio::time;

async fn turn(fx: &Fixture, run: &str, scope: &str, input: Value) -> Result<()> {
    let (events, _rx) = mpsc::channel(8);
    let (_tx, inbox) = mpsc::channel(1);
    let attempts = Attempts::default();
    let key = prompt_cache_key(&fx.account.id, scope);
    fx.provider
        .respond_steered(
            &fx.account.id,
            json!({"model": MODEL, "input": input, "prompt_cache_key": key}),
            events,
            CancellationToken::new(),
            attempts.clone(),
            Steering {
                run: run.into(),
                parent: None,
                durable_items: input.as_array().unwrap().len(),
                inbox,
            },
        )
        .await?;
    assert_eq!(attempts.snapshot()["requests"], 1);
    Ok(())
}

async fn park(fx: &Fixture) -> Result<Peer> {
    let mut parked = None;
    let server = async {
        let mut peer = fx.peer().await?;
        assert_eq!(read(&mut peer).await?["input"], json!([initial()]));
        emit(&mut peer, created("a")).await?;
        emit(&mut peer, completed("a", json!([message("Ready")]))).await?;
        parked = Some(peer);
        Ok(())
    };
    paired(server, turn(fx, "first", "chat", json!([initial()]))).await?;
    Ok(parked.unwrap())
}

#[tokio::test]
async fn parked_socket_keeps_both_peers_alive_for_ten_minutes() -> Result<()> {
    let fx = Fixture::open().await?;
    let mut ws = park(&fx).await?;
    // Confirm the parked reader has started its first interval.
    ws.send(Message::Ping(vec![0].into())).await?;
    let pong = timeout(Duration::from_secs(2), ws.next())
        .await?
        .context("Closed")??;
    assert_eq!(pong, Message::Pong(vec![0].into()));
    for _ in 0..20 {
        // Advance only the idle interval. Use normal time for loopback I/O.
        time::pause();
        time::advance(Duration::from_millis(30_010)).await;
        time::resume();
        let ping = timeout(Duration::from_secs(2), ws.next())
            .await?
            .context("Closed")??;
        assert!(ping.is_ping());
        // Sending our own Ping also flushes tungstenite's reply to the peer.
        ws.send(Message::Ping(vec![1].into())).await?;
        let pong = timeout(Duration::from_secs(2), ws.next())
            .await?
            .context("Closed")??;
        assert_eq!(pong, Message::Pong(vec![1].into()));
    }
    let server = async {
        let delta = read(&mut ws).await?;
        assert_eq!(delta["previous_response_id"], "a");
        assert_eq!(delta["input"], json!([update()]));
        emit(&mut ws, created("b")).await?;
        emit(&mut ws, completed("b", json!([]))).await
    };
    paired(
        server,
        turn(
            &fx,
            "first",
            "chat",
            json!([initial(), message("Ready"), update()]),
        ),
    )
    .await
}

#[tokio::test]
async fn closed_idle_socket_is_replaced_before_counting_an_attempt() -> Result<()> {
    let fx = Fixture::open().await?;
    let mut ws = park(&fx).await?;
    ws.close(None).await?;
    let _ = timeout(Duration::from_secs(2), ws.next()).await?;
    let full = json!([initial(), message("Ready"), update()]);
    let server = async {
        let mut fresh = fx.peer().await?;
        let create = read(&mut fresh).await?;
        assert!(create["previous_response_id"].is_null());
        assert_eq!(create["input"], full);
        emit(&mut fresh, created("b")).await?;
        emit(&mut fresh, completed("b", json!([]))).await
    };
    paired(server, turn(&fx, "first", "chat", full.clone())).await
}

#[tokio::test]
async fn only_a_matching_completed_lead_hands_off_its_socket() -> Result<()> {
    for (completed_lead, scope, prefix) in [
        (true, "chat", "Ready"),
        (true, "another chat", "Ready"),
        (true, "chat", "Edited"),
        (false, "chat", "Ready"),
    ] {
        let fx = Fixture::open().await?;
        let mut ws = park(&fx).await?;
        if completed_lead {
            fx.provider.handoff(&fx.account.id, "first");
        } else {
            fx.provider.finish_run("first");
            let _ = timeout(Duration::from_secs(2), ws.next()).await?;
        }
        let full = json!([initial(), message(prefix), update()]);
        let server = async {
            let mut fresh;
            let peer = if completed_lead && scope == "chat" && prefix == "Ready" {
                let delta = read(&mut ws).await?;
                assert_eq!(delta["previous_response_id"], "a");
                assert_eq!(delta["input"], json!([update()]));
                &mut ws
            } else {
                fresh = fx.peer().await?;
                let create = read(&mut fresh).await?;
                assert!(create["previous_response_id"].is_null());
                assert_eq!(create["input"], full);
                &mut fresh
            };
            emit(peer, created("b")).await?;
            emit(peer, completed("b", json!([]))).await
        };
        paired(server, turn(&fx, "second", scope, full.clone())).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_late_steer_refusal_replays_the_local_user_item_exactly_once() -> Result<()> {
    let fx = Fixture::open().await?;
    let call = json!({"type":"function_call","name":"status","call_id":"job","arguments":"{}"});
    let mut parked = None;
    let server = async {
        let mut peer = fx.start_steer().await?;
        emit(&mut peer, accepted()).await?;
        emit(&mut peer, completed("a", json!([call]))).await?;
        emit(&mut peer, json!({"type":"response.steer.pending","steer":{"id":"s","previous_response_id":"a"},
            "reason":"waiting_for_required_input","required_input":[{"type":"function_call_output","call_id":"job"}]})).await?;
        parked = Some(peer);
        Ok(())
    };
    paired(server, fx.call(json!([initial()]), Some(true))).await?;
    let mut ws = parked.unwrap();
    emit(
        &mut ws,
        json!({"type":"response.steer.failed","steer":{"id":"s"}}),
    )
    .await?;
    let _ = timeout(Duration::from_secs(2), ws.next()).await?;
    let full = json!([initial(),call,{"type":"function_call_output","call_id":"job","output":"Ready"},update()]);
    let server = async {
        let mut fresh = fx.peer().await?;
        let create = read(&mut fresh).await?;
        assert!(create["previous_response_id"].is_null());
        assert_eq!(create["input"], full);
        emit(&mut fresh, created("b")).await?;
        emit(&mut fresh, completed("b", json!([]))).await
    };
    paired(server, fx.call(full.clone(), None)).await?;
    Ok(())
}
