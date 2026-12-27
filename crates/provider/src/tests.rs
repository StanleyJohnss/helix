//! Risk checks use a private Unix socket for HTTP and an in-memory vault.
//! No browser, external account, Keychain item or paid request is involved.
use super::*;
use crate::state::PERMISSION;
use openidconnect::{
    AccessToken, Audience, EmptyAdditionalClaims, EndUserEmail, EndUserName, IssuerUrl,
    JsonWebKeyId, Nonce, PrivateSigningKey, StandardClaims, SubjectIdentifier,
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
        CoreRsaPrivateSigningKey,
    },
};
use reqwest::Url;
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpStream, UnixListener},
    task::JoinHandle,
};

#[derive(Default)]
struct Memory {
    data: Mutex<HashMap<String, Vec<u8>>>,
    reject_write: AtomicBool,
}
impl Vault for Memory {
    fn read(&self, key: &str) -> Result<Option<Credentials>> {
        Ok(self
            .data
            .lock()
            .unwrap()
            .get(key)
            .map(|v| serde_json::from_slice(v).unwrap()))
    }
    fn replace(&self, key: &str, credentials: &Credentials) -> Result<()> {
        ensure!(
            !self.reject_write.load(Ordering::SeqCst),
            "Keychain is locked."
        );
        self.data
            .lock()
            .unwrap()
            .insert(key.into(), serde_json::to_vec(credentials)?);
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<()> {
        self.data.lock().unwrap().remove(key);
        Ok(())
    }
}

struct Request {
    path: String,
    auth: String,
    encoding: String,
    body: String,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
    fn fields(&self) -> HashMap<String, String> {
        Url::parse(&format!("http://127.0.0.1/?{}", self.body))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }
}

struct Reply {
    status: u16,
    headers: String,
    body: String,
}

struct Server {
    root: tempfile::TempDir,
    url: String,
    calls: Arc<Mutex<Vec<Request>>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    listener: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Server {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let socket = UnixListener::bind(root.path().join("http")).unwrap();
        let url = String::from("http://fixture.invalid");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::new()));
        let requests = calls.clone();
        let responses = replies.clone();
        let listener = tokio::spawn(async move {
            while let Ok((socket, _)) = socket.accept().await {
                let mut stream = BufReader::new(socket);
                let mut header = String::new();
                if stream.read_line(&mut header).await.unwrap_or(0) == 0 {
                    continue;
                }
                let path = header.split_ascii_whitespace().nth(1).unwrap().to_owned();
                let mut size = 0;
                let mut auth = String::new();
                let mut encoding = String::new();
                loop {
                    header.clear();
                    if stream.read_line(&mut header).await.unwrap_or(0) <= 2 {
                        break;
                    }
                    let (name, value) = header.split_once(':').unwrap();
                    match name.to_ascii_lowercase().as_str() {
                        "authorization" => auth = value.trim().to_owned(),
                        "accept-encoding" => encoding = value.trim().to_owned(),
                        "content-length" => size = value.trim().parse().unwrap(),
                        _ => {}
                    }
                }
                let mut data = vec![0; size];
                stream.read_exact(&mut data).await.unwrap();
                requests.lock().unwrap().push(Request {
                    path,
                    auth,
                    encoding,
                    body: String::from_utf8(data).unwrap(),
                });
                let Reply {
                    status,
                    headers,
                    body,
                } = responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Reply {
                        status: 400,
                        headers: String::new(),
                        body: String::new(),
                    });
                let streaming = headers.contains("Content-Type: text/event-stream");
                let length = if streaming {
                    String::new()
                } else {
                    format!("Content-Length: {}\r\n", body.len())
                };
                let reply = format!(
                    "HTTP/1.1 {status} Fixture\r\n{headers}{length}X-Request-ID: req_fixture\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = stream.get_mut().write_all(reply.as_bytes()).await;
                if streaming {
                    // Keep this response open until the client cancels.
                    let _ = stream.read(&mut [0]).await;
                }
            }
        });
        Self {
            root,
            url,
            calls,
            replies,
            listener,
        }
    }
    fn http(&self) -> Http {
        let client = reqwest::Client::builder()
            .unix_socket(self.root.path().join("http"))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Http {
            upgrade: client.clone(),
            client,
            issuer: self.url.clone(),
            resource: format!("{}/v1", self.url),
        }
    }
    fn push(&self, status: u16, body: impl ToString) {
        self.push_headers(status, body, String::new());
    }
    fn push_headers(&self, status: u16, body: impl ToString, headers: String) {
        self.replies.lock().unwrap().push_back(Reply {
            status,
            headers,
            body: body.to_string(),
        });
    }
    fn discovery(&self) {
        self.push(200,json!({"issuer":self.url,"jwks_uri":format!("{}/keys",self.url),"revocation_endpoint":format!("{}/revoke",self.url)}));
    }
    fn models(&self) {
        self.push(
            200,
            json!({"models":[
                {"visibility":"hide","slug":"gpt-6.3-astra","display_name":"Hidden"},
                {"visibility":"list","slug":"other","display_name":"Other"},
                {"visibility":"list","slug":"server-astra","display_name":"GPT-6.3 Astra"}
            ]}),
        );
    }
    fn events(&self, events: &[Value]) {
        self.push(
            200,
            events
                .iter()
                .map(|e| {
                    format!(
                        "event: {}\r\ndata: {e}\r\n\r\n",
                        e["type"].as_str().unwrap()
                    )
                })
                .collect::<String>(),
        );
    }
    fn complete(&self, output: Value, usage: Value) {
        self.events(&[json!({"type":"response.completed","response":{"status":"completed","output":output,"usage":usage}})]);
    }
}

