//! In-memory Gmail HTTP request capture. No Keychain, Google account,
//! browser or external send. The fixture also records requests for inspection.
use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use mail_builder::MessageBuilder;
use mail_parser::MessageParser;
use std::collections::VecDeque;
use std::sync::Mutex as SyncMutex;

const ACCOUNT: &str = "owner@example.invalid";
const TARGET: &str = "recipient@example.invalid";

pub(crate) struct Fixture {
    calls: SyncMutex<Vec<(String, Value)>>,
    responses: SyncMutex<VecDeque<(u16, Value)>>,
}

impl Fixture {
    pub async fn reply(&self, request: reqwest::Request) -> Result<api::Reply> {
        assert!(request.headers().contains_key("Authorization"));
        let batch = request
            .url()
            .as_str()
            .starts_with("https://gmail.googleapis.com/batch");
        let path = request
            .url()
            .as_str()
            .strip_prefix(if batch {
                "https://gmail.googleapis.com/"
            } else {
                "https://gmail.googleapis.com/gmail/v1/users/me/"
            })
            .unwrap();
        let route = format!("{} /{} ", request.method(), path);
        let body = request
            .body()
            .and_then(|v| v.as_bytes())
            .map(|b| {
                if batch {
                    json!(std::str::from_utf8(b).unwrap())
                } else {
                    serde_json::from_slice(b).unwrap()
                }
            })
            .unwrap_or(Value::Null);
        self.calls.lock().unwrap().push((route, body));
        let (status, reply) = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected Gmail request");
        if let Some(ms) = reply["fixture_delay_ms"].as_u64() {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        ensure!(status != 0, "Lost response");
        let mut response = api::Reply {
            status: reqwest::StatusCode::from_u16(status)?,
            retry_after: reply["fixture_retry_after"]
                .as_str()
                .and_then(api::retry_after),
            content_type: "application/json".into(),
            body: if status == 204 {
                vec![]
            } else {
                serde_json::to_vec(&reply)?
            },
        };
        if batch && status == 200 {
            response.content_type = "multipart/mixed; boundary=reply_fixture".into();
            response.body = reply.as_str().unwrap().as_bytes().to_vec();
        }
        Ok(response)
    }
}

async fn exercise(
    access: Access,
    args: Value,
    responses: Vec<(u16, Value)>,
) -> (Result<Value>, Vec<(String, Value)>) {
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(responses.into()),
    };
    let http = Client::new();
    let owner = CancellationToken::new();
    let run = CancellationToken::new();
    let started = std::sync::atomic::AtomicBool::new(false);
    let begin = || {
        assert!(!started.swap(true, std::sync::atomic::Ordering::SeqCst));
        assert!(
            fixture
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|(route, _)| route.starts_with("GET "))
        );
        Ok(())
    };
    let write = write::WriteIntent::new(&begin);
    let mut api = Api::new(&http, "fixture").guarded(&owner, &run, &write, Arc::default());
    api.fixture = Some(&fixture);
    let result = write.finish(api.perform(ACCOUNT, access, "op", &args).await);
    assert_eq!(
        started.load(std::sync::atomic::Ordering::SeqCst),
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(route, _)| !route.starts_with("GET "))
    );
    assert!(
        fixture.responses.into_inner().unwrap().is_empty(),
        "Missing request, got {result:?}"
    );
    (result, fixture.calls.into_inner().unwrap())
}

fn parsed(body: &Value) -> mail_parser::Message<'static> {
    let raw = URL_SAFE_NO_PAD
        .decode(body["raw"].as_str().unwrap())
        .unwrap();
    MessageParser::default().parse_owned(raw).unwrap()
}

#[tokio::test]
async fn gmail_diagnostics_distinguish_permission_errors_from_quota_failures() {
    let (result, _) = exercise(
        Access::Readonly,
        json!({"action":"search","q":"private subject"}),
        vec![(403, json!({"error":{
            "message":"User-rate limit exceeded. https://example.invalid/help?project=42 Retry later. https://example.invalid/?access_token=hidden Authorization: Bearer private",
            "errors":[{"reason":"userRateLimitExceeded"}]
        }}))],
    )
    .await;
    let message = result.unwrap_err().to_string();
    assert!(message.contains("HTTP 403") && message.contains("userRateLimitExceeded"));
    assert!(message.contains("User-rate limit exceeded."));
    assert!(message.contains("https://example.invalid/help?project=42 Retry later."));
    assert!(
        !message.contains("hidden")
            && !message.contains("private")
            && !message.contains("Authorization")
    );
}

#[tokio::test(start_paused = true)]
async fn batch_reads_fill_eight_slots_and_keep_failures_in_selection_order() {
    let ids = (0..50).map(|n| format!("m{n}")).collect::<Vec<_>>();
    let responses = ids
        .iter()
        .enumerate()
        .map(|(index, id)| match index {
            0 => (404, json!({"fixture_delay_ms":100})),
            1 => (
                200,
                json!({"fixture_delay_ms":20, "id":"wrong","threadId":"t"}),
            ),
            _ => (200, json!({"fixture_delay_ms":20, "id":id, "threadId":"t"})),
        })
        .collect();
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(responses),
    };
    let http = Client::new();
    let mut api = Api::new(&http, "fixture");
    api.fixture = Some(&fixture);
    let args = json!({"action":"message","ids":ids, "headers_only":true});
    let read = api.perform(ACCOUNT, Access::Readonly, "op", &args);
    tokio::pin!(read);
    assert!(futures_util::poll!(&mut read).is_pending());
    assert_eq!(fixture.calls.lock().unwrap().len(), 8);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(futures_util::poll!(&mut read).is_pending());
    assert_eq!(fixture.calls.lock().unwrap().len(), 15);
    let result = read.await.unwrap();
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), ids.len());
    for (item, id) in items.iter().zip(ids) {
        assert_eq!(item["id"], id);
    }
    assert!(items[0]["error"].as_str().unwrap().contains("404"));
    assert!(
        items[1]["error"]
            .as_str()
            .unwrap()
            .contains("different item")
    );
    assert!(items[2..].iter().all(|item| item["thread_id"] == "t"));
}

