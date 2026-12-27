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
use rand::SeedableRng;
use reqwest::Url;
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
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
    // A deterministic, short-lived issuer exists only inside this fixture.
    let key = rsa::RsaPrivateKey::new(&mut rand::rngs::StdRng::seed_from_u64(19), 2048)?;
    let signing = CoreRsaPrivateSigningKey::from_pem(
        &key.to_pkcs1_pem(LineEnding::LF)?,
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
async fn catalog_restores_only_the_matching_saved_display_name() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    let (_, id) = signed_profile(Nonce::new_random())?;
    let mut saved = credentials();
    saved.id_token = id.to_string();
    let mut other = account.clone();
    other.client_id = "different-workspace".into();
    assert_eq!(saved.saved_display_name(&other), None);
    provider.store(&account, saved).await?;
    assert!(provider.status()["display_name"].is_null());
    server.models();
    let status = provider
        .command("models", json!({"account":account.id}))
        .await?;
    assert_eq!(status["display_name"], "Ada");
    assert_eq!(status["account"], account.id);
    let vault = provider.0.vault.clone();
    drop(provider);
    let reopened = Provider::open(root.path(), server.http(), vault)?;
    assert_eq!(reopened.status()["display_name"], "Ada");
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    Ok(())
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
async fn a_failed_renewal_after_a_rejected_token_keeps_its_cause() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(401, json!({"error":{"code":"invalid_token"}}));
    server.push(503, json!({"error":"temporarily_unavailable"}));
    let error = run(&provider, &account, json!({"input":[]}))
        .await
        .unwrap_err();
    assert_eq!(
        crate::interruption(&error),
        Some(crate::Interruption::BeforeWork)
    );
    let error = error.to_string();
    assert!(
        error.contains("HTTP 401") && error.contains("HTTP 503"),
        "{error}"
    );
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
async fn only_a_successful_check_again_clears_quota_and_web_refusal() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(
        403,
        json!({"error":{"code":"subscription_sharing_unsupported_capability"}}),
    );
    let web = json!({"input":[],"tools":[{"type":"web_search"}]});
    assert!(run(&provider, &account, web).await.is_err());
    assert_eq!(
        provider.status()["capabilities"]["web_search"],
        "Unavailable"
    );
    server.push(
        429,
        json!({"error":{"code":"subscription_sharing_usage_limit_exceeded"}}),
    );
    assert!(run(&provider, &account, json!({"input":[]})).await.is_err());
    server.push(200, json!({"wrong":"catalog"}));
    assert!(provider.command("models", json!({})).await.is_err());
    assert_eq!(provider.status()["usage_limited"], true);
    server.models();
    let checked = provider.command("models", json!({})).await?;
    assert_eq!(checked["usage_limited"], false);
    assert!(checked["notice"].is_null());
    assert_eq!(checked["capabilities"]["web_search"], "Not tested");
    assert_eq!(server.calls.lock().unwrap().len(), 5);
    Ok(())
}

#[tokio::test]
async fn opening_usage_during_a_background_check_shares_the_result() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models(); // A successful check may omit all plan windows.
    let background = provider.command("limits", json!({"account":account.id}));
    let open = provider.command("limits", json!({"account":account.id,"if_stale":true}));
    let (first, second) = tokio::join!(biased; background, open);
    assert_eq!(first?["limits_reported"], false);
    assert_eq!(second?["limits_reported"], false);
    assert_eq!(server.calls.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn checking_limits_reads_fresh_metadata_without_resuming_or_changing_models() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let args = json!({"account":account.id});
    server.models();
    provider.command("models", args.clone()).await?;
    server.push(
        429,
        json!({"error":{"code":"subscription_sharing_usage_limit_exceeded"}}),
    );
    assert!(run(&provider, &account, json!({"input":[]})).await.is_err());
    let before = provider.status();
    assert_eq!(before["usage_limited"], true);
    assert!(
        provider
            .command("limits", json!({"account":"other"}))
            .await
            .is_err()
    );

    server.push_headers(
        200,
        json!({"models":[], "rate_limits":{"secondary":{"used_percent":12,"window_minutes":10080}}}),
        "x-codex-primary-used-percent: 40\r\nx-codex-primary-window-minutes: 300\r\n".into(),
    );
    let checked = provider.command("limits", args.clone()).await?;
    assert_eq!(checked["limits_reported"], true);
    assert_eq!(checked["limits"]["account"], account.id);
    assert_eq!(checked["limits"]["windows"][0]["remaining"], 60.0);
    assert_eq!(checked["limits"]["windows"][1]["remaining"], 88.0);
    server.models();
    let absent = provider.command("limits", args).await?;
    assert_eq!(absent["limits_reported"], false);
    assert_eq!(absent["limits"], checked["limits"]);
    assert_eq!(absent["usage_limited"], true);
    assert_eq!(absent["models"], before["models"]);
    assert_eq!(absent["usage"], before["usage"]);
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert!(
        calls[2..]
            .iter()
            .all(|call| call.path == "/v1/models" && !call.auth.is_empty())
    );
    Ok(())
}

