//! A real WebSocket upgrade and framed messages over a private Unix socket.
//! The ordinary HTTP fixture serves the catalog and every SSE recovery.
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::{net::UnixStream, sync::oneshot, time::timeout};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{Message, handshake::server},
};

type Peer = WebSocketStream<UnixStream>;
const MODEL: &str = "gpt-6.3-astra";

struct Fixture {
    _root: tempfile::TempDir,
    http: Server,
    listener: UnixListener,
    provider: Provider,
    account: Account,
}

fn initial() -> Value {
    json!({"role":"user","content":"Review the document."})
}
fn update() -> Value {
    json!({"role":"user","content":[
        {"type":"input_text","text":"Use this file."},
        {"type":"input_file","filename":"sample.txt","file_data":"data:text/plain;base64,QQ=="}
    ]})
}
fn message(text: &str) -> Value {
    json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]})
}

fn completed(id: &str, output: Value) -> Value {
    json!({"type":"response.completed","response":{"status":"completed","id":id,"output":output,
        "image":{"context_compression":"enabled"},
        "usage":{"input_tokens":20,"output_tokens":4,"input_tokens_details":{"cached_tokens":12}}}})
}
fn accepted() -> Value {
    json!({"type":"response.steer.accepted","steer":{"previous_response_id":"a","id":"s"}})
}
fn created(id: &str) -> Value {
    json!({"type":"response.created","response":{"id":id}})
}

async fn emit(peer: &mut Peer, event: Value) -> Result<()> {
    peer.send(Message::text(event.to_string())).await?;
    Ok(())
}
async fn read(peer: &mut Peer) -> Result<Value> {
    let data = peer.next().await.context("Closed WebSocket")??;
    let command: Value = serde_json::from_str(data.to_text()?)?;
    ensure!(
        command.get("stream_id").is_none(),
        "Unsupported parameter: stream_id"
    );
    Ok(command)
}

impl Fixture {
    async fn open() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let http = Server::start().await;
        let path = root.path().join("ws");
        let listener = UnixListener::bind(&path)?;
        let mut transport = http.http();
        transport.upgrade = reqwest::Client::builder()
            .unix_socket(path)
            .http1_only()
            .build()?;
        let provider = Provider::open(root.path(), transport, Arc::new(Memory::default()))?;
        let account = provider.connect(registration(), credentials()).await?;
        http.push(
            200,
            json!({"models":[{"visibility":"list","slug":MODEL,"display_name":"GPT-6.3 Astra"}]}),
        );
        Ok(Self {
            _root: root,
            http,
            listener,
            provider,
            account,
        })
    }

    async fn peer(&self) -> Result<Peer> {
        let (stream, _) = self.listener.accept().await?;
        let peer = accept_hdr_async(stream, |req: &server::Request, reply: server::Response| {
            assert_eq!(req.uri().path(), "/v1/responses");
            assert_eq!(req.headers()["authorization"], "Bearer test-access");
            Ok(reply)
        })
        .await?;
        Ok(peer)
    }

    async fn start_steer(&self) -> Result<Peer> {
        let mut peer = self.peer().await?;
        let create = read(&mut peer).await?;
        assert_eq!(create["type"], "response.create");
        assert_eq!(create["store"], false);
        assert!(create.get("stream").is_none());
        assert_eq!(create["input"], json!([initial()]));
        assert_eq!(create["model"], MODEL);
        emit(&mut peer, created("a")).await?;
        assert_eq!(
            read(&mut peer).await?,
            json!({"type":"response.steer","previous_response_id":"a","input":[update()]})
        );
        Ok(peer)
    }

    async fn call(&self, input: Value, ack: Option<bool>) -> Result<(Value, Vec<Value>)> {
        let (events, mut rx) = mpsc::channel(1);
        let (tx, inbox) = mpsc::channel(1);
        let task = self.provider.respond_steered(
            &self.account.id,
            json!({"input":input,"model":MODEL}),
            events,
            CancellationToken::new(),
            Attempts::default(),
            Steering {
                run: "run".into(),
                inbox,
            },
        );
        let listen = async {
            let mut seen = Vec::new();
            let mut send = ack.is_some();
            let mut confirm = None;
            while let Some(event) = rx.recv().await {
                if send && event["helix_steer"] == true {
                    let (reply, accepted) = oneshot::channel();
                    confirm = Some(reply);
                    tx.send(Steer {
                        id: "user".into(),
                        input: vec![update()],
                        revoke: CancellationToken::new(),
                        accepted,
                    })
                    .await
                    .unwrap();
                    send = false;
                }
                if event["type"] == "response.steer.accepted" {
                    assert_eq!(event["helix_id"], "user");
                    confirm.take().unwrap().send(ack.unwrap()).unwrap();
                }
                seen.push(event);
            }
            seen
        };
        let (result, events) = tokio::join!(task, listen);
        Ok((result?, events))
    }
}