#[tokio::test(start_paused = true)]
async fn batch_reads_retry_only_throttled_ids_and_stop_after_two_retries() {
    let limited = (429, json!({}));
    let (result, calls) = exercise(
        Access::Readonly,
        json!({"action":"thread","ids":["slow","fast"]}),
        vec![
            limited.clone(),
            (200, json!({"id":"fast","messages":[]})),
            limited.clone(),
            limited,
        ],
    )
    .await;
    let items = &result.unwrap()["items"];
    assert_eq!(items[0]["id"], "slow");
    assert!(items[0]["error"].as_str().unwrap().contains("429"));
    assert_eq!(items[1]["messages"], json!([]));
    assert_eq!(
        calls
            .iter()
            .filter(|(url, _)| url.contains("/threads/slow?"))
            .count(),
        3
    );
}

#[tokio::test(start_paused = true)]
async fn batch_reads_respect_retry_after_and_keep_successful_neighbors() {
    let start = tokio::time::Instant::now();
    let (result, calls) = exercise(
        Access::Readonly,
        json!({"action":"message","ids":["a","b","deferred"]}),
        vec![
            (429, json!({"fixture_retry_after":"5"})),
            (200, json!({"id":"b","threadId":"t"})),
            (
                429,
                json!({"fixture_retry_after":"Fri, 31 Dec 9999 23:59:59 GMT"}),
            ),
            (200, json!({"id":"a","threadId":"t"})),
        ],
    )
    .await;
    let items = &result.unwrap()["items"];
    assert_eq!(items[0]["thread_id"], "t");
    assert_eq!(items[1]["thread_id"], "t");
    assert!(items[2]["error"].as_str().unwrap().contains("429"));
    assert_eq!(calls[0], calls[3]);
    assert!(start.elapsed() >= Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_batch_drops_active_reads_and_retries_without_starting_more() {
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(
            std::iter::once((429, json!({})))
                .chain(std::iter::repeat_n(
                    (200, json!({"fixture_delay_ms":5000})),
                    8,
                ))
                .collect(),
        ),
    };
    let http = Client::new();
    let run = CancellationToken::new();
    let owner = CancellationToken::new();
    let intent = write::WriteIntent::new(&|| panic!("A read cannot write"));
    let mut api = Api::new(&http, "fixture").guarded(&owner, &run, &intent, Arc::default());
    api.fixture = Some(&fixture);
    let args = json!({"action":"message","ids":["a","b","c","d","e","f","g","h","i"]});
    let read = api.perform(ACCOUNT, Access::Readonly, "op", &args);
    tokio::pin!(read);
    assert!(futures_util::poll!(&mut read).is_pending());
    run.cancel();
    let std::task::Poll::Ready(result) = futures_util::poll!(&mut read) else {
        panic!("Cancellation left a pending retry");
    };
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert_eq!(fixture.calls.lock().unwrap().len(), 8);
}

#[tokio::test(start_paused = true)]
async fn throttled_writes_are_not_retried() {
    let (result, calls) = exercise(
        Access::Modify,
        json!({"action":"archive","ids":["a"]}),
        vec![(429, json!({}))],
    )
    .await;
    assert_eq!(write_outcome(&result), WriteOutcome::Rejected);
    assert_eq!(calls.len(), 1);
}

#[tokio::test]
async fn read_selected_thread_and_attachment_without_fetching_remote_content() {
    let payload = json!({
        "id":"m", "threadId":"t", "payload":{
            "headers":[{"name":"Subject","value":"Report"}],
            "parts":[
                {"mimeType":"text/html", "body":{"data":URL_SAFE_NO_PAD.encode("<p>Plain sample</p><img src='https://example.invalid/tracker'>")}},
                {"mimeType":"text/plain", "filename":"../../report.txt","body":{"size":5,"attachmentId":"a"}}
            ]
        }
    });
    let mut metadata = payload.clone();
    metadata["snippet"] = json!("private preview");
    let (headers, _) = exercise(
        Access::Readonly,
        json!({"action":"message","id":"m","headers_only":true}),
        vec![(200, metadata)],
    )
    .await;
    let headers = headers.unwrap();
    assert!(headers.get("body").is_none() && headers.get("snippet").is_none());
    let (page, calls) = exercise(
        Access::Readonly,
        json!({
            "action":"search","kind":"threads","q":"is:unread","page_token":"p",
            "max_results":null,"label_ids":null
        }),
        vec![(200, json!({"threads":[{"id":"t"}],"nextPageToken":"next"}))],
    )
    .await;
    assert!(calls[0].0.starts_with("GET /threads?"));
    assert!(calls[0].0.contains("pageToken=p") && calls[0].0.contains("q=is%3Aunread"));
    assert_eq!(page.unwrap()["nextPageToken"], "next");
    let (thread, _) = exercise(
        Access::Readonly,
        json!({"action":"thread","id":"t"}),
        vec![(200, json!({"id":"t","messages":[payload]}))],
    )
    .await;
    let thread = thread.unwrap();
    let message = &thread["messages"][0];
    assert!(message["body"].as_str().unwrap().contains("Plain sample"));
    assert!(!message["body"].as_str().unwrap().contains("<img"));
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(
            vec![
                (200, payload),
                (200, json!({"data":URL_SAFE_NO_PAD.encode("hello")})),
            ]
            .into(),
        ),
    };
    let http = Client::new();
    let mut api = Api::new(&http, "fixture");
    api.fixture = Some(&fixture);
    let mut args = json!({
        "action":"attachment","id":message["id"],"attachment_id":message["attachments"][0]["attachment_id"],
        "offset":null,"limit":2
    });
    let file = api.attachment(&args).await.unwrap();
    args["offset"] = file["next_offset"].clone();
    args["limit"] = Value::Null;
    let rest = api.attachment(&args).await.unwrap();
    let calls = fixture.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].0.starts_with("GET /messages/m/attachments/a "));
    assert!(!file["filename"].as_str().unwrap().contains('/'));
    assert_eq!(file["text"], "he");
    assert_eq!(rest["text"], "llo");
}