#[tokio::test]
async fn a_catalog_quota_error_with_an_elapsed_reset_does_not_block_inference() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.push(
        429,
        json!({"error":{
            "code":"subscription_sharing_usage_limit_exceeded",
            "resets_at":Utc::now().timestamp()-1
        }}),
    );
    assert!(provider.command("models", json!({})).await.is_err());
    assert_eq!(provider.status()["usage_limited"], false);
    server.models();
    server.complete(json!([]), Value::Null);
    run(&provider, &account, json!({"input":[]})).await?;
    Ok(())
}

#[tokio::test]
async fn a_refused_check_again_does_not_erase_a_confirmed_reset() -> Result<()> {
    let (_root, server, provider, _account) = fixture().await?;
    let reset = Utc::now().timestamp() + 300;
    server.push(
        429,
        json!({"error":{
            "code":"subscription_sharing_usage_limit_exceeded","resets_at":reset
        }}),
    );
    server.push_headers(
        429,
        json!({"error":{"code":"subscription_sharing_usage_limit_exceeded"}}),
        "Retry-After: 45\r\n".into(),
    );
    for _ in 0..2 {
        assert!(provider.command("models", json!({})).await.is_err());
        assert_eq!(provider.status()["usage_resets_at"], reset);
    }
    Ok(())
}

#[tokio::test]
async fn transient_admission_failures_do_not_disable_persistent() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    for status in [500, 502, 504] {
        server.push(
            status,
            json!({"error":{"code":"server_error","message":"Clock unavailable."}}),
        );
    }
    let err = run(&provider, &account, persistent_request())
        .await
        .unwrap_err();
    assert_eq!(
        provider.status()["capabilities"]["persistent"],
        "Not tested"
    );
    assert!(err.to_string().contains("HTTP 504"));
    assert_eq!(provider.status()["usage"]["requests"], 3);
    Ok(())
}

#[tokio::test]
async fn nonquota_throttling_and_structured_503_can_retry_before_streaming() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(429, json!({"error":{"code":"rate_limit_exceeded"}}));
    server.push(503, json!({"error":{"code":"server_error"}}));
    server.complete(json!([]), Value::Null);
    run(&provider, &account, json!({"input":[]})).await?;
    assert_eq!(provider.status()["usage_limited"], false);
    assert_eq!(provider.status()["usage"]["requests"], 3);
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
async fn throttling_inside_a_stream_is_an_interruption_and_a_plan_limit_is_not() -> Result<()> {
    for (code, expected) in [
        ("rate_limit_exceeded", Some(Interruption::Midway)),
        ("insufficient_quota", None),
    ] {
        let (_root, server, provider, account) = fixture().await?;
        server.models();
        server.events(&[
            json!({"type":"response.created","response":{"output":[]}}),
            json!({"type":"response.failed","response":{"error":{"code":code}}}),
        ]);
        let error = run(&provider, &account, json!({"input":[]}))
            .await
            .unwrap_err();
        assert_eq!(interruption(&error), expected, "{code}: {error}");
        assert_eq!(provider.status()["usage"]["requests"], 1);
    }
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
async fn rejected_live_tokens_rotate_once_per_operation_before_expiry() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let rejected = json!({"error":{"code":"invalid_token"}});
    server.push(401, &rejected);
    server.push(
        200,
        json!({"access_token":"a2","refresh_token":"r2","token_type":"Bearer","expires_in":3600}),
    );
    server.models();
    server.push(401, &rejected);
    server.push(
        200,
        json!({"access_token":"a3","refresh_token":"r3","token_type":"Bearer","expires_in":3600}),
    );
    server.push(401, &rejected);
    let err = run(&provider, &account, json!({"input":[]}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("HTTP 401"));
    assert_eq!(provider.status()["usage"]["requests"], 2);
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert!(calls[1].fields()["refresh_token"] == "test-refresh");
    assert!(calls[2].auth == "Bearer a2" && calls[3].auth == "Bearer a2");
    assert!(calls[4].fields()["refresh_token"] == "r2" && calls[5].auth == "Bearer a3");
    Ok(())
}

#[tokio::test]
async fn ordinary_errors_include_provider_explanations_without_helix_tokens() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let reason = format!("{} Use an input array.", "Ошибка. ".repeat(75));
    server.push(
        400,
        json!({"detail":{
            "message": format!("{reason} Authorization: Bearer test-access"),
            "param": "test-identity", "code":"invalid_request_error"
        }}),
    );
    let error = run(&provider, &account, json!({"input":[]}))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(&reason));
    assert!(!error.contains("test-access") && !error.contains("test-identity"));
    Ok(())
}

