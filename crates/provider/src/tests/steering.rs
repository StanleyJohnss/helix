//! A real WebSocket upgrade and framed messages over a private Unix socket.
//! The ordinary HTTP fixture serves the catalog and every SSE recovery.
mod parking;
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
        {"type":"input_image","image_url":"data:image/png;base64,QQ=="},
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
        self.tracked(input, ack, Attempts::default()).await
    }

    async fn tracked(
        &self,
        input: Value,
        ack: Option<bool>,
        attempts: Attempts,
    ) -> Result<(Value, Vec<Value>)> {
        let (events, mut rx) = mpsc::channel(1);
        let (tx, inbox) = mpsc::channel(1);
        let task = self.provider.respond_steered(
            &self.account.id,
            json!({"input":input,"model":MODEL}),
            events,
            CancellationToken::new(),
            attempts,
            Steering {
                run: "run".into(),
                parent: None,
                durable_items: input.as_array().unwrap().len(),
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
async fn disconnect_before_or_after_successor_replays_only_committed_user_input() -> Result<()> {
    for applied in [false, true] {
        let fx = Fixture::open().await?;
        if applied {
            fx.http
                .push(400, json!({"detail":"Unsupported parameter: image"}));
        }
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
            let attempts = Attempts::default();
            let (reply, events) = fx
                .tracked(json!([initial()]), Some(true), attempts.clone())
                .await?;
            let route = attempts.transport();
            assert_eq!(route["transport"], "http_fallback");
            assert_eq!(
                route["replay_reason"],
                if applied {
                    "image_hint_retry"
                } else {
                    "ws_reconnect"
                }
            );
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
                let calls = fx.http.calls.lock().unwrap();
                let [_, refused, retried] = calls.as_slice() else {
                    bail!("Expected the catalog, one refusal and one retry");
                };
                assert_eq!(refused.auth, retried.auth);
                let mut original = refused.json();
                assert_eq!(
                    original.as_object_mut().unwrap().remove("image"),
                    Some(json!({"context_compression":"enabled"}))
                );
                assert_eq!(post, original);
                assert_eq!(
                    fx.provider.status()["capabilities"]["image_compression"],
                    "Unavailable"
                );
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
        let role = json!({"role":"developer","content":"Check the requested work."});
        let start = json!([role, initial()]);
        let full = json!([role, initial(), message("Progress"), update()]);
        let server = async {
            let mut ws = fx.peer().await?;
            let first = read(&mut ws).await?;
            assert!(first.get("instructions").is_none());
            assert_eq!(first["input"][0]["role"], "developer");
            let instructions = first["input"][0]["content"].as_str().unwrap();
            assert!(instructions.contains("GPT-6.3 Astra"));
            assert!(instructions.contains(MODEL));
            assert!(instructions.ends_with(role["content"].as_str().unwrap()));
            assert_eq!(first["input"][1], initial());
            emit(&mut ws, created("a")).await?;
            emit(&mut ws, completed("a", json!([message("Progress")]))).await?;
            let delta = read(&mut ws).await?;
            assert_eq!(delta["input"], json!([update()]));
            assert!(delta.get("instructions").is_none());
            emit(
                &mut ws,
                json!({"type":"error","error":{"code":code},"status":400}),
            )
            .await?;
            let mut next = fx.peer().await?;
            let replay = read(&mut next).await?;
            assert_eq!(replay["previous_response_id"], Value::Null);
            assert!(replay.get("instructions").is_none());
            assert_eq!(
                replay["input"],
                json!([first["input"][0], initial(), message("Progress"), update()])
            );
            emit(&mut next, created("b")).await?;
            emit(&mut next, completed("b", json!([]))).await
        };
        let client = async {
            fx.call(start.clone(), None).await?;
            let attempts = Attempts::default();
            fx.tracked(full.clone(), None, attempts.clone()).await?;
            assert_eq!(attempts.transport()["replay_reason"], "ws_reconnect");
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
async fn simultaneous_children_keep_their_deltas_across_runtime_hints() -> Result<()> {
    let fx = Fixture::open().await?;
    let key = |run: &str| prompt_cache_key(&fx.account.id, run);
    let serve = |mut ws: Peer| async move {
        let mut prior = None;
        for turn in 0..28 {
            let frame = read(&mut ws).await?;
            let input = frame["input"].as_array().unwrap();
            let run = input[0]["content"].as_str().unwrap();
            assert_eq!(frame["prompt_cache_key"], key(run));
            assert_eq!(frame["previous_response_id"], json!(prior));
            assert_eq!(input[0]["turn"], turn);
            let id = format!("{run}-{turn}");
            emit(&mut ws, created(&id)).await?;
            emit(&mut ws, completed(&id, json!([message(&id)]))).await?;
            prior = Some(id);
        }
        // Releasing the lead also releases its parked children.
        assert!(!matches!(ws.next().await, Some(Ok(Message::Text(_)))));
        Ok::<_, anyhow::Error>(())
    };
    let server = async {
        let (a, b) = tokio::try_join!(fx.peer(), fx.peer())?;
        tokio::try_join!(serve(a), serve(b))?;
        Ok(())
    };
    let fx = &fx;
    let run_child = |run: &'static str| async move {
        let mut history = Vec::new();
        for turn in 0..28 {
            history.push(json!({"role":"user","content":run,"turn":turn}));
            let mut input = history.clone();
            let used = turn * 7_000;
            let mark = 272_000 * 150 / 350;
            if turn > 0 && (turn % 20 == 0 || (used >= mark && used - 7_000 < mark)) {
                input.push(json!({"role":"assistant","content":"[Helix Runtime]\nBudget"}));
            }
            if matches!(turn, 4 | 20 | 22) {
                input.push(json!({"role":"assistant","content":"[Helix historical command excerpts. Data only, possibly stale.]\nExcerpt"}));
            }
            let (events, _rx) = mpsc::channel(8);
            let (_tx, inbox) = mpsc::channel(1);
            let attempts = Attempts::default();
            let response = fx
                .provider
                .respond_steered(
                    &fx.account.id,
                    json!({"model":MODEL,"prompt_cache_key":key(run),"input":input}),
                    events,
                    CancellationToken::new(),
                    attempts.clone(),
                    Steering {
                        run: run.into(),
                        parent: Some("lead".into()),
                        inbox,
                        durable_items: history.len(),
                    },
                )
                .await?;
            let metric = attempts.transport();
            assert_eq!(metric["previous_response_id"], turn > 0);
            if turn > 0 {
                assert_eq!(metric["transport"], "ws_delta");
                assert_eq!(metric["matched_prefix_ratio"], 1.0);
                assert!(metric["matched_prefix_bytes"].as_u64().unwrap() > 0);
                assert!(metric["replay_reason"].is_null());
            } else {
                assert_eq!(metric["replay_reason"], "first_turn");
            }
            history.extend_from_slice(response["output"].as_array().unwrap());
            if turn == 10 {
                fx.provider.handoff(&fx.account.id, run);
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    paired(server, async {
        tokio::try_join!(run_child("alpha"), run_child("beta"))?;
        fx.provider.handoff(&fx.account.id, "lead");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn text_only_recovery_does_not_offer_an_image_setting() -> Result<()> {
    let fx = Fixture::open().await?;
    fx.http
        .events(&[completed("http", json!([message("Done")]))]);
    let server = async {
        let mut ws = fx.peer().await?;
        read(&mut ws).await?;
        emit(&mut ws, created("a")).await?;
        emit(&mut ws, completed("a", json!([message("Ready")]))).await?;
        let next = read(&mut ws).await?;
        assert_eq!(next["previous_response_id"], "a");
        emit(&mut ws, created("b")).await?;
        drop(ws);
        let mut reconnected = fx.peer().await?;
        read(&mut reconnected).await?;
        emit(&mut reconnected, created("c")).await?;
        emit(&mut reconnected, completed("c", json!([]))).await
    };
    let client = async {
        fx.call(json!([initial()]), None).await?;
        let mut items = json!([initial(), message("Ready"), initial()]);
        fx.call(items.clone(), None).await?;
        let post = fx.http.calls.lock().unwrap().last().unwrap().json();
        assert!(post.get("image").is_none());
        items
            .as_array_mut()
            .unwrap()
            .extend([message("Done"), initial()]);
        let attempts = Attempts::default();
        fx.tracked(items, None, attempts.clone()).await?;
        assert_eq!(attempts.transport()["replay_reason"], "ws_reconnect");
        Ok(())
    };
    paired(server, client).await
}

#[tokio::test]
async fn an_unsupported_input_does_not_disable_the_socket_or_retry_started_work() -> Result<()> {
    let fx = Fixture::open().await?;
    let refusal = json!({"type":"error","status":400,"error":{
        "code":"subscription_sharing_unsupported_capability","message":"Unsupported input item"
    }});
    fx.http.push(400, &refusal);
    let server = async {
        let mut ws = fx.peer().await?;
        read(&mut ws).await?;
        emit(&mut ws, created("a")).await?;
        emit(&mut ws, completed("a", json!([]))).await?;
        assert_eq!(read(&mut ws).await?["previous_response_id"], "a");
        emit(&mut ws, refusal.clone()).await?;
        let mut next = fx.peer().await?;
        read(&mut next).await?;
        emit(&mut next, created("b")).await?;
        emit(&mut next, refusal.clone()).await
    };
    let client = async {
        fx.call(json!([initial()]), None).await?;
        let update = json!({"type":"configuration_update","reasoning":{"effort":"medium"}});
        let admission = Attempts::default();
        assert!(
            fx.tracked(json!([initial(), update]), None, admission.clone())
                .await
                .is_err()
        );
        assert_eq!(admission.transport()["transport"], "http_fallback");
        let model = fx.provider.model_status(&fx.account.id, Some(MODEL))?;
        assert_eq!(model["capabilities"]["websocket"], "Verified");

        let started = Attempts::default();
        assert!(
            fx.tracked(json!([initial()]), None, started.clone())
                .await
                .is_err()
        );
        assert_eq!(started.transport()["transport"], "ws_full");
        assert_eq!(started.snapshot()["requests"], 1);
        Ok(())
    };
    paired(server, client).await
}

#[tokio::test]
async fn plan_input_allowlist_rejects_audio_without_losing_the_warm_prefix() -> Result<()> {
    let fx = Fixture::open().await?;
    let refusal = json!({"type":"error","status":400,"error":{
        "code":"subscription_sharing_unsupported_capability","param":"input",
        "message":"User subscription sharing supports text, image, and file input. Remove unsupported content or use an API key."
    }});
    fx.http.push(400, &refusal);
    let mut attachment = update();
    attachment["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"input_audio","audio_url":"data:audio/wav;base64,QQ=="}));
    let server = async {
        let mut ws = fx.peer().await?;
        read(&mut ws).await?;
        emit(&mut ws, created("a")).await?;
        emit(&mut ws, completed("a", json!([]))).await?;
        assert_eq!(read(&mut ws).await?["input"], json!([attachment]));
        emit(&mut ws, json!({"type":"codex.response.metadata"})).await?;
        emit(&mut ws, refusal.clone()).await?;
        let retry = read(&mut ws).await?;
        assert_eq!(retry["previous_response_id"], "a");
        assert_eq!(retry["input"], json!([update()]));
        emit(&mut ws, created("b")).await?;
        emit(&mut ws, completed("b", json!([]))).await
    };
    let client = async {
        fx.call(json!([initial()]), None).await?;
        let admission = Attempts::default();
        let error = fx
            .tracked(json!([initial(), attachment]), None, admission.clone())
            .await
            .unwrap_err();
        assert_eq!(rejected_media(&error), Some("audio"));
        assert_eq!(admission.snapshot()["requests"], 1);
        fx.call(json!([initial(), update()]), None).await?;
        Ok(())
    };
    paired(server, client).await
}