#[tokio::test]
async fn drafts_use_immutable_versions_and_do_not_send_changes_to_an_unreviewed_recipient() {
    let details = json!({
        "action":"draft_create","to":[TARGET],"subject":"Report α","body":"first",
        "attachments":[{"filename":"a.bin","data_base64":STANDARD.encode([0,1,2,3])}]
    });
    let response = |version| json!({"id":"d","message":{"id":version,"threadId":"t"}});
    let (draft, calls) = exercise(Access::Compose, details, vec![(200, response("v1"))]).await;
    assert!(calls[0].0.starts_with("POST /drafts "));
    assert_eq!(draft.unwrap()["state"], "draft");
    let mut first = response("v1");
    first["message"]["raw"] = calls[0].1["message"]["raw"].clone();
    let (edit, calls) = exercise(Access::Compose, json!({
        "action":"draft_update","id":"d","version":"v1","to":[TARGET],"subject":"Report α","body":"second"
    }),vec![(200,first.clone()),(200,response("v2"))]).await;
    assert!(calls[1].0.starts_with("PUT /drafts/d "));
    assert_eq!(edit.unwrap()["version"], "v2");
    let mut second = response("v2");
    second["message"]["raw"] = calls[1].1["message"]["raw"].clone();
    let send = json!({"action":"draft_send","id":"d","version":"v2",
        "to":["Example Person <Recipient@EXAMPLE.invalid>"], "body":null,"attachments":null,
        "from":null, "cc":null, "bcc":null});
    let (stale, _) = exercise(Access::Compose, send.clone(), vec![(200, first)]).await;
    assert_eq!(write_outcome(&stale), WriteOutcome::NotStarted);
    assert!(stale.unwrap_err().to_string().contains("Draft changed"));
    let mut other = send.clone();
    other["to"] = json!(["unreviewed@example.invalid"]);
    let (mismatch, _) = exercise(Access::Compose, other, vec![(200, second.clone())]).await;
    assert!(
        mismatch
            .unwrap_err()
            .to_string()
            .contains("recipients changed")
    );
    let (sent, calls) = exercise(
        Access::Compose,
        send,
        vec![(200, second), (200, json!({"id":"sent","threadId":"t"}))],
    )
    .await;
    assert_eq!(sent.unwrap()["state"], "sent");
    assert!(calls[1].0.starts_with("POST /drafts/send "));
    let raw = parsed(&calls[1].1["message"]);
    assert_eq!(
        raw.to().unwrap().first().unwrap().name(),
        Some("Example Person")
    );
    assert_eq!(raw.subject(), Some("Report α"));
    assert_eq!(raw.body_text(0).unwrap().trim(), "second");
    assert_eq!(
        raw.attachments().next().unwrap().decoded().as_ref(),
        &[0, 1, 2, 3]
    );
}

#[tokio::test]
async fn web_draft_without_from_uses_the_connected_sender() {
    let raw = format!("To: {TARGET}\r\nSubject: Note\r\nContent-Type: text/plain\r\n\r\nReady");
    let draft = |raw: &str| json!({"id":"d","message":{"id":"v","threadId":"t","raw":URL_SAFE_NO_PAD.encode(raw)}});
    let send = json!({"action":"draft_send","id":"d","version":"v","to":[TARGET]});
    let (mismatch, _) = exercise(
        Access::Compose,
        send.clone(),
        vec![(200, draft(&format!("From: other@example.invalid\r\n{raw}")))],
    )
    .await;
    assert_eq!(write_outcome(&mismatch), WriteOutcome::NotStarted);
    let (result, calls) = exercise(
        Access::Compose,
        send,
        vec![
            (200, draft(&raw)),
            (200, json!({"id":"sent","threadId":"t"})),
        ],
    )
    .await;
    assert_eq!(write_outcome(&result), WriteOutcome::Confirmed);
    let message = parsed(&calls[1].1["message"]);
    assert_eq!(
        message.from().unwrap().first().unwrap().address(),
        Some(ACCOUNT)
    );
    assert_eq!(message.body_text(0).unwrap().trim(), "Ready");
}

async fn read(payload: Value) -> Value {
    let message = json!({"id":"m","threadId":"t","payload":payload});
    let args = json!({"action":"message","id":"m"});
    let (result, _) = exercise(Access::Readonly, args, vec![(200, message)]).await;
    result.unwrap()
}

#[tokio::test]
async fn a_message_keeps_every_text_that_is_not_an_alternative() {
    let part = |mime: &str, text: &str| json!({"mimeType":mime,"body":{"data":URL_SAFE_NO_PAD.encode(text)}});
    let html = part("text/html", "<p>Meet at noon</p>");
    let either = |plain: &str| {
        json!({"mimeType":"multipart/alternative","parts":[
            part("text/plain", plain),
            {"mimeType":"multipart/related","parts":[html]},
        ]})
    };
    let footer = part("text/plain", "List footer");
    let list = |first: Value| json!({"mimeType":"multipart/mixed","parts":[first,footer]});

    let body = read(list(html.clone())).await["body"].clone();
    let body = body.as_str().unwrap();
    assert!(body.find("Meet at noon") < body.find("List footer"));
    assert!(body.contains("Meet at noon"));

    let blank = read(either(" \r\n")).await;
    assert!(blank["body"].as_str().unwrap().contains("Meet at noon"));

    let both = read(list(either("Plain version"))).await;
    assert_eq!(both["body"], "Plain version\nList footer");
}

