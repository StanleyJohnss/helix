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
        ensure!(status != 0, "Lost response");
        Ok(api::Reply {
            status: reqwest::StatusCode::from_u16(status)?,
            retry_after: None,
            content_type: "application/json".into(),
            body: serde_json::to_vec(&reply)?,
        })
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