#[tokio::test]
async fn network_errors_explain_the_underlying_cause_without_the_request_url() -> Result<()> {
    let (_root, server, provider, _account) = fixture().await?;
    drop(server);
    let err = provider.command("models", json!({})).await.unwrap_err();
    assert_eq!(
        crate::interruption(&err),
        Some(crate::Interruption::BeforeWork)
    );
    let err = err.to_string();
    assert!(err.contains("os error 2"), "{err}");
    assert!(!err.contains("fixture.invalid"));
    Ok(())
}

#[tokio::test]
async fn a_refused_plan_check_stops_after_bounded_retries() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    for _ in 0..3 {
        server.push(
            503,
            json!({"error":{"code":"subscription_sharing_usage_unavailable"}}),
        );
    }
    let attempts = Attempts::default();
    let (tx, _rx) = mpsc::channel(1);
    let error = provider
        .respond_tracked(
            &account.id,
            json!({"input":[]}),
            tx,
            CancellationToken::new(),
            attempts.clone(),
        )
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("subscription_sharing_usage_unavailable")
    );
    assert_eq!(
        crate::interruption(&error),
        Some(crate::Interruption::BeforeWork)
    );
    assert_eq!(server.calls.lock().unwrap().len(), 4);
    assert_eq!(provider.status()["usage"]["requests"], 3);
    assert_eq!(attempts.snapshot()["requests"], 3);
    assert_eq!(attempts.snapshot()["incomplete"], 3);
    assert_eq!(provider.status()["connected"], true);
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
async fn search_diagnostics_include_a_reason_for_admission_and_stream_errors() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let query = json!({"input":[],"tools":[{"type":"web_search"}]});
    server.push(
        400,
        json!({"error":{
            "code":"invalid_request_error","param":"tools[0]",
            "message":"Web search is disabled for this workspace. Authorization: Bearer private"
        }}),
    );
    let err = run(&provider, &account, query.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("HTTP 400")
            && err.contains("invalid_request_error")
            && err.contains("tools[0]")
    );
    assert!(err.contains("Web search is disabled for this workspace."));
    assert!(!err.contains("private") && !err.contains("Authorization"));

    server.events(&[json!({"type":"response.failed","response":{"error":{
        "code":"server_error","param":credentials().access_token,
        "message":"Search backend unavailable. https://example.invalid/?token=hidden"
    }}})]);
    let err = run(&provider, &account, query)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("server_error") && err.contains("Search backend unavailable."));
    assert!(!err.contains("hidden") && !err.contains(&credentials().access_token));
    Ok(())
}