#[tokio::test]
async fn an_attachment_is_found_after_gmail_renames_it() {
    let message = |name: &str| {
        json!({"id":"m","threadId":"t","payload":{"mimeType":"multipart/mixed","parts":[
            {"partId":"1","filename":"a.txt","mimeType":"text/plain","body":{"size":5,"attachmentId":name}},
        ]}})
    };
    let args = json!({"action":"message","id":"m"});
    let (listed, _) = exercise(Access::Readonly, args, vec![(200, message("first"))]).await;
    let handle = listed.unwrap()["attachments"][0]["attachment_id"].clone();
    // A chat saved by an earlier version holds the name from Gmail or its number.
    for requested in [handle, json!("second"), json!("inline:1")] {
        let (file, calls) = exercise(
            Access::Readonly,
            json!({"action":"attachment","id":"m","attachment_id":requested}),
            vec![
                (200, message("second")),
                (200, json!({"data":URL_SAFE_NO_PAD.encode("hello")})),
            ],
        )
        .await;
        assert_eq!(file.unwrap()["text"], "hello");
        assert!(calls[1].0.contains("/attachments/second"));
    }
}

#[tokio::test]
async fn a_message_that_is_one_file_can_be_opened() {
    let data = URL_SAFE_NO_PAD.encode("hello");
    let message = json!({"id":"m","threadId":"t","payload":{
        "partId":"","filename":"a.txt","mimeType":"text/plain","body":{"size":5,"data":data}
    }});
    let args = json!({"action":"message","id":"m"});
    let (listed, _) = exercise(Access::Readonly, args, vec![(200, message.clone())]).await;
    let handle = listed.unwrap()["attachments"][0]["attachment_id"].clone();
    for requested in [handle, json!("inline:")] {
        let args = json!({"action":"attachment","id":"m","attachment_id":requested});
        let (file, _) = exercise(Access::Readonly, args, vec![(200, message.clone())]).await;
        assert_eq!(file.unwrap()["text"], "hello");
    }
}

#[tokio::test]
async fn a_forward_keeps_the_html_version_and_the_footer() {
    let raw = format!(
        "From: {TARGET}\r\nTo: {ACCOUNT}\r\nSubject: Old\r\n\
         Content-Type: multipart/mixed; boundary=a\r\n\r\n\
         --a\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\n \r\n\
         --b\r\nContent-Type: text/html\r\n\r\n<p>Meet at noon</p>\r\n--b--\r\n\
         --a\r\nContent-Type: text/plain\r\n\r\nList footer\r\n--a--\r\n"
    );
    let source = json!({"id":"m","threadId":"tid","raw":URL_SAFE_NO_PAD.encode(raw)});
    let (result, calls) = exercise(
        Access::Compose,
        json!({"action":"forward","id":"m","to":[TARGET],"body":"See below"}),
        vec![(200, source), (200, json!({"id":"x","threadId":"y"}))],
    )
    .await;
    assert_eq!(result.unwrap()["state"], "sent");
    let message = parsed(&calls[1].1);
    let body = message.body_text(0).unwrap();
    assert!(body.contains("Meet at noon") && !body.contains("<p>"));
    assert_eq!(body.matches("List footer").count(), 1);
}

#[tokio::test]
async fn updating_a_reply_draft_without_a_parent_identifier_keeps_its_thread() {
    let raw = format!("From: {ACCOUNT}\r\nTo: {TARGET}\r\nSubject: Old\r\n\r\nfirst");
    let draft =
        json!({"id":"d","message":{"id":"v1","threadId":"tid","raw":URL_SAFE_NO_PAD.encode(raw)}});
    for (subject, thread) in [("Old", json!("tid")), ("New", Value::Null)] {
        let (result, calls) = exercise(
            Access::Compose,
            json!({"action":"draft_update","id":"d","version":"v1","to":[TARGET],
                "subject":subject,"body":"second"}),
            vec![
                (200, draft.clone()),
                (
                    200,
                    json!({"id":"d","message":{"id":"v2","threadId":"tid"}}),
                ),
            ],
        )
        .await;
        assert_eq!(result.unwrap()["state"], "draft");
        assert_eq!(calls[1].1["message"]["threadId"], thread);
    }
}

#[tokio::test]
async fn broken_identifiers_in_the_original_do_not_block_a_reply() {
    for (identifier, parent) in [("ok@example.invalid", true), ("12345", false)] {
        let raw = format!(
            "Message-ID: <{identifier}>\r\nReferences: <20240101.abc> <first@example.invalid>\r\n\
             From: {TARGET}\r\nTo: {ACCOUNT}\r\nSubject: Old\r\n\
             Content-Type: multipart/alternative; boundary=b\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\n \r\n\
             --b\r\nContent-Type: text/html\r\n\r\n<p>Meet at noon</p>\r\n--b--\r\n"
        );
        let source = json!({"id":"m","threadId":"tid","raw":URL_SAFE_NO_PAD.encode(raw)});
        for action in ["reply", "forward"] {
            let (result, calls) = exercise(
                Access::Compose,
                json!({"action":action,"id":"m","to":[TARGET],"body":"Approved"}),
                vec![
                    (200, source.clone()),
                    (200, json!({"id":"delivered","threadId":"tid"})),
                ],
            )
            .await;
            assert_eq!(result.unwrap()["state"], "sent");
            let message = parsed(&calls[1].1);
            if action == "forward" {
                assert!(message.body_text(0).unwrap().contains("Meet at noon"));
                continue;
            }
            assert_eq!(calls[1].1["threadId"], "tid");
            let references: Vec<_> = message.references().unwrap().iter().collect();
            let mut expected = vec!["first@example.invalid"];
            expected.extend(parent.then_some(identifier));
            assert_eq!(references, expected);
            assert_eq!(message.in_reply_to().is_some(), parent);
        }
    }
}