pub(super) fn credentials() -> Credentials {
    Credentials {
        access_token: "test-access".into(),
        refresh_token: "test-refresh".into(),
        id_token: "test-identity".into(),
        scope: PERMISSION.into(),
        expires_at: Utc::now().timestamp() + 3600,
        earliest_refresh_at: 0,
    }
}
fn registration() -> Account {
    Account::register(
        "client".into(),
        "subject".into(),
        Some("user@example.test".into()),
    )
}
async fn fixture() -> Result<(tempfile::TempDir, Server, Provider, Account)> {
    let server = Server::start().await;
    let root = tempfile::tempdir()?;
    let provider = Provider::open(root.path(), server.http(), Arc::new(Memory::default()))?;
    let account = provider.connect(registration(), credentials()).await?;
    Ok((root, server, provider, account))
}

async fn run(provider: &Provider, account: &Account, request: Value) -> Result<Value> {
    let (tx, _rx) = mpsc::channel(16);
    provider
        .respond(&account.id, request, tx, CancellationToken::new())
        .await
}

fn persistent_request() -> Value {
    json!({
        "input":[{"role":"user","content":"Check the local task status."}],
        "instructions":"Use only the local jobs tool.",
        "tools":[{"type":"function","name":"jobs","parameters":{"type":"object","properties":{}}}],
        "reasoning":{"experimental":{"persistent":{"deadline":"24h"}}}
    })
}

#[tokio::test]
async fn rejected_callbacks_cannot_replace_a_session() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let attempt = Attempt::begin(
        &provider.0.state.host,
        Some(&account.client_id),
        None,
        false,
    )
    .await?;
    let state = attempt.state.secret();
    let before = provider.status();
    for (query, reason) in [
        (
            "state=wrong&error=access_denied".to_owned(),
            "state mismatch",
        ),
        (
            format!("state={state}&error=access_denied&code=not-usable"),
            "declined",
        ),
        (
            format!("state={state}&code=a&client_id=other"),
            "registration mismatch",
        ),
        (format!("state={state}&state={state}&code=a"), "Duplicate"),
    ] {
        let path = format!("/auth/callback?{query}");
        let err = attempt.validate(&path).err().unwrap();
        assert!(err.to_string().contains(reason));
    }
    let path = format!("/auth/callback?state={state}&code=a");
    let new = Attempt::begin(&provider.0.state.host, None, None, false).await?;
    assert!(
        new.validate(&format!(
            "/auth/callback?state={}&code=a",
            new.state.secret()
        ))
        .is_err()
    );
    assert!(attempt.validate(&path)?.client == account.client_id);
    assert!(
        attempt
            .url
            .query_pairs()
            .all(|(k, _)| k != "agent_name_hint")
    );
    assert!(server.calls.lock().unwrap().is_empty());
    assert_eq!(before, provider.status());
    Ok(())
}

fn signed_profile(nonce: Nonce) -> Result<(CoreJsonWebKeySet, CoreIdToken)> {
    // Public test fixture only. Keep claims fresh and derive the matching JWK.
    let signing = CoreRsaPrivateSigningKey::from_pem(
        include_str!("tests/TEST-only-rsa.pem"),
        Some(JsonWebKeyId::new("fixture".into())),
    )
    .unwrap();
    let keys = CoreJsonWebKeySet::new(vec![signing.as_verification_key()]);
    let claims = CoreIdTokenClaims::new(
        IssuerUrl::new(net::ISSUER.into())?,
        vec![Audience::new("client".into())],
        Utc::now() + chrono::Duration::minutes(5),
        Utc::now(),
        StandardClaims::new(SubjectIdentifier::new("subject".into()))
            .set_name(Some(EndUserName::new(" Ada ".into()).into()))
            .set_email(Some(EndUserEmail::new("user@example.test".into()))),
        EmptyAdditionalClaims {},
    )
    .set_nonce(Some(nonce));
    let id = CoreIdToken::new(
        claims,
        &signing,
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        Some(&AccessToken::new("test-access".into())),
        None,
    )?;
    Ok((keys, id))
}