#[tokio::test]
async fn a_search_needs_a_safe_public_citation_to_count_as_verified() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    for url in [
        "file:///private/fixture",
        "https://www.iana.org/help/example-domains",
    ] {
        server.complete(json!([
            {"type":"web_search_call","status":"completed","action":{"type":"search","query":"IANA example domains"}},
            {"type":"message","phase":"final_answer","content":[{"type":"output_text","text":"Источник IANA.",
                "annotations":[{"type":"url_citation","url":url,"title":"IANA","start_index":9,"end_index":13}]}]}
        ]),Value::Null);
    }
    let args = json!({"input":[{"role":"user","content":"Look up example domains."}],"tools":[{"type":"web_search"}]});
    run(&provider, &account, args.clone()).await?;
    assert_eq!(
        provider.status()["capabilities"]["web_search"],
        "Not tested"
    );
    run(&provider, &account, args).await?;
    assert_eq!(provider.status()["capabilities"]["web_search"], "Verified");
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls[1].json()["tools"], json!([{"type":"web_search"}]));
    assert_eq!(calls[1].json()["input"].as_array().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn native_media_reaches_the_plan_and_only_definite_refusals_are_reported() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let body = json!({
        "input":[{"role":"user","content":[
            {"type":"input_text","text":"Inspect these recordings."},
            {"type":"input_audio","audio_url":"data:audio/wav;base64,AA=="},
            {"type":"input_video_reference","execution":"client","video_id":"source"}
        ]}],
        "tools":[{"type":"video_read","execution":"client"},{"type":"web_search"},{"type":"function","name":"jobs"}]
    });
    let call = json!({"type":"video_metadata_call","execution":"client","call_id":"meta","video_id":"source"});
    server.complete(json!([call]), Value::Null);
    let reply = run(&provider, &account, body.clone()).await?;
    assert_eq!(reply["output"][0], call);
    let request = server.calls.lock().unwrap()[1].json();
    assert_eq!(request["input"], body["input"]);
    assert_eq!(request["tools"][0]["type"], "namespace");
    assert_eq!(request["tools"][0]["name"], "helix");
    assert_eq!(request["tools"][1], body["tools"][1]);
    assert_eq!(request["tools"][2], body["tools"][0]);

    let invalid = json!({"error":{"code":"invalid_value","param":"input[0].content[1].type",
        "message":"Invalid input: data:audio/wav;base64,AA=="}});
    let refusals = [
        (
            json!({"error":{"code":"unsupported_tool","param":"tools[2].type"}}),
            Some("video"),
        ),
        (invalid.clone(), Some("audio")),
        (
            json!({"error":{"code":"subscription_sharing_unsupported_capability","message":"Audio/video input is not supported."}}),
            Some("both"),
        ),
        (
            json!({"error":{"code":"unsupported_tool","param":"tools[0].type"}}),
            None,
        ),
        (
            json!({"error":invalid["error"],"usage":{"input_tokens":3}}),
            None,
        ),
    ];
    for (failure, expected) in &refusals {
        server.push(400, failure);
        let error = run(&provider, &account, body.clone()).await.unwrap_err();
        assert_eq!(rejected_media(&error), *expected, "{error}");
        assert!(!error.to_string().contains("AA=="));
    }
    assert_eq!(server.calls.lock().unwrap().len(), 2 + refusals.len());
    Ok(())
}