#[tokio::test]
async fn replies_keep_the_chain_and_forwards_include_the_original_files() {
    let original = MessageBuilder::new()
        .message_id("prior@example.invalid")
        .references("first@example.invalid")
        .from(TARGET)
        .to(ACCOUNT)
        .subject("Original")
        .text_body("Quoted sample")
        .attachment("application/octet-stream", "data.bin", vec![8, 9, 10])
        .write_to_vec()
        .unwrap();
    let source = json!({"id":"m","threadId":"tid","raw":URL_SAFE_NO_PAD.encode(original)});
    for action in ["reply", "forward"] {
        let (result, calls) = exercise(
            Access::Compose,
            json!({"action":action,"id":"m","to":[TARGET],"body":"Approved"}),
            vec![
                (200, source.clone()),
                (200, json!({"id":"delivered","threadId":"tid"})),
            ],
        )
        .await;
        assert_eq!(result.unwrap()["state"], "sent");
        let body = &calls[1].1;
        let message = parsed(body);
        if action == "reply" {
            assert_eq!(body["threadId"], "tid");
            assert_eq!(message.subject(), Some("Original"));
            assert_eq!(
                message.in_reply_to().unwrap().first(),
                Some("prior@example.invalid")
            );
            assert!(
                message
                    .references()
                    .unwrap()
                    .contains("first@example.invalid")
            );
            assert!(
                message
                    .references()
                    .unwrap()
                    .contains("prior@example.invalid")
            );
        } else {
            assert!(body.get("threadId").is_none());
            assert!(message.body_text(0).unwrap().contains("Quoted sample"));
            assert_eq!(
                message.attachments().next().unwrap().decoded().as_ref(),
                &[8, 9, 10]
            );
        }
    }
}

#[tokio::test]
async fn the_same_http_rejection_only_starts_a_write_after_sender_validation() {
    let mail = json!({
        "action":"send", "to":[TARGET], "from":"First Last <Team@EXAMPLE.invalid>",
        "subject":"Note", "body":"Message", "attachments":null, "reply_to_id":null,
    });
    let failure = (403, json!({"error":{"message":"Denied"}}));
    let (before, _) = exercise(Access::Compose, mail.clone(), vec![failure.clone()]).await;
    assert_eq!(write_outcome(&before), WriteOutcome::NotStarted);
    let aliases = (
        200,
        json!({"sendAs":[{"sendAsEmail":"team@example.invalid","verificationStatus":"accepted"}]}),
    );
    // A timeout reply does not prove that the mail was not sent.
    let timeout = (408, json!({"error":{"message":"Request Timeout"}}));
    let replies = vec![aliases.clone(), timeout];
    let (late, _) = exercise(Access::Compose, mail.clone(), replies).await;
    assert_eq!(write_outcome(&late), WriteOutcome::Unknown);
    let (after, calls) = exercise(Access::Compose, mail, vec![aliases, failure]).await;
    assert_eq!(write_outcome(&after), WriteOutcome::Rejected);
    assert_eq!(calls.len(), 2);
    let sent = parsed(&calls[1].1);
    assert_eq!(
        sent.from().unwrap().first().unwrap().name(),
        Some("First Last")
    );
}

#[test]
fn delivery_comparison_preserves_roles_and_content() {
    let saved = json!({"action":"send","account":ACCOUNT,"to":[TARGET,"a@b.com"],"subject":"Q2","body":"One\ntwo",
        "attachments":[{"filename":"a.txt","data_base64":"YTE="}]});
    let mut retry = json!({"action":"send","from":"Owner <OWNER@example.invalid>","to":["Name <A@B.COM>","Recipient@EXAMPLE.invalid"],
        "cc":[], "bcc":null, "subject":"Q2","body":"One\ntwo",
        "attachments":[{"mime":null,"filename":"a.txt","data_base64":"YTE="}]});
    let key = delivery_key(&saved);
    assert_eq!(key, delivery_key(&retry));
    retry["body"] = json!("One two");
    assert_ne!(key, delivery_key(&retry));
    retry["body"] = saved["body"].clone();
    retry["cc"] = retry["to"].take();
    assert_ne!(key, delivery_key(&retry));
}

#[tokio::test]
async fn lost_send_response_is_reconciled_without_posting_again() {
    let send = json!({"action":"send","to":[TARGET],"subject":"approved","body":"sample"});
    let (outcome, calls) = exercise(Access::Compose, send, vec![(0, Value::Null)]).await;
    assert_eq!(write_outcome(&outcome), WriteOutcome::Unknown);
    let error = outcome.unwrap_err().to_string();
    assert!(error.starts_with("Outcome unknown") && error.contains("Lost response"));
    let message = parsed(&calls[0].1);
    let reference = format!("<{}>", message.message_id().unwrap());
    let check = json!({"action":"reconcile","operation_id":"op","draft_id":"d","thread_id":"t"});
    let item = json!({"id":"s","threadId":"t","labelIds":["SENT"],"payload":{
        "headers":[{"name":"Message-Id","value":reference}]
    }});
    for (thread, expected) in [
        (json!({"messages":[]}), "outcome_unknown"),
        (json!({"messages":[item]}), "sent"),
    ] {
        let (result, calls) = exercise(
            Access::Readonly,
            check.clone(),
            vec![(200, json!({})), (200, thread), (404, json!({}))],
        )
        .await;
        assert!(calls.iter().all(|(route, _)| route.starts_with("GET ")));
        assert!(calls[0].0.contains("rfc822msgid"));
        let result = result.unwrap();
        assert_eq!(result["state"], expected);
        assert_eq!(result["draft"]["state"], "absent");
        assert_eq!(result["retry_allowed"], false);
    }
}