#[tokio::test]
async fn wrong_state_callback_does_not_end_sign_in() -> Result<()> {
    let attempt = Attempt::begin("host", Some("client"), None, false).await?;
    let addr = attempt.listener.local_addr()?;
    let state = attempt.state.secret().to_owned();
    let waiting = tokio::spawn(async move { attempt.callback().await.map(|g| g.client) });
    for query in [
        "state=wrong&error=access_denied".to_owned(),
        "code=x&client_id=client".to_owned(),
    ] {
        let mut bad = TcpStream::connect(addr).await?;
        bad.write_all(
            format!("GET /auth/callback?{query} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes(),
        )
        .await?;
        let mut reply = String::new();
        bad.read_to_string(&mut reply).await?;
        assert!(reply.starts_with("HTTP/1.1 400"));
    }
    assert!(!waiting.is_finished());
    let mut good = TcpStream::connect(addr).await?;
    good.write_all(
        format!(
            "GET /auth/callback?state={state}&code=ok&client_id=client HTTP/1.1\r\nHost: {addr}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await?;
    let client = tokio::time::timeout(Duration::from_secs(5), waiting).await???;
    assert_eq!(client, "client");
    Ok(())
}

#[tokio::test]
async fn signed_identity_without_plan_permission_cannot_infer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Server::start().await;
    let provider = Provider::open(root.path(), server.http(), Arc::new(Memory::default()))?;
    let attempt = Attempt::begin(&provider.0.state.host, None, None, false).await?;
    let params: HashMap<_, _> = attempt.url.query_pairs().into_owned().collect();
    assert!(params["client_id"] == "dynamic_agent_client" && params["agent_name_hint"] == "Helix");
    let addr = attempt.listener.local_addr()?;
    let mut callback = TcpStream::connect(addr).await?;
    callback.write_all(format!("GET /auth/callback?code=ok&state={}&client_id=client HTTP/1.1\r\nHost: {addr}\r\n\r\n",attempt.state.secret()).as_bytes()).await?;
    let grant = tokio::time::timeout(Duration::from_secs(5), attempt.callback()).await??;
    let mut reply = String::new();
    callback.read_to_string(&mut reply).await?;
    assert!(reply.starts_with("HTTP/1.1 200"));
    let (keys, id) = signed_profile(attempt.nonce.clone())?;
    server.push(200,json!({"access_token":"test-access","refresh_token":"test-refresh","id_token":id.to_string(),"token_type":"Bearer","expires_in":3600,"scope":"openid offline_access"}));
    let http = &provider.0.http;
    let credentials = attempt.exchange(http, &grant).await?;
    let fields = server.calls.lock().unwrap()[0].fields();
    assert!(
        fields["client_id"] == "client"
            && fields["redirect_uri"] == attempt.redirect
            && !fields.contains_key("client_secret")
    );
    let challenge = openidconnect::PkceCodeChallenge::from_code_verifier_sha256(
        &openidconnect::PkceCodeVerifier::new(fields["code_verifier"].clone()),
    );
    assert!(challenge.as_str() == params["code_challenge"]);
    for _ in 0..4 {
        server.discovery();
        server.push(200, json!(keys));
    }
    let mut other = registration();
    other.subject = "another".into();
    assert!(
        http.validate_identity(&credentials, "client", &attempt.nonce, Some(&other))
            .await
            .is_err()
    );
    assert!(
        http.validate_identity(&credentials, "client", &Nonce::new_random(), None)
            .await
            .is_err()
    );
    assert!(
        http.validate_identity(&credentials, "another-client", &attempt.nonce, None)
            .await
            .is_err()
    );
    let verified = http
        .validate_identity(&credentials, "client", &attempt.nonce, None)
        .await?;
    let next = provider.connect(verified, credentials).await?;
    assert!(next.connected && !next.plan_enabled);
    let status = provider.status();
    assert_eq!(status["display_name"], "Ada");
    assert_eq!(
        status["accounts"][0]["label"],
        format!("Ada · {}", &next.id[..8])
    );
    assert!(!status.to_string().contains("user@example.test"));
    assert!(run(&provider, &next, json!({"input":[]})).await.is_err());
    assert!(
        !server
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.path.starts_with("/v1/"))
    );
    Ok(())
}

#[tokio::test]
async fn simultaneous_agents_renew_once_and_restore_the_same_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Server::start().await;
    let vault = Arc::new(Memory::default());
    let provider = Provider::open(root.path(), server.http(), vault.clone())?;
    let host = provider.0.state.host.clone();
    let mut old = credentials();
    old.expires_at = 0;
    let account = provider.connect(registration(), old).await?;
    assert!(Provider::open(root.path(), server.http(), vault.clone()).is_err());
    server.push(200,json!({"access_token":"new-access","refresh_token":"new-refresh","token_type":"Bearer","expires_in":3600}));
    let (a, b) = tokio::join!(
        provider.credentials(&account),
        provider.credentials(&account)
    );
    assert!(a?.access_token == "new-access" && b?.refresh_token == "new-refresh");
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    let fields = server.calls.lock().unwrap()[0].fields();
    assert!(fields["refresh_token"] == "test-refresh" && !fields.contains_key("scope"));
    drop(provider);
    let registry = root.path().join("chatgpt/registrations.json");
    assert_eq!(
        std::fs::metadata(&registry)?.permissions().mode() & 0o777,
        0o600
    );
    let metadata = std::fs::read_to_string(&registry)?;
    assert!(
        !["new-access", "new-refresh", "test-identity"]
            .iter()
            .any(|s| metadata.contains(s))
    );
    // Registrations saved before effort selection have only these model fields.
    let mut legacy: Value = serde_json::from_str(&metadata)?;
    legacy["accounts"][0]["models"] = json!([{"slug":"gpt-6.3-astra","display_name":"GPT-6.3 Astra",
            "fast_tier":["priority","2x speed"]}]);
    std::fs::write(&registry, serde_json::to_vec(&legacy)?)?;
    let reopened = Provider::open(root.path(), server.http(), vault)?;
    assert!(reopened.0.state.host == host && reopened.status()["account"] == account.id);
    assert_eq!(
        reopened.status()["label"],
        format!("ChatGPT · {}", &account.id[..8])
    );
    assert_eq!(
        reopened.status()["effort_levels"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    assert!(reopened.status()["persistent_available"].is_null());
    assert_eq!(
        reopened.status()["models"][0]["speed_tiers"],
        json!([{"id":"priority","name":"Fast","note":"2x speed"}])
    );
    let fresh = reopened.0.state.get(&account.id)?;
    assert!(reopened.credentials(&fresh).await?.refresh_token == "new-refresh");
    Ok(())
}

#[tokio::test]
async fn a_nonrenewable_session_expires_instead_of_looping_on_failed_refresh() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let mut short = credentials();
    short.refresh_token.clear();
    short.expires_at = 0;
    provider.store(&account, short).await?;
    assert!(provider.credentials(&account).await.is_err());
    assert_eq!(provider.status()["connected"], false);
    assert!(server.calls.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_outage_of_the_authorization_service_does_not_end_a_run() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let before_work = Some(crate::Interruption::BeforeWork);
    // An early renewal is optional while the saved token still works.
    let mut soon = credentials();
    soon.expires_at = Utc::now().timestamp() + 30;
    provider.store(&account, soon).await?;
    server.push(503, json!({"error":"temporarily_unavailable"}));
    assert!(provider.credentials(&account).await?.access_token == "test-access");
    // ChatGPT rejected that token, so it cannot be used again.
    server.push(429, json!({"error":"slow_down"}));
    let mut rejected = credentials();
    rejected.expires_at = 0;
    let error = provider
        .credentials_after(&account, Some(rejected))
        .await
        .err()
        .unwrap();
    assert_eq!(crate::interruption(&error), before_work);
    let mut expired = credentials();
    expired.expires_at = 0;
    provider.store(&account, expired).await?;
    server.push(503, "<html>");
    let error = provider.credentials(&account).await.err().unwrap();
    assert_eq!(crate::interruption(&error), before_work);
    assert_eq!(provider.status()["connected"], true);
    // A refused renewal is final.
    server.push(400, json!({"error":"invalid_client"}));
    let error = provider.credentials(&account).await.err().unwrap();
    assert_eq!(crate::interruption(&error), None);
    Ok(())
}

#[tokio::test]
async fn rejected_keychain_replacement_never_replays_the_used_refresh_token() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Server::start().await;
    let vault = Arc::new(Memory::default());
    let provider = Provider::open(root.path(), server.http(), vault.clone())?;
    let mut old = credentials();
    old.expires_at = 0;
    let account = provider.connect(registration(), old).await?;
    vault.reject_write.store(true, Ordering::SeqCst);
    server.push(200,json!({"access_token":"new-access","refresh_token":"new-refresh","token_type":"Bearer","expires_in":3600}));
    let (a, b) = tokio::join!(
        provider.credentials(&account),
        provider.credentials(&account)
    );
    assert!(a.is_err() && b.is_err());
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    drop(provider);
    let reopened = Provider::open(root.path(), server.http(), vault)?;
    assert_eq!(reopened.status()["connected"], false);
    assert!(
        reopened.status()["notice"]
            .as_str()
            .unwrap()
            .contains("Sign in again")
    );
    Ok(())
}

#[tokio::test]
async fn limit_during_a_stream_pauses_the_account_across_restart() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    server.models();
    server.events(&[
        json!({"type":"response.output_text.delta","delta":"Привет"}),
        json!({"type":"response.failed","response":{
            "error":{"code":"subscription_sharing_usage_limit_exceeded","message":"Plan limit reached. test-refresh"},
            "usage":{"input_tokens":17,"output_tokens":3,"input_tokens_details":{"cached_tokens":0}}
        }}),
    ]);
    let (tx, mut rx) = mpsc::channel(4);
    let attempts = Attempts::default();
    let err = provider
        .respond_tracked(
            &account.id,
            json!({"input":[]}),
            tx,
            CancellationToken::new(),
            attempts.clone(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains(state::USAGE_URL));
    assert!(err.to_string().contains("Plan limit reached."));
    assert!(!err.to_string().contains(&credentials().refresh_token));
    assert_eq!(rx.recv().await.unwrap()["delta"], "Привет");
    assert_eq!(rx.recv().await.unwrap()["type"], "response.failed");
    assert!(matches!(
        attempts.timings(std::time::Instant::now()),
        (1, Some(_))
    ));
    assert_eq!(
        attempts.snapshot(),
        json!({
            "requests":1,"input_tokens":17,"output_tokens":3,"cached_tokens":0,
            "missing_input_tokens":0,"missing_output_tokens":0,"missing_cached_tokens":0,
            "missing_usage":0,"incomplete":0
        })
    );
    let vault = provider.0.vault.clone();
    drop(provider);
    let reopened = Provider::open(root.path(), server.http(), vault)?;
    assert_eq!(reopened.status()["usage_limited"], true);
    assert!(run(&reopened, &account, json!({"input":[]})).await.is_err());
    assert_eq!(server.calls.lock().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn quota_uses_the_exhausted_window_and_remembers_its_reset_across_restart() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    let reset = Utc::now().timestamp() + 300;
    server.models();
    server.events(&[
        json!({"type":"rate_limits","metered_limit_name":"gpt-6.3-astra","rate_limits":{
            "primary":{"used_percent":100,"window_minutes":300,"reset_at":reset},
            "secondary":{"used_percent":70,"window_minutes":10080,"reset_at":reset+1200}
        }}),
        json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}}),
    ]);
    assert!(run(&provider, &account, json!({"input":[]})).await.is_err());
    let status = provider.status();
    assert_eq!(status["usage_resets_at"], reset);
    assert_eq!(status["accounts"][0]["usage_resets_at"], reset);
    let vault = provider.0.vault.clone();
    drop(provider);
    let reopened = Provider::open(root.path(), server.http(), vault)?;
    assert_eq!(reopened.status()["usage_limited"], true);
    assert_eq!(reopened.status()["usage_resets_at"], reset);
    let after = reopened.0.state.status_at(reset);
    assert_eq!(after["usage_limited"], false);
    assert_eq!(after["accounts"][0]["usage_limited"], false);
    assert!(after["usage_resets_at"].is_null() && after["notice"].is_null());
    // Reading a slightly earlier wall clock cannot bring back a cleared pause.
    assert_eq!(reopened.status()["usage_limited"], false);
    server.models();
    server.complete(json!([]), Value::Null);
    run(&reopened, &account, json!({"input":[]})).await?;
    Ok(())
}