#[tokio::test]
async fn a_real_continuation_preserves_the_native_deadline_and_usage() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let first = json!([
        {"type":"reasoning_deadline","deadline":(Utc::now()+chrono::Duration::hours(24)).to_rfc3339()},
        {"type":"reasoning","encrypted_content":"fixture"},
        {"type":"message","phase":"commentary","content":[{"type":"output_text","text":"Checking."}]},
        {"type":"function_call","call_id":"local","name":"jobs","namespace":"helix","arguments":"{}"}
    ]);
    server.complete(
        first.clone(),
        json!({"input_tokens":50,"output_tokens":4,"input_tokens_details":{"cached_tokens":25}}),
    );
    server.complete(json!([{"type":"message","phase":"final_answer","content":[{"type":"output_text","text":"OK"}]}]),
        json!({"input_tokens":200,"output_tokens":5,"input_tokens_details":{"cached_tokens":150}}));
    let mut request = persistent_request();
    request["tools"].as_array_mut().unwrap().push(json!({
        "type":"video_read","execution":"client"
    }));
    let response = run(&provider, &account, request.clone()).await?;
    let input = request["input"].as_array_mut().unwrap();
    input.extend(response["output"].as_array().unwrap().iter().cloned());
    input.push(json!({"type":"function_call_output","call_id":"local","output":"[]"}));
    run(&provider, &account, request).await?;
    let status = provider.status();
    assert_eq!(status["persistent_available"], true);
    assert_eq!(status["capabilities"]["persistent"], "Verified");
    assert_eq!(status["usage"]["cache_ratio"], 0.7);
    assert_eq!(status["models"][0]["slug"], "other");
    assert_eq!(status["model"], "server-astra");
    let calls = server.calls.lock().unwrap();
    assert!(calls.iter().all(|r| r.auth == "Bearer test-access"));
    let body = calls[2].json();
    assert_eq!(body["model"], "server-astra");
    assert!(
        body["instructions"]
            .as_str()
            .unwrap()
            .contains("GPT-6.3 Astra (model ID server-astra)")
    );
    assert_eq!(body["instructions"], calls[1].json()["instructions"]);
    assert_eq!(body["tools"], calls[1].json()["tools"]);
    assert_eq!(body["tools"][0]["type"], "namespace");
    assert_eq!(body["tools"][1]["type"], "clock");
    assert_eq!(body["tools"][2]["type"], "video_read");
    assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
    assert!(body["store"] == false && body["stream"] == true && body.get("background").is_none());
    assert_eq!(
        &body["input"].as_array().unwrap()[1..5],
        first.as_array().unwrap()
    );
    assert_eq!(body["input"][5]["call_id"], "local");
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
async fn persistent_is_attempted_without_a_probe_and_never_silently_substituted() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.complete(
        json!([{"type":"function_call","name":"workspace","call_id":"unconfirmed"}]),
        json!({"input_tokens":4,"output_tokens":1}),
    );
    let status = provider.command("models", json!({})).await?;
    assert!(status["persistent_available"].is_null());
    assert_eq!(
        status["effort_levels"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    let error = run(&provider, &account, persistent_request())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("deadline"));
    let status = provider.status();
    assert_eq!(status["persistent_available"], false);
    assert_eq!(status["capabilities"]["persistent"], "Unavailable");
    assert_eq!(status["usage"]["input_tokens"], 4);
    assert!(provider.model_status(&account.id, Some("other"))?["persistent_available"].is_null());
    assert!(
        run(&provider, &account, persistent_request())
            .await
            .is_err()
    );
    assert_eq!(server.calls.lock().unwrap().len(), 2);
    let mut other = persistent_request();
    other["model"] = json!("other");
    let deadline = (Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    server.complete(
        json!([{"type":"reasoning_deadline","deadline":deadline}]),
        Value::Null,
    );
    run(&provider, &account, other).await?;
    assert_eq!(
        provider.model_status(&account.id, Some("other"))?["capabilities"]["persistent"],
        "Verified"
    );
    assert_eq!(provider.status()["persistent_available"], false);
    Ok(())
}

#[tokio::test]
async fn a_clock_refusal_is_distinct_from_an_unrelated_unsupported_tool() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    for index in [0, 1] {
        server.push(400,json!({"error":{"code":"subscription_sharing_unsupported_capability","param":format!("tools[{index}].type")}}));
    }
    assert!(
        run(&provider, &account, persistent_request())
            .await
            .is_err()
    );
    assert!(provider.status()["persistent_available"].is_null());
    let error = run(&provider, &account, persistent_request())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Persistent"));
    assert_eq!(provider.status()["persistent_available"], false);
    server.models();
    let refreshed = provider.command("models", json!({})).await?;
    assert!(refreshed["persistent_available"].is_null());
    Ok(())
}

#[tokio::test]
async fn inference_reads_the_selected_meter_when_default_headers_are_missing() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push_headers(
        200,
        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[]}}\r\n\r\n",
        concat!(
            "x-codex-astra-limit-name: GPT-6.3 Astra\r\n",
            "x-codex-astra-primary-used-percent: 62.5\r\n",
            "x-codex-astra-primary-window-minutes: 10080\r\n",
            "x-codex-other-primary-used-percent: 100\r\n",
            "x-codex-other-secondary-used-percent: 100\r\n",
        )
        .into(),
    );
    run(&provider, &account, json!({"input":[]})).await?;
    let status = provider.status();
    let windows = &status["limits"]["windows"];
    assert_eq!(windows[0]["remaining"], 37.5);
    assert_eq!(windows[0]["period"], "weekly");
    assert_eq!(windows.as_array().unwrap().len(), 1);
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