#[tokio::test]
async fn mailbox_organization_uses_a_frozen_selection_and_reports_partial_completion() {
    let (label, calls) = exercise(Access::Modify, json!({
        "action":"label_create","name":"Travel","color":{"textColor":"#000000","backgroundColor":"#ffffff"}
    }), vec![(200,json!({"id":"Label_1"}))]).await;
    assert_eq!(calls[0].1["name"], "Travel");
    let (result, calls) = exercise(
        Access::Modify,
        json!({
            "action":"modify","ids":["m1","m2"],"add":[label.unwrap()["id"]],"remove":["STARRED"]
        }),
        vec![(204, Value::Null)],
    )
    .await;
    assert_eq!(calls.len(), 1);
    assert!(calls[0].0.starts_with("POST /messages/batchModify "));
    assert_eq!(calls[0].1["addLabelIds"], json!(["Label_1"]));
    assert_eq!(calls[0].1["ids"], json!(["m1", "m2"]));
    let result = result.unwrap();
    assert_eq!(result["batch_accepted"], json!(["m1", "m2"]));
    let (result, archive) = exercise(
        Access::Modify,
        json!({"action":"archive","kind":null,"ids":["m1","m2","m3"],"q":null}),
        vec![(204, Value::Null)],
    )
    .await;
    assert_eq!(
        archive[0].1,
        json!({"ids":["m1","m2","m3"],"removeLabelIds":["INBOX"]})
    );
    assert_eq!(write_outcome(&result), WriteOutcome::Confirmed);
    let (_, trash) = exercise(
        Access::Modify,
        json!({"action":"trash","ids":["m1"]}),
        vec![(200, json!({"id":"m1"}))],
    )
    .await;
    assert!(trash[0].0.starts_with("POST /messages/m1/trash?fields=id "));
}

fn multipart(items: &[(u16, Value)]) -> (u16, Value) {
    let mut body = String::new();
    for (i, (status, value)) in items.iter().enumerate().rev() {
        body += &format!(
            "--reply_fixture\r\nContent-Type: application/http\r\nContent-ID: <response-item{i}@helix.invalid>\r\n\r\nHTTP/1.1 {status} Reply\r\nContent-Type: application/json\r\n\r\n{value}\r\n"
        );
    }
    body += "--reply_fixture--\r\n";
    (200, json!(body))
}

#[tokio::test]
async fn mixed_batch_preserves_individual_receipts_and_stops_after_an_uncertain_chunk() {
    let ids = (0..51).map(|i| format!("m{i}")).collect::<Vec<_>>();
    let mut items = ids
        .iter()
        .take(50)
        .map(|id| (200, json!({"id":id})))
        .collect::<Vec<_>>();
    items[1] = (404, json!({}));
    items[2] = (
        503,
        json!({"error":{"message":"Temporary backend error. fixture"}}),
    );
    let (result, calls) = exercise(
        Access::Modify,
        json!({"action":"trash","ids":ids}),
        vec![multipart(&items)],
    )
    .await;
    assert_eq!(calls.len(), 1);
    let body = calls[0].1.as_str().unwrap();
    assert_eq!(body.matches("/trash?fields=id").count(), 50);
    assert_eq!(write_outcome(&result), WriteOutcome::Unknown);
    let partial = result.unwrap();
    assert_eq!(partial["completed"].as_array().unwrap().len(), 48);
    assert_eq!(partial["failed"][0]["id"], "m1");
    assert_eq!(calls[0].0, "POST /batch/gmail/v1 ");
    assert_eq!(partial["outcome_unknown"], json!(["m2"]));
    assert_eq!(partial["not_attempted"], json!(["m50"]));
    let diagnostic = partial["outcome_error"].as_str().unwrap();
    assert!(diagnostic.contains("HTTP 503") && !diagnostic.contains("fixture"));

    // Unidentified errors cannot be assigned to specific messages by position.
    let mut anonymous = multipart(&[(200, json!({"id":"a"})), (404, json!({}))]);
    anonymous.1 = json!(
        anonymous
            .1
            .as_str()
            .unwrap()
            .replace("Content-ID:", "X-Unrelated:")
    );
    let (result, _) = exercise(
        Access::Modify,
        json!({"action":"trash","ids":["a","b"]}),
        vec![anonymous],
    )
    .await;
    assert_eq!(result.unwrap()["outcome_unknown"], json!(["a", "b"]));

    items[2] = (200, json!({"id":"m2"}));
    let (result, calls) = exercise(
        Access::Modify,
        json!({"action":"archive","kind":"threads","ids":ids}),
        vec![multipart(&items), multipart(&[(200, json!({"id":"m50"}))])],
    )
    .await;
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1]
            .1
            .as_str()
            .unwrap()
            .contains("/threads/m50/modify?fields=id")
    );
    assert_eq!(write_outcome(&result), WriteOutcome::Partial);
    assert_eq!(result.unwrap()["completed"].as_array().unwrap().len(), 50);
}

#[tokio::test]
async fn stale_account_and_scope_never_enable_a_write() {
    let gmail = Gmail::new(Path::new("/fixture")).unwrap();
    {
        let mut state = gmail.state.lock().await;
        state.loaded = true;
        state.credentials.session = Some(serde_json::from_value(json!({
            "account":ACCOUNT,"access":"readonly","token":"test","refresh":"test","expires":u64::MAX,
        })).unwrap());
    }
    let change = json!({"action":"trash","ids":["m1"]});
    for account in [ACCOUNT, "other@example.invalid"] {
        let result = gmail
            .execute_with_intent(
                account,
                "op",
                change.clone(),
                CancellationToken::new(),
                || panic!("Recorded intent for an invalid account or scope"),
            )
            .await;
        assert_eq!(write_outcome(&result), WriteOutcome::NotStarted);
    }
    assert!(!gmail.state.lock().await.generation.is_cancelled());
}

