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
    pub fn reply(&self, request: reqwest::Request) -> Result<Value> {
        assert!(request.headers().contains_key("Authorization"));
        let path = request
            .url()
            .as_str()
            .strip_prefix("https://gmail.googleapis.com/gmail/v1/users/me/")
            .unwrap();
        let route = format!("{} /{} ", request.method(), path);
        let body = request
            .body()
            .and_then(|v| v.as_bytes())
            .map(|b| serde_json::from_slice(b).unwrap())
            .unwrap_or(Value::Null);
        self.calls.lock().unwrap().push((route, body));
        let (status, reply) = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected Gmail request");
        match status {
            0 => bail!("Lost response"),
            200 => Ok(reply),
            other => {
                Err(crate::api::Rejected(reqwest::StatusCode::from_u16(other).unwrap()).into())
            }
        }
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
    let mut api = Api::new(&http, "fixture");
    api.fixture = Some(&fixture);
    let result = api.perform(ACCOUNT, access, "op", &args).await;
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
            "action":"search","kind":"threads","q":"is:unread","page_token":"p"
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
    let (attachment, calls) = exercise(Access::Readonly, json!({
        "action":"attachment","id":message["id"],"attachment_id":message["attachments"][0]["attachment_id"]
    }), vec![(200,payload),(200,json!({"data":URL_SAFE_NO_PAD.encode("hello")}))]).await;
    assert!(calls[1].0.starts_with("GET /messages/m/attachments/a "));
    let file = attachment.unwrap();
    assert!(!file["filename"].as_str().unwrap().contains('/'));
    assert_eq!(file["text"], "hello");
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
    let send = json!({"action":"draft_send","id":"d","version":"v2","to":[TARGET]});
    let (stale, _) = exercise(Access::Compose, send.clone(), vec![(200, first)]).await;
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
    assert_eq!(raw.subject(), Some("Report α"));
    assert_eq!(raw.body_text(0).unwrap().trim(), "second");
    assert_eq!(
        raw.attachments().next().unwrap().decoded().as_ref(),
        &[0, 1, 2, 3]
    );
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
async fn lost_send_response_is_reconciled_without_posting_again() {
    let send = json!({"action":"send","to":[TARGET],"subject":"approved","body":"sample"});
    let (outcome, calls) = exercise(Access::Compose, send, vec![(0, Value::Null)]).await;
    assert!(
        outcome
            .unwrap_err()
            .to_string()
            .starts_with("Outcome unknown")
    );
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
        vec![(200, json!({"id":"m1"})), (404, json!({}))],
    )
    .await;
    assert_eq!(calls[0].1["addLabelIds"], json!(["Label_1"]));
    let result = result.unwrap();
    assert_eq!(result["completed"], json!(["m1"]));
    assert_eq!(result["failed"][0]["id"], "m2");
    let (_, archive) = exercise(
        Access::Modify,
        json!({"action":"archive","ids":["m1"]}),
        vec![(200, json!({"id":"m1"}))],
    )
    .await;
    assert_eq!(archive[0].1, json!({"removeLabelIds":["INBOX"]}));
    let (_, trash) = exercise(
        Access::Modify,
        json!({"action":"trash","ids":["m1"]}),
        vec![(200, json!({"id":"m1"}))],
    )
    .await;
    assert!(trash[0].0.starts_with("POST /messages/m1/trash?fields=id "));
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
        assert!(
            gmail
                .execute(account, "op", change.clone(), CancellationToken::new())
                .await
                .is_err()
        );
    }
    let state = gmail.state.lock().await;
    assert!(state.validate_logout(None).is_err());
    assert!(
        state
            .validate_logout(Some("other@example.invalid"))
            .is_err()
    );
    assert!(!state.generation.is_cancelled());
}