#[tokio::test]
async fn no_replay_after_the_first_stream_event_even_without_text() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.events(&[
        json!({"type":"response.created","response":{"output":[]}}),
        json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_unavailable"}}}),
    ]);
    server.complete(json!([]), Value::Null);
    assert!(run(&provider, &account, json!({"input":[]})).await.is_err());
    assert_eq!(provider.status()["usage"]["requests"], 1);
    Ok(())
}

#[tokio::test]
async fn an_http_failure_reporting_usage_is_charged_once_and_never_replayed() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(
        500,
        json!({
            "error":{"code":"server_error"},
            "usage":{"input_tokens":17,"output_tokens":1}
        }),
    );
    server.complete(json!([]), Value::Null);
    assert!(run(&provider, &account, json!({"input":[]})).await.is_err());
    let status = provider.status();
    assert_eq!(status["usage"]["requests"], 1);
    assert_eq!(status["usage"]["input_tokens"], 17);
    Ok(())
}

#[tokio::test]
async fn two_rejections_of_the_same_live_token_share_the_rotation() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.push(
        200,
        json!({"access_token":"another-access","refresh_token":"another-refresh",
        "token_type":"Bearer","expires_in":3600}),
    );
    let (a, b) = tokio::join!(
        provider.credentials_after(&account, Some(credentials())),
        provider.credentials_after(&account, Some(credentials()))
    );
    assert!(a?.access_token == "another-access" && b?.refresh_token == "another-refresh");
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn sign_out_cancels_streams_and_keeps_registrations_separate() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let other = provider
        .connect(
            Account::register("alternate".into(), "subject".into(), account.email.clone()),
            credentials(),
        )
        .await?;
    server.models();
    let delta = json!({"type":"response.output_text.delta","delta":"x"});
    server.push_headers(
        200,
        // Deliver one event before EOF, then fill the bounded channel.
        format!("data: {delta}\r\n\r\n").repeat(8),
        "Content-Type: text/event-stream\r\n".into(),
    );
    server.discovery();
    server.push(400, json!({"error":"unknown"}));
    let (tx, mut rx) = mpsc::channel(1);
    let runner = provider.clone();
    let id = account.id.clone();
    let attempts = Attempts::default();
    let tracked = attempts.clone();
    let task = tokio::spawn(async move {
        runner
            .respond_tracked(
                &id,
                json!({"input":[]}),
                tx,
                CancellationToken::new(),
                tracked,
            )
            .await
    });
    assert_eq!(rx.recv().await, Some(delta));
    {
        let calls = server.calls.lock().unwrap();
        assert_eq!(calls[0].encoding, "gzip"); // /models
        assert_eq!(calls[1].auth, "Bearer test-access");
        assert_eq!(calls[1].encoding, "identity"); // /responses
    }
    let pending = attempts.snapshot();
    assert_eq!(pending["requests"], 1);
    assert_eq!(pending["incomplete"], 1);
    provider
        .command("logout", json!({"account":account.id}))
        .await?;
    assert!(task.await?.is_err());
    assert_eq!(attempts.snapshot(), pending);
    assert!(provider.read(&account).await?.is_none());
    assert!(provider.read(&other).await?.is_some());
    assert_eq!(provider.status()["account"], other.id);
    let disconnected = provider.0.state.get(&account.id)?;
    assert!(!disconnected.connected && disconnected.notice.unwrap().contains("not confirmed"));
    assert_eq!(json!(disconnected.usage)["requests"], 1);
    assert_eq!(json!(disconnected.usage)["missing_usage"], 1);
    assert!(
        server.calls.lock().unwrap().last().unwrap().fields()["token_type_hint"] == "refresh_token"
    );
    Ok(())
}