async fn paired<T>(
    server: impl Future<Output = Result<()>>,
    client: impl Future<Output = Result<T>>,
) -> Result<T> {
    let (_, reply) = timeout(Duration::from_secs(10), async {
        tokio::try_join!(server, client)
    })
    .await??;
    Ok(reply)
}

#[tokio::test]
async fn steered_output_keeps_indices_and_continues_without_an_extra_create() -> Result<()> {
    let fx = Fixture::open().await?;
    let first = message("Progress");
    let second = message("Done");
    let server = async {
        let mut ws = fx.start_steer().await?;
        emit(&mut ws, accepted()).await?;
        emit(
            &mut ws,
            json!({"type":"response.output_item.done","output_index":0,"item":first}),
        )
        .await?;
        emit(&mut ws,json!({"type":"response.incomplete","response":{"id":"a","output":[],"incomplete_details":{"reason":"steered"},"usage":{"input_tokens":3}}})).await?;
        emit(&mut ws, created("b")).await?;
        emit(
            &mut ws,
            json!({"type":"response.output_text.delta","output_index":0,"delta":"Done"}),
        )
        .await?;
        emit(&mut ws, completed("b", json!([second]))).await?;
        let next = read(&mut ws).await?;
        assert_eq!(next["type"], "response.create");
        assert_eq!(next["previous_response_id"], "b");
        assert_eq!(next["input"], json!([{"role":"user","content":"Again"}]));
        emit(&mut ws, created("c")).await?;
        emit(&mut ws, completed("c", json!([]))).await
    };
    let client = async {
        let (reply, events) = fx.call(json!([initial()]), Some(true)).await?;
        assert_eq!(reply["output"], json!([first, second]));
        assert_eq!(
            reply["helix_steers"],
            json!([{"id":"user","index":1,"pending":false}])
        );
        assert_eq!(
            events
                .iter()
                .map(|e| e["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "response.created",
                "response.steer.accepted",
                "response.output_item.done",
                "response.incomplete",
                "helix.steered",
                "response.created",
                "response.output_text.delta"
            ]
        );
        assert_eq!(events[4]["output"], json!([first]));
        assert_eq!(events[6]["output_index"], 1);
        let totals = fx.provider.status()["usage"].clone();
        assert_eq!(totals["requests"], 2);
        assert_eq!(totals["input_tokens"], 23);
        assert_eq!(totals["cached_tokens"], 12);
        fx.call(
            json!([initial(),first,update(),second,{"role":"user","content":"Again"}]),
            None,
        )
        .await?;
        Ok(())
    };
    paired(server, client).await
}

#[tokio::test]
async fn pending_steer_is_not_repeated_with_the_required_tool_output() -> Result<()> {
    let fx = Fixture::open().await?;
    let call = json!({"type":"function_call","name":"status","call_id":"job","arguments":"{}"});
    let result = json!({"type":"function_call_output","call_id":"job","output":"ready"});
    let server = async {
        let mut ws = fx.start_steer().await?;
        emit(&mut ws, accepted()).await?;
        emit(&mut ws, completed("a", json!([call]))).await?;
        emit(&mut ws,json!({"type":"response.steer.pending","steer":{"id":"s","previous_response_id":"a"},
            "reason":"waiting_for_required_input","required_input":[{"type":"function_call_output","call_id":"job"}]})).await?;
        let next = read(&mut ws).await?;
        assert_eq!(next["previous_response_id"], "a");
        assert_eq!(next["input"], json!([result]));
        emit(&mut ws, created("b")).await?;
        emit(&mut ws, completed("b", json!([message("Ready")]))).await
    };
    let client = async {
        let (reply, _) = fx.call(json!([initial()]), Some(true)).await?;
        assert_eq!(
            reply["helix_steers"],
            json!([{"id":"user","index":1,"pending":true}])
        );
        assert_eq!(reply["output"], json!([call]));
        fx.call(json!([initial(), call, result, update()]), None)
            .await?;
        Ok(())
    };
    paired(server, client).await
}

#[tokio::test]
async fn rejections_return_the_intact_message_to_local_intake_and_only_cache_incompatibility()
-> Result<()> {
    for code in [
        "invalid_input",
        "too_many_pending_steers",
        "response_not_found",
        "steering_not_supported",
        "subscription_sharing_unsupported_capability",
    ] {
        let fx = Fixture::open().await?;
        let disabled = matches!(
            code,
            "steering_not_supported" | "subscription_sharing_unsupported_capability"
        );
        let full = json!([initial(), message("Progress"), update()]);
        if disabled {
            fx.http.events(&[completed("b", json!([]))]);
        }
        let server = async {
            let mut ws = fx.start_steer().await?;
            emit(&mut ws, accepted()).await?;
            emit(&mut ws,json!({"type":"response.steer.failed","steer":{"id":"s","previous_response_id":"a","input":[update()]},"error":{"code":code}})).await?;
            emit(&mut ws, completed("a", json!([message("Progress")]))).await?;
            if !disabled {
                let mut next = fx.peer().await?;
                assert_eq!(read(&mut next).await?["input"], full);
                emit(&mut next, created("b")).await?;
                emit(&mut next, completed("b", json!([]))).await?;
            }
            Ok(())
        };
        let client = async {
            let (reply, events) = fx.call(json!([initial()]), Some(true)).await?;
            assert!(reply.get("helix_steers").is_none());
            assert_eq!(events.last().unwrap()["helix_id"], "user");
            assert_eq!(
                fx.provider.status()["capabilities"]["steering"] == "Unavailable",
                disabled
            );
            fx.call(full.clone(), None).await?;
            if disabled {
                let post = fx.http.calls.lock().unwrap().last().unwrap().json();
                assert_eq!(post["input"], full);
                assert_eq!(post["image"]["context_compression"], "enabled");
                assert_eq!(post["stream"], true);
                assert!(
                    post.get("previous_response_id").is_none() && post.get("stream_id").is_none()
                );
            }
            Ok(())
        };
        paired(server, client).await?;
    }
    Ok(())
}

#[tokio::test]
async fn cached_compression_rejects_malformed_image_settings_before_http_recovery() -> Result<()> {
    let fx = Fixture::open().await?;
    let server = async {
        let mut ws = fx.start_steer().await?;
        emit(
            &mut ws,
            json!({"type":"response.steer.failed","error":{"code":"steering_not_supported"}}),
        )
        .await?;
        emit(&mut ws, completed("a", json!([message("Done")]))).await
    };
    paired(server, fx.call(json!([initial()]), Some(true))).await?;

    // The completed socket response supplied image compression for the next HTTP request.
    let (events, _rx) = mpsc::channel(1);
    let (_tx, inbox) = mpsc::channel(1);
    let error = fx
        .provider
        .respond_steered(
            &fx.account.id,
            json!({"model":MODEL,"input":[initial(),message("Done"),update()],"image":"invalid"}),
            events,
            CancellationToken::new(),
            Attempts::default(),
            Steering {
                run: "run".into(),
                inbox,
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("image"), "{error}");
    assert_eq!(fx.http.calls.lock().unwrap().len(), 1); // Catalog only.
    Ok(())
}

#[tokio::test]
async fn disconnect_before_or_after_successor_replays_only_committed_user_input() -> Result<()> {
    for applied in [false, true] {
        let fx = Fixture::open().await?;
        fx.http.events(&[completed("c", json!([message("Final")]))]);
        let item = message("First");
        let server = async {
            let mut ws = fx.start_steer().await?;
            emit(&mut ws, accepted()).await?;
            emit(
                &mut ws,
                json!({"type":"response.output_item.done","output_index":0,"item":item}),
            )
            .await?;
            if applied {
                emit(&mut ws, completed("a", json!([item]))).await?;
                emit(&mut ws, created("b")).await?;
            }
            drop(ws);
            if !applied {
                let mut next = fx.peer().await?;
                assert_eq!(
                    read(&mut next).await?["input"],
                    json!([initial(), item, message("Final"), update()])
                );
                emit(&mut next, created("d")).await?;
                emit(&mut next, completed("d", json!([]))).await?;
            }
            Ok(())
        };
        let client = async {
            let (reply, events) = fx.call(json!([initial()]), Some(true)).await?;
            assert_eq!(reply["output"], json!([item, message("Final")]));
            assert_eq!(reply["helix_steers"].is_array(), applied);
            assert_eq!(
                events.iter().any(|e| e["type"] == "response.steer.failed"),
                !applied
            );
            assert!(
                events
                    .iter()
                    .any(|e| e["type"] == "helix.replay" && e["index"] == 1)
            );
            let post = fx.http.calls.lock().unwrap().last().unwrap().json();
            let mut expected = vec![initial(), item.clone()];
            if applied {
                expected.push(update());
            }
            assert_eq!(post["input"], json!(expected));
            if !applied {
                fx.call(json!([initial(), item, message("Final"), update()]), None)
                    .await?;
            }
            Ok(())
        };
        paired(server, client).await?;
    }
    Ok(())
}

#[tokio::test]
async fn missing_connection_state_restarts_from_the_exact_local_prefix() -> Result<()> {
    for code in [
        "previous_response_not_found",
        "websocket_connection_limit_reached",
    ] {
        let fx = Fixture::open().await?;
        let full = json!([initial(), message("Progress"), update()]);
        let server = async {
            let mut ws = fx.peer().await?;
            read(&mut ws).await?;
            emit(&mut ws, created("a")).await?;
            emit(&mut ws, completed("a", json!([message("Progress")]))).await?;
            let delta = read(&mut ws).await?;
            assert_eq!(delta["input"], json!([update()]));
            emit(
                &mut ws,
                json!({"type":"error","error":{"code":code},"status":400}),
            )
            .await?;
            let mut next = fx.peer().await?;
            let replay = read(&mut next).await?;
            assert_eq!(replay["previous_response_id"], Value::Null);
            assert_eq!(replay["input"], full);
            emit(&mut next, created("b")).await?;
            emit(&mut next, completed("b", json!([]))).await
        };
        let client = async {
            fx.call(json!([initial()]), None).await?;
            fx.call(full.clone(), None).await?;
            Ok(())
        };
        paired(server, client).await?;
    }
    Ok(())
}

#[tokio::test]
async fn steering_while_thinking_never_returns_an_empty_predecessor() -> Result<()> {
    for scenario in ["successor", "disconnect", "failed", "retracted"] {
        let fx = Fixture::open().await?;
        let answer = completed("b", json!([message("Final")]));
        if scenario != "successor" {
            fx.http.events(std::slice::from_ref(&answer));
        }
        let server = async {
            let mut ws = fx.start_steer().await?;
            emit(&mut ws, accepted()).await?;
            emit(&mut ws,json!({"type":"response.incomplete","response":{"id":"a","status":"incomplete","output":[],"incomplete_details":{"reason":"steered"},"usage":{"input_tokens":12}}})).await?;
            match scenario {
                "successor" => {
                    emit(&mut ws,created("b")).await?;
                    emit(&mut ws,answer.clone()).await?;
                }
                "failed" => emit(&mut ws,json!({"type":"response.steer.failed","steer":{"id":"s"},"error":{"code":"response_not_found"}})).await?,
                _ => {}
            }
            Ok(())
        };
        let (reply, events) = paired(
            server,
            fx.call(json!([initial()]), Some(scenario != "retracted")),
        )
        .await?;
        assert_eq!(reply["output"], answer["response"]["output"], "{scenario}");
        assert_eq!(fx.provider.status()["usage"]["input_tokens"], 32);
        let applied = scenario == "successor";
        assert_eq!(
            events
                .iter()
                .any(|e| e["type"] == "helix.steered" && e["output"] == json!([])),
            applied
        );
        if !applied {
            let post = fx.http.calls.lock().unwrap().last().unwrap().json();
            assert_eq!(post["input"], json!([initial()]));
        }
    }
    Ok(())
}

#[tokio::test]
async fn plan_refusal_uses_sse_for_the_same_model_and_persists_the_decision() -> Result<()> {
    for handshake in [true, false] {
        let fx = Fixture::open().await?;
        let server = async {
            if handshake {
                let (stream, _) = fx.listener.accept().await?;
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                while stream.read_line(&mut line).await? > 2 {
                    line.clear();
                }
                stream
                    .get_mut()
                    .write_all(
                        b"HTTP/1.1 403 Denied\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                    )
                    .await?;
            } else {
                let mut ws = fx.peer().await?;
                read(&mut ws).await?;
                emit(&mut ws,json!({"type":"error","status":400,"error":{"code":"subscription_sharing_unsupported_capability"}})).await?;
            }
            Ok(())
        };
        for _ in 0..2 {
            fx.http.events(&[completed("b", json!([message("OK")]))]);
        }
        let client = async {
            fx.call(json!([initial()]), None).await?;
            fx.call(json!([initial(), update()]), None).await?;
            let posts = fx.http.calls.lock().unwrap();
            assert_eq!(posts.len(), 3);
            assert_eq!(posts[1].json()["model"], MODEL);
            assert_eq!(posts[2].json()["input"], json!([initial(), update()]));
            Ok(())
        };
        paired(server, client).await?;
        drop(fx.provider);
        let reopened =
            Provider::open(fx._root.path(), fx.http.http(), Arc::new(Memory::default()))?;
        assert_eq!(
            reopened.status()["capabilities"]["websocket"],
            "Unavailable"
        );
    }
    Ok(())
}

#[tokio::test]
async fn persistent_bypasses_the_upgrade_and_preserves_the_native_clock() -> Result<()> {
    let fx = Fixture::open().await?;
    let deadline = (Utc::now() + chrono::Duration::hours(24)).to_rfc3339();
    fx.http.events(&[completed(
        "a",
        json!([{"type":"reasoning_deadline","deadline":deadline},message("OK")]),
    )]);
    let (events, _rx) = mpsc::channel(1);
    let (_tx, inbox) = mpsc::channel(1);
    let reply = timeout(
        Duration::from_secs(5),
        fx.provider.respond_steered(
            &fx.account.id,
            persistent_request(),
            events,
            CancellationToken::new(),
            Attempts::default(),
            Steering {
                run: "run".into(),
                inbox,
            },
        ),
    )
    .await??;
    assert_eq!(reply["output"][0]["deadline"], deadline);
    let post = fx.http.calls.lock().unwrap().last().unwrap().json();
    assert_eq!(post["stream"], true);
    assert!(
        post["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["type"] == "clock")
    );
    assert_eq!(
        fx.provider.status()["capabilities"]["websocket"],
        "Not tested"
    );
    Ok(())
}

#[tokio::test]
async fn completed_run_releases_its_connection_and_forgets_the_cursor() -> Result<()> {
    let fx = Fixture::open().await?;
    let full = json!([initial(), message("OK"), update()]);
    let server = async {
        let mut ws = fx.peer().await?;
        read(&mut ws).await?;
        emit(&mut ws, created("a")).await?;
        emit(&mut ws, completed("a", json!([message("OK")]))).await?;
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
        let mut next = fx.peer().await?;
        let create = read(&mut next).await?;
        assert_eq!(create["previous_response_id"], Value::Null);
        assert_eq!(create["input"], full);
        emit(&mut next, created("b")).await?;
        emit(&mut next, completed("b", json!([message("OK")]))).await
    };
    let client = async {
        fx.call(json!([initial()]), None).await?;
        fx.provider.finish_run(&fx.account.id, "run");
        fx.call(full.clone(), None).await?;
        Ok(())
    };
    paired(server, client).await
}

#[tokio::test]
async fn a_steered_incomplete_call_is_never_executed_or_replayed() -> Result<()> {
    let fx = Fixture::open().await?;
    let server = async {
        let mut ws = fx.start_steer().await?;
        emit(&mut ws, accepted()).await?;
        emit(&mut ws,json!({"type":"response.output_item.done","output_index":0,"item":{
            "type":"function_call","status":"incomplete","call_id":"never","name":"write","arguments":"{"}})).await?;
        emit(&mut ws,json!({"type":"response.incomplete","response":{"id":"a","output":[],"incomplete_details":{"reason":"steered"}}})).await?;
        emit(&mut ws, created("b")).await?;
        emit(&mut ws, completed("b", json!([message("OK")]))).await
    };
    let (reply, events) = paired(server, fx.call(json!([initial()]), Some(true))).await?;
    assert_eq!(reply["output"], json!([message("OK")]));
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "helix.steered" && e["output"] == json!([]))
    );
    Ok(())
}

#[tokio::test]
async fn refusing_a_cache_key_does_not_disable_steering() -> Result<()> {
    let fx = Fixture::open().await?;
    fx.http.events(&[completed("b", json!([message("OK")]))]);
    let server = async {
        let mut ws = fx.peer().await?;
        assert_eq!(read(&mut ws).await?["prompt_cache_key"], "chat");
        emit(
            &mut ws,
            json!({"type":"error","status":400,"error":{
                "code":"subscription_sharing_unsupported_capability","param":"prompt_cache_key"
            }}),
        )
        .await
    };
    let (events, _rx) = mpsc::channel(1);
    let (_tx, inbox) = mpsc::channel(1);
    let task = fx.provider.respond_steered(
        &fx.account.id,
        json!({"model":MODEL,"input":[initial()],"prompt_cache_key":"chat"}),
        events,
        CancellationToken::new(),
        Attempts::default(),
        Steering {
            run: "run".into(),
            inbox,
        },
    );
    paired(server, task).await?;
    let post = fx.http.calls.lock().unwrap().last().unwrap().json();
    assert!(post.get("prompt_cache_key").is_none());
    let status = fx.provider.status();
    assert_eq!(status["capabilities"]["prompt_cache_key"], "Unavailable");
    assert_eq!(status["capabilities"]["websocket"], "Not tested");
    Ok(())
}