#[tokio::test]
async fn a_sparse_completion_retains_finished_items_in_output_order() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let search = json!({"type":"web_search_call","status":"completed","action":{"type":"search","query":"RFC 9110"}});
    let message = json!({"type":"message","content":[{"text":"HTTP Semantics","annotations":[{"type":"url_citation","url":"https://www.rfc-editor.org/rfc/rfc9110"}]}]});
    server.events(&[
        json!({"type":"response.output_item.done","output_index":1,"item":message}),
        json!({"type":"response.output_item.done","output_index":0,"item":search}),
        json!({"type":"response.completed","response":{"status":"completed","output":[]}}),
    ]);
    let (tx, mut rx) = mpsc::channel(4);
    let response = provider
        .respond(
            &account.id,
            json!({"input":[],"tools":[{"type":"web_search"}]}),
            tx,
            CancellationToken::new(),
        )
        .await?;
    assert_eq!(rx.recv().await.unwrap()["item"], message);
    assert_eq!(rx.recv().await.unwrap()["item"], search);
    assert!(
        rx.recv().await.is_none(),
        "Completion must be delivered only once"
    );
    assert_eq!(response["output"], json!([search, message]));
    assert_eq!(provider.status()["capabilities"]["web_search"], "Verified");
    Ok(())
}

#[tokio::test]
async fn unsupported_optional_fields_retry_only_before_work_without_changing_the_selected_mode()
-> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(
        400,
        json!({"error":{"code":"unsupported_parameter","param":"reasoning.summary"}}),
    );
    server.push(403,json!({"error":{"code":"subscription_sharing_unsupported_capability","param":"tools[1].type","message":"Web search is not enabled."}}));
    let output = json!([{"type":"message","content":[{"text":"Done"}]}]);
    server.complete(output.clone(), Value::Null);
    server.complete(output, Value::Null);
    let body = json!({"input":[],"reasoning":{"summary":"auto","effort":"high"},
        "tools":[{"type":"function","name":"jobs"},{"type":"web_search"}],
        "include":["web_search_call.action.sources"]});
    run(&provider, &account, body.clone()).await?;
    run(&provider, &account, body).await?;
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[1].json()["reasoning"]["summary"], "auto");
    assert_eq!(calls[2].json()["tools"][1]["type"], "web_search");
    for call in &calls[3..] {
        let request = call.json();
        assert_eq!(request["tools"][0]["type"], "namespace");
        assert_eq!(request["reasoning"], json!({"effort":"high"}));
        assert_eq!(request["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(request["model"], "server-astra");
    }
    Ok(())
}

#[tokio::test]
async fn speeds_come_from_the_catalog_and_a_refusal_continues_at_normal_speed() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.push(
        200,
        json!({"models":[{"visibility":"list","slug":"gpt-6.2-astra","display_name":"GPT-6.2 Astra",
        "service_tiers":[{"id":"default","name":"Standard"},
            {"id":"priority","name":"Fast","description":"1.5x speed, more usage"},
            {"id":"ultrafast"},{"id":"ultrafast","name":"Again"},{"name":"No id"}]}]}),
    );
    let status = provider.command("models", json!({})).await?;
    assert_eq!(
        status["models"][0]["speed_tiers"],
        json!([{"id":"priority","name":"Fast","note":"1.5x speed, more usage"},
            {"id":"ultrafast","name":"Ultrafast","note":""}])
    );
    let output = json!([{"type":"message","content":[{"text":"Done"}]}]);
    server.complete(output.clone(), Value::Null);
    server.push(
        400,
        json!({"error":{"code":"unsupported_parameter","param":"service_tier"}}),
    );
    for _ in 0..3 {
        server.complete(output.clone(), Value::Null);
    }
    let body = json!({"input":[],"model":"gpt-6.2-astra","service_tier":"priority"});
    for _ in 0..3 {
        run(&provider, &account, body.clone()).await?;
    }
    // Refusing one speed leaves the other.
    run(
        &provider,
        &account,
        json!({"input":[],"model":"gpt-6.2-astra","service_tier":"ultrafast"}),
    )
    .await?;
    assert_eq!(
        provider.status()["models"][0]["speed_tiers"],
        json!([{"id":"ultrafast","name":"Ultrafast","note":""}])
    );
    let calls = server.calls.lock().unwrap();
    let tiers: Vec<_> = calls[1..]
        .iter()
        .map(|c| c.json()["service_tier"].clone())
        .collect();
    assert_eq!(
        tiers,
        [
            json!("priority"),
            json!("priority"),
            Value::Null,
            Value::Null,
            json!("ultrafast")
        ]
    );
    Ok(())
}