#[tokio::test]
async fn full_saved_usage_counters_do_not_wrap_or_block_a_response() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    let vault = provider.0.vault.clone();
    drop(provider);
    let path = root.path().join("chatgpt/registrations.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let usage = &mut saved["accounts"][0]["usage"];
    usage["requests"] = json!(u64::MAX);
    usage["missing_cached_tokens"] = json!(u64::MAX);
    std::fs::write(&path, serde_json::to_vec(&saved)?)?;

    let reopened = Provider::open(root.path(), server.http(), vault)?;
    server.models();
    server.complete(json!([]), json!({"input_tokens":5,"output_tokens":2}));
    run(&reopened, &account, json!({"input":[]})).await?;

    let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let usage = &saved["accounts"][0]["usage"];
    assert_eq!(usage["requests"], u64::MAX);
    assert_eq!(usage["missing_cached_tokens"], u64::MAX);
    assert_eq!(usage["input_tokens"], 5);
    assert_eq!(usage["output_tokens"], 2);
    assert_eq!(usage["missing_usage"], 0);
    Ok(())
}

#[tokio::test]
async fn concurrent_runs_keep_partial_token_counts_and_distinct_cache_gaps() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.events(&[json!({"type":"response.incomplete","response":{
        "incomplete_details":{"reason":"content_filter"},
        "usage":{"input_tokens":10,"input_tokens_details":{"cached_tokens":4}}
    }})]);
    for _ in 0..3 {
        server.complete(json!([]), json!({"input_tokens":5,"output_tokens":0}));
    }
    let a = Attempts::default();
    let b = Attempts::default();
    let (tx, _rx) = mpsc::channel(4);
    let call = |attempts| {
        provider.respond_tracked(
            &account.id,
            json!({"input":[]}),
            tx.clone(),
            CancellationToken::new(),
            attempts,
        )
    };
    assert!(call(a.clone()).await.is_err());
    let (one, two, three) = tokio::join!(call(a.clone()), call(a.clone()), call(b.clone()));
    one?;
    two?;
    three?;
    assert_eq!(
        a.snapshot(),
        json!({
            "requests":3,"input_tokens":20,"output_tokens":0,"cached_tokens":4,
            "missing_input_tokens":0,"missing_output_tokens":1,"missing_cached_tokens":2,
            "missing_usage":1,"incomplete":3
        })
    );
    assert_eq!(
        b.snapshot(),
        json!({
            "requests":1,"input_tokens":5,"output_tokens":0,"cached_tokens":0,
            "missing_input_tokens":0,"missing_output_tokens":0,"missing_cached_tokens":1,
            "missing_usage":0,"incomplete":1
        })
    );
    assert_eq!(provider.status()["usage"]["requests"], 4);
    Ok(())
}