#[tokio::test]
async fn changing_access_cannot_switch_mailboxes_or_clear_the_existing_grant() {
    let gmail = Gmail::new(Path::new("/fixture")).unwrap();
    let owner = {
        let mut state = gmail.state.lock().await;
        state.loaded = true;
        state.credentials.session = Some(serde_json::from_value(json!({
            "account":ACCOUNT,"access":"readonly","token":"test","refresh":"test","expires":u64::MAX,
        })).unwrap());
        state.generation.clone()
    };
    for cmd in ["login", "logout"] {
        for expected in [Value::Null, json!("other@example.invalid")] {
            let result = gmail
                .command(cmd, json!({"account":expected, "access":"modify"}))
                .await;
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("account has changed")
            );
        }
    }
    let status = gmail.command("status", json!({})).await.unwrap();
    assert_eq!(status["access"], "readonly");
    assert_eq!(status["account"], ACCOUNT);
    assert!(!owner.is_cancelled());
}

#[tokio::test]
async fn a_new_grant_retires_the_previous_scope_and_attachment_cache() -> Result<()> {
    let gmail = Gmail::new(Path::new("/fixture"))?;
    let mut state = gmail.state.lock().await;
    state.loaded = true;
    let grant = |access: &str| {
        serde_json::from_value(json!({"session":{
            "account":ACCOUNT,"access":access,"token":"test","refresh":"test","expires":u64::MAX
        }}))
    };
    state.install(grant("modify")?, true);
    let old = state.generation.clone();
    let attachments = state.attachments.clone();
    state.install(grant("readonly")?, true);
    assert!(old.is_cancelled() && !state.generation.is_cancelled());
    assert!(!Arc::ptr_eq(&state.attachments, &attachments));
    drop(state);

    let result = gmail
        .execute_with_intent(
            ACCOUNT,
            "op",
            json!({"action":"trash","ids":["m1"]}),
            CancellationToken::new(),
            || panic!("Used the previous grant after changing access"),
        )
        .await;
    assert_eq!(write_outcome(&result), WriteOutcome::NotStarted);
    Ok(())
}

#[tokio::test]
async fn a_failed_intent_stops_the_request_before_transport() {
    let gmail = Gmail::new(Path::new("/fixture")).unwrap();
    {
        let mut state = gmail.state.lock().await;
        state.loaded = true;
        state.credentials.session = Some(serde_json::from_value(json!({
            "account":ACCOUNT,"access":"modify","token":"test","refresh":"test","expires":u64::MAX,
        })).unwrap());
    }
    for recipient in [
        "One <one@example.invalid>, two@example.invalid",
        "bad\r\nBcc: someone <test@example.invalid>",
    ] {
        let result = gmail
            .execute_with_intent(
                ACCOUNT,
                "op",
                json!({"action":"send", "to":[recipient],"subject":"Note","body":"Message"}),
                CancellationToken::new(),
                || panic!("Recorded intent for an ambiguous recipient"),
            )
            .await;
        assert_eq!(write_outcome(&result), WriteOutcome::NotStarted);
    }
    let result = gmail
        .execute_with_intent(
            &ACCOUNT.to_ascii_uppercase(),
            "op",
            json!({"account":null, "action":"archive", "ids":["a","b"]}),
            CancellationToken::new(),
            || bail!("Revision changed"),
        )
        .await;
    assert_eq!(write_outcome(&result), WriteOutcome::NotStarted);
    assert_eq!(result.unwrap_err().to_string(), "Revision changed");
}

/// One check against scripted replies, in the order the requests are sent.
async fn check(
    cursor: Option<&Value>,
    now: i64,
    responses: Vec<(u16, Value)>,
) -> (Result<NewMail>, Vec<String>) {
    let fixture = Fixture {
        calls: Default::default(),
        responses: SyncMutex::new(responses.into()),
    };
    let http = Client::new();
    let mut api = Api::new(&http, "fixture");
    api.fixture = Some(&fixture);
    let result = api
        .watch(ACCOUNT, "from:billing OR has:attachment", cursor, now)
        .await;
    assert!(
        fixture.responses.into_inner().unwrap().is_empty(),
        "{result:?}"
    );
    let calls = fixture.calls.into_inner().unwrap();
    (result, calls.into_iter().map(|(route, _)| route).collect())
}

#[tokio::test]
async fn only_a_refused_grant_asks_for_a_new_sign_in() {
    use reqwest::StatusCode;
    assert!(sign_in_required(&auth::refresh_failed(
        StatusCode::BAD_REQUEST
    )));
    assert!(!sign_in_required(&auth::refresh_failed(
        StatusCode::SERVICE_UNAVAILABLE
    )));
    for (status, expected) in [(401, true), (403, false), (500, false)] {
        let (result, _) = check(None, 100, vec![(status, json!({}))]).await;
        assert_eq!(sign_in_required(&result.unwrap_err()), expected, "{status}");
    }
}

fn profile(history: &str) -> (u16, Value) {
    (200, json!({"emailAddress":ACCOUNT,"historyId":history}))
}

fn history(next: &str, ids: &[&str]) -> (u16, Value) {
    let added: Vec<_> = ids
        .iter()
        .map(|id| json!({"message":{"id":id,"threadId":"t"}}))
        .collect();
    (
        200,
        json!({"historyId":next,"history":[{"id":next,"messagesAdded":added}]}),
    )
}

fn listed(ids: &[&str]) -> (u16, Value) {
    let messages: Vec<_> = ids
        .iter()
        .map(|id| json!({"id":id,"threadId":"t"}))
        .collect();
    (200, json!({"messages":messages}))
}