#[tokio::test]
async fn rejecting_the_search_source_list_does_not_disable_web_search() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    server.push(
        400,
        json!({"error":{"code":"unsupported_value","param":"include[0]",
        "message":"web_search_call.action.sources is not supported"}}),
    );
    server.complete(json!([
        {"type":"web_search_call","status":"completed"},
        {"type":"message","content":[{"text":"A reference","annotations":[{"type":"url_citation","url":"https://example.org/"}]}]}
    ]), Value::Null);
    run(
        &provider,
        &account,
        json!({"input":[],"tools":[{"type":"web_search"},{"type":"function","name":"jobs"}],
        "include":["web_search_call.action.sources"]}),
    )
    .await?;
    let request = server.calls.lock().unwrap().last().unwrap().json();
    assert_eq!(request["tools"][1]["type"], "web_search");
    assert_eq!(request["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(provider.status()["capabilities"]["web_search"], "Verified");
    Ok(())
}

#[tokio::test]
async fn a_request_that_is_too_long_is_told_from_other_refusals() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let body = json!({"input":[{"role":"user","content":"Hi"}]});
    let long = "Your input exceeds the context window of this model.";
    let refusals = [
        (json!({"code":"context_length_exceeded"}), true),
        (json!({"code":"invalid_request_error","message":long}), true),
        (
            json!({"code":"invalid_value","message":"The context window setting is unknown."}),
            false,
        ),
        (json!({"code":"insufficient_quota","message":long}), false),
    ];
    for (error, expected) in &refusals {
        server.push(400, json!({"error":error}));
        let found = run(&provider, &account, body.clone()).await.unwrap_err();
        assert_eq!(crate::too_long(&found), *expected, "{found}");
    }
    server.events(&[json!({"type":"response.failed","response":{"error":refusals[0].0}})]);
    let found = run(&provider, &account, body).await.unwrap_err();
    assert!(crate::too_long(&found), "{found}");
    assert!(crate::interruption(&found).is_none());
    Ok(())
}

#[tokio::test]
async fn only_a_pre_work_refusal_of_the_latest_note_can_recover() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    server.models();
    let body = json!({"input":[
        {"role":"assistant","content":"[Helix Working memory]\n{\"note\":\"first\"}"},
        {"role":"assistant","content":"[Helix Working memory continued]\n{\"note\":\"second\"}"},
        {"role":"user","content":"[Helix Working memory]\n{\"note\":\"quoted\"}"},
        {"role":"assistant","content":"[Helix Working memory]\n{\"sources\":[]}"}
    ]});
    for (field, expected) in [
        ("input[1].content", true),
        ("input[0]", false),
        ("input[2]", false),
        ("input[3]", false),
        ("input[1].role", false),
        ("input", false),
    ] {
        server.push(
            400,
            json!({"error":{"code":"invalid_request_error","param":field}}),
        );
        let error = run(&provider, &account, body.clone()).await.unwrap_err();
        assert_eq!(rejected_working_note(&error), expected, "{field}");
    }
    server.push(
        422,
        json!({"error":{"code":"invalid_value","param":"input[1]"},"usage":{"input_tokens":12}}),
    );
    let error = run(&provider, &account, body).await.unwrap_err();
    assert!(!rejected_working_note(&error));
    Ok(())
}