#[tokio::test]
async fn interrupted_or_incomplete_responses_never_verify_chat() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.events(&[json!({"type":"response.output_text.delta","delta":"OK"})]);
    server.events(&[json!({"type":"response.incomplete","response":{
        "incomplete_details":{"reason":"content_filter"},"usage":{"input_tokens":10}}})]);
    server.complete(
        json!([{"type":"message","content":[{"type":"output_text","text":"Unexpected"}]}]),
        Value::Null,
    );
    for expected in ["interrupted", "response.incomplete"] {
        let err = run(&provider, &account, json!({"input":[]}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains(expected));
        assert_eq!(provider.status()["capabilities"]["chat"], "Not tested");
    }
    run(&provider, &account, json!({"input":[]})).await?;
    assert_eq!(provider.status()["capabilities"]["chat"], "Verified");
    assert_eq!(provider.status()["usage"]["missing_output_tokens"], 3);
    Ok(())
}

#[tokio::test]
async fn no_visible_astra_requires_an_explicit_visible_choice() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.push(
        200,
        json!({"models":[
            {"visibility":"hide","slug":"gpt-6.3-astra","display_name":"GPT-6.3 Astra"},
            {"visibility":"list","slug":"other","display_name":"Other",
             "supported_reasoning_levels":["none","minimal","medium"],
             "default_reasoning_level":"medium","context_window":64000}
        ]}),
    );
    let attempts = Attempts::default();
    let (tx, _rx) = mpsc::channel(1);
    let err = provider
        .respond_tracked(
            &account.id,
            json!({"input":[]}),
            tx,
            CancellationToken::new(),
            attempts.clone(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("unavailable"));
    assert!(provider.status()["model"].is_null());
    assert_eq!(attempts.snapshot()["requests"], 0);
    for rejected in [
        json!({"input":[],"model":"gpt-6.3-astra"}),
        json!({"input":[],"model":"other","reasoning":{"effort":"high"}}),
    ] {
        assert!(run(&provider, &account, rejected).await.is_err());
    }
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    server.complete(json!([]), Value::Null);
    run(
        &provider,
        &account,
        json!({"input":[],"model":"other","reasoning":{"effort":"minimal"},
               "instructions":"## Communication\nReply briefly."}),
    )
    .await?;
    let status = provider.status();
    let model = &status["models"][0];
    assert_eq!(model["context_window"], 64000);
    assert_eq!(model["effort_levels"], json!(["none", "minimal", "medium"]));
    assert_eq!(model["default_effort"], "medium");
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let request = calls[1].json();
    assert_eq!(request["model"], "other");
    assert_eq!(request["reasoning"]["effort"], "minimal");
    let instructions = request["instructions"].as_str().unwrap();
    assert!(instructions.contains("Other (model ID other)"));
    assert!(instructions.ends_with("\n\n## Communication\nReply briefly."));
    Ok(())
}