fn metadata(id: &str, at: i64, labels: &[&str]) -> (u16, Value) {
    (
        200,
        json!({"id":id,"threadId":"t","labelIds":labels,"internalDate":(at * 1000).to_string(),
        "payload":{"headers":[{"name":"From","value":"Billing <billing@example.invalid>"},
            {"name":"Subject","value":format!("Invoice {id}\r\nInjected")}]}}),
    )
}

const GONE: u16 = 404;

#[tokio::test]
async fn turning_a_mail_trigger_on_skips_old_mail_and_later_checks_report_each_match_once() {
    let (first, calls) = check(None, 1_000, vec![profile("10")]).await;
    let first = first.unwrap();
    assert_eq!((first.count, calls.len()), (0, 1));
    assert!(calls[0].starts_with("GET /profile "));

    // An idle mailbox costs one history request and no search.
    let idle = (200, json!({"historyId":"11"}));
    let (quiet, calls) = check(Some(&first.cursor), 1_060, vec![idle]).await;
    let quiet = quiet.unwrap();
    assert_eq!((quiet.count, calls.len()), (0, 1));
    assert!(
        calls[0].contains("startHistoryId=10") && calls[0].contains("historyTypes=messageAdded")
    );

    // The search decides what matches. The owner's sent mail and drafts do not count.
    let (found, calls) = check(
        Some(&quiet.cursor),
        1_120,
        vec![
            history("12", &["other", "sent", "draft", "self", "new"]),
            listed(&["new", "self", "draft", "sent", "old"]),
            metadata("sent", 1_100, &["SENT"]),
            metadata("draft", 1_101, &["DRAFT"]),
            metadata("self", 1_102, &["SENT", "INBOX"]),
            metadata("new", 1_103, &["INBOX", "UNREAD"]),
        ],
    )
    .await;
    let found = found.unwrap();
    assert!(calls[1].contains("q=from%3Abilling+OR+has%3Aattachment"));
    assert!(calls[2].contains("format=metadata"));
    assert_eq!(found.count, 2);
    assert_eq!(found.items[0]["id"], "self");
    assert_eq!(
        found.items[1],
        json!({"id":"new","thread":"t","received":1_103,
        "from":"Billing <billing@example.invalid>","subject":"Invoice new  Injected"})
    );

    // The unmatched message is searched again while the index may lag behind.
    let (late, _) = check(
        Some(&found.cursor),
        1_180,
        vec![
            history("13", &["new"]),
            listed(&["new", "other"]),
            metadata("other", 1_103, &["INBOX"]),
        ],
    )
    .await;
    let late = late.unwrap();
    assert_eq!((late.count, &late.items[0]["id"]), (1, &json!("other")));
}

#[tokio::test]
async fn unmatched_mail_is_dropped_after_five_minutes() {
    let (first, _) = check(None, 0, vec![profile("1")]).await;
    let (seen, _) = check(
        Some(&first.unwrap().cursor),
        60,
        vec![history("2", &["spam"]), listed(&["old"])],
    )
    .await;
    let quiet = || (200, json!({"historyId":"2"}));
    let (last, calls) = check(
        Some(&seen.unwrap().cursor),
        360,
        vec![quiet(), listed(&["old"])],
    )
    .await;
    assert_eq!(calls.len(), 2);
    let (settled, calls) = check(Some(&last.unwrap().cursor), 420, vec![quiet()]).await;
    assert_eq!((settled.unwrap().count, calls.len()), (0, 1));
}

#[tokio::test]
async fn an_expired_cursor_resyncs_without_repeating_or_reaching_before_the_trigger() {
    let (first, _) = check(None, 1_000, vec![profile("1")]).await;
    let (found, _) = check(
        Some(&first.unwrap().cursor),
        1_100,
        vec![
            history("2", &["a"]),
            listed(&["a"]),
            metadata("a", 1_090, &["INBOX"]),
        ],
    )
    .await;
    let expired = || {
        (
            GONE,
            json!({"error":{"code":404,"message":"Requested entity was not found."}}),
        )
    };
    let (after, calls) = check(
        Some(&found.unwrap().cursor),
        900_000,
        vec![
            expired(),
            profile("90"),
            listed(&["c", "gone", "b", "a", "before", "older"]),
            metadata("c", 800_000, &["INBOX"]),
            expired(),
            metadata("b", 700_000, &["INBOX"]),
            metadata("before", 999, &["INBOX"]),
        ],
    )
    .await;
    let after = after.unwrap();
    assert!(calls[1].starts_with("GET /profile "));
    let ids: Vec<_> = after
        .items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!((after.count, ids), (2, vec!["b", "c"]));
    // Mail that reached both the resync and the next history page stays one report.
    let (next, calls) = check(Some(&after.cursor), 900_060, vec![history("91", &["c"])]).await;
    assert!(calls[0].contains("startHistoryId=90"));
    assert_eq!(next.unwrap().count, 0);
}

#[tokio::test]
async fn a_failed_check_and_a_different_mailbox_report_nothing() {
    let other = (
        200,
        json!({"emailAddress":"other@example.invalid","historyId":"1"}),
    );
    assert!(check(None, 0, vec![other]).await.0.is_err());
    let (first, _) = check(None, 0, vec![profile("1")]).await;
    let cursor = first.unwrap().cursor;
    let (lost, _) = check(
        Some(&cursor),
        60,
        vec![history("2", &["a"]), (503, json!({}))],
    )
    .await;
    assert!(lost.is_err());
    // The same cursor finds the message on the next check.
    let (again, _) = check(
        Some(&cursor),
        120,
        vec![
            history("2", &["a"]),
            listed(&["a"]),
            metadata("a", 50, &["INBOX"]),
        ],
    )
    .await;
    assert_eq!(again.unwrap().count, 1);
}

mod fuzz;