#[tokio::test]
async fn a_refused_cache_key_retries_the_same_turn_and_stays_off_for_that_model() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    server.models();
    server.push(
        400,
        json!({"error":{"code":"unsupported_parameter","param":"prompt_cache_key"}}),
    );
    server.complete(
        json!([{"type":"message","content":[{"text":"Done"}]}]),
        Value::Null,
    );
    let body = json!({"input":[{"role":"user","content":"Keep the entire request."}],
        "tools":[{"type":"function","name":"jobs"},{"type":"web_search"}],
        "reasoning":{"effort":"high","summary":"auto"},
        "prompt_cache_key":prompt_cache_key(&account.id, "chat")});
    let reply = run(&provider, &account, body.clone()).await?;
    assert_eq!(reply["output"][0]["content"][0]["text"], "Done");
    assert_eq!(provider.status()["usage"]["requests"], 2);
    assert_eq!(
        provider.status()["capabilities"]["prompt_cache_key"],
        "Unavailable"
    );
    let vault = provider.0.vault.clone();
    drop(provider);
    let provider = Provider::open(root.path(), server.http(), vault)?;
    server.models();
    server.complete(json!([]), Value::Null);
    run(&provider, &account, body.clone()).await?;
    let other = json!({"model":"other","input":[], "prompt_cache_key":body["prompt_cache_key"]});
    server.complete(json!([]), Value::Null);
    run(&provider, &account, other).await?;
    server.models();
    provider.command("models", json!({})).await?;
    server.complete(json!([]), Value::Null);
    run(&provider, &account, body.clone()).await?;
    let calls = server.calls.lock().unwrap();
    let posts: Vec<_> = calls
        .iter()
        .filter(|c| c.path.ends_with("/responses"))
        .map(Request::json)
        .collect();
    assert_eq!(posts.len(), 5);
    let mut without = posts[0].clone();
    assert_eq!(
        without.as_object_mut().unwrap().remove("prompt_cache_key"),
        Some(body["prompt_cache_key"].clone())
    );
    assert_eq!(posts[1], without);
    assert_eq!(posts[2], without);
    assert_eq!(posts[3]["prompt_cache_key"], body["prompt_cache_key"]);
    assert_eq!(posts[4], posts[0]);
    Ok(())
}

#[tokio::test]
async fn accepted_cache_keys_follow_the_registration_and_history_across_restart() -> Result<()> {
    let (root, server, provider, account) = fixture().await?;
    let chat = "chat-one";
    let key = prompt_cache_key(&account.id, chat);
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(key, prompt_cache_key("another-registration", chat));
    assert_ne!(key, prompt_cache_key(&account.id, "chat-two"));
    let child = prompt_cache_key(&account.id, "child-one");
    assert_ne!(key, child);
    assert_ne!(child, prompt_cache_key(&account.id, "child-two"));

    let request = |text: &str| {
        json!({
            "input":[{"role":"user","content":text}],
            "prompt_cache_key":prompt_cache_key(&account.id, chat)
        })
    };
    server.models();
    for text in ["First turn", "Follow-up"] {
        server.complete(json!([]), Value::Null);
        run(&provider, &account, request(text)).await?;
    }
    assert_eq!(
        provider.status()["capabilities"]["prompt_cache_key"],
        "Verified"
    );
    let vault = provider.0.vault.clone();
    drop(provider);
    let provider = Provider::open(root.path(), server.http(), vault)?;
    server.models();
    server.complete(json!([]), Value::Null);
    run(&provider, &account, request("After restart")).await?;
    let calls = server.calls.lock().unwrap();
    let keys: Vec<_> = calls
        .iter()
        .filter(|c| c.path.ends_with("/responses"))
        .map(|c| c.json()["prompt_cache_key"].clone())
        .collect();
    assert_eq!(keys, vec![json!(key); 3]);
    Ok(())
}

#[tokio::test]
async fn a_cache_key_error_after_work_never_replays_the_request() -> Result<()> {
    let (_root, server, provider, account) = fixture().await?;
    let body = json!({"input":[], "prompt_cache_key":prompt_cache_key(&account.id, "chat")});
    server.models();
    let error = json!({"code":"unsupported_parameter","param":"prompt_cache_key"});
    server.push(400, json!({"error":error,"usage":{"input_tokens":10}}));
    server.events(&[
        json!({"type":"response.output_text.delta","delta":"Partial"}),
        json!({"type":"response.failed","response":{"error":error}}),
    ]);
    for _ in 0..2 {
        assert!(run(&provider, &account, body.clone()).await.is_err());
    }
    assert_eq!(server.calls.lock().unwrap().len(), 3);
    assert_eq!(
        provider.status()["capabilities"]["prompt_cache_key"],
        "Not tested"
    );
    Ok(())
}

mod steering;