#[tokio::test]
async fn billing_uses_only_the_selected_catalog_effort() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.push(200,json!({"models":[{"visibility":"list","slug":"gpt-6.3-astra","display_name":"GPT-6.3 Astra",
        "supported_reasoning_levels":[{"effort":"low"},{"effort":"xhigh"},{"effort":"persistent"}],
        "default_reasoning_level":"low"
    }]}));
    server.complete(json!([]), Value::Null);
    let status = provider.command("models", json!({})).await?;
    assert_eq!(status["effort_levels"], json!(["low", "xhigh"]));
    assert_eq!(status["default_effort"], "low");
    assert_eq!(status["persistent_available"], true);
    assert_ne!(status["capabilities"]["persistent"], "Verified");
    for invalid in ["max", "none", "persistent"] {
        assert!(
            run(
                &provider,
                &account,
                json!({"input":[],"reasoning":{"effort":invalid}})
            )
            .await
            .is_err()
        );
    }
    let mut mixed = persistent_request();
    mixed["reasoning"]["effort"] = json!("low");
    assert!(run(&provider, &account, mixed).await.is_err());
    run(
        &provider,
        &account,
        json!({"input":[],"reasoning":{"effort":"xhigh"}}),
    )
    .await?;
    server.events(&[json!({"type":"response.completed","response":{
        "reasoning":{"effort":"low"},"output":[{"type":"message","content":[{"text":"Downgraded"}]}]
    }})]);
    assert!(
        run(
            &provider,
            &account,
            json!({"input":[],"reasoning":{"effort":"xhigh"}})
        )
        .await
        .is_err()
    );
    assert_eq!(provider.status()["capabilities"]["chat"], "Not tested");
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1].json()["reasoning"], json!({"effort":"xhigh"}));
    Ok(())
}

#[tokio::test]
async fn an_expired_or_replaced_deadline_does_not_authorize_further_work() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let expired = json!({"type":"reasoning_deadline","deadline":(Utc::now()-chrono::Duration::minutes(1)).to_rfc3339()});
    let mut request = persistent_request();
    request["input"]
        .as_array_mut()
        .unwrap()
        .push(expired.clone());
    assert!(run(&provider, &account, request.clone()).await.is_err());
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    server.complete(json!([expired]), Value::Null);
    assert!(
        run(&provider, &account, persistent_request())
            .await
            .is_err()
    );
    assert_ne!(provider.status()["capabilities"]["persistent"], "Verified");
    request["input"][1]["deadline"] = json!((Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
    server.complete(json!([{"type":"reasoning_deadline","deadline":(Utc::now()+chrono::Duration::hours(24)).to_rfc3339()}]),Value::Null);
    assert!(run(&provider, &account, request).await.is_err());
    assert_eq!(server.calls.lock().unwrap().len(), 3);
    Ok(())
}

#[tokio::test]
async fn plan_windows_only_follow_their_own_session_and_authentic_metadata() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let now = Utc::now().timestamp();
    server.push_headers(200,json!({"models":[{"slug":"gpt-6.3-astra","display_name":"GPT-6.3 Astra","visibility":"list"}]}),
        format!("x-codex-primary-used-percent: 14.5\r\nx-codex-primary-window-minutes: 300\r\nx-codex-primary-reset-at: {}\r\nx-ratelimit-remaining-tokens: 1\r\n",now+300));
    let status = provider.command("models", json!({})).await?;
    assert_eq!(status["limits"]["account"], account.id);
    assert_eq!(status["limits"]["windows"][0]["period"], "fiveHours");
    assert_eq!(status["limits"]["windows"][0]["remaining"], 85.5);
    server.events(&[
        json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":16,"window_minutes":300,"reset_at":now+300},
            "secondary":{"used_percent":42,"window_minutes":10080,"reset_at":now+86400}}}),
        json!({"type":"codex.rate_limits","limit_name":"other","rate_limits":{"primary":{"used_percent":75,"window_minutes":300}}}),
        json!({"type":"response.output_text.delta","delta":"fixture","rate_limits":{"primary":{"used_percent":99,"window_minutes":300}}}),
        json!({"type":"response.completed","response":{"output":[]}})
    ]);
    run(&provider, &account, json!({"input":[]})).await?;
    let windows = provider.status()["limits"]["windows"].clone();
    assert_eq!(windows[0]["remaining"], 84.0);
    assert_eq!(windows[1]["period"], "weekly");
    assert_eq!(windows[1]["resets_at"], now + 86400);
    let other = provider
        .connect(
            Account::register("other".into(), "subject".into(), account.email.clone()),
            credentials(),
        )
        .await?;
    assert!(provider.status()["limits"].is_null());
    provider.0.state.select(&account).await?;
    assert_eq!(provider.status()["limits"]["windows"], windows);
    server.discovery();
    server.push(200, "");
    let logged_out = provider
        .command("logout", json!({"account":account.id}))
        .await?;
    assert!(logged_out["limits"].is_null());
    assert!(provider.read(&other).await?.is_some());
    Ok(())
}

mod steering;
