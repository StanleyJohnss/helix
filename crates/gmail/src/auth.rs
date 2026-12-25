//! Google Desktop OAuth. Credentials never cross the model/tool boundary.
use crate::{Api, mailbox};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Url};
use security_framework::passwords;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::Command,
    task::JoinSet,
    time::timeout,
};

const READ: &str = "https://www.googleapis.com/auth/gmail.readonly";
const COMPOSE: &str = "https://www.googleapis.com/auth/gmail.compose";
const MODIFY: &str = "https://www.googleapis.com/auth/gmail.modify";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SERVICE: &str = "Helix Gmail";
const ITEM_NOT_FOUND: i32 = -25300;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Access {
    Readonly,
    Compose,
    Modify,
}

impl Access {
    fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Readonly => &[READ],
            Self::Compose => &[READ, COMPOSE],
            Self::Modify => &[MODIFY],
        }
    }

    fn verify(self, granted: &str) -> Result<()> {
        ensure!(
            self.scopes()
                .iter()
                .all(|s| granted.split_ascii_whitespace().any(|g| *s == g)),
            "Google did not grant the selected Gmail permissions. Reconnect and choose an access level."
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Desktop {
    client_id: String,
    // Keep the Keychain record readable by earlier Helix builds.
    #[serde(default)]
    client_secret: String,
}

impl Desktop {
    fn validated(mut self) -> Result<Self> {
        self.client_id = self.client_id.trim().to_owned();
        self.client_secret = self.client_secret.trim().to_owned();
        let name = self
            .client_id
            .strip_suffix(".apps.googleusercontent.com")
            .unwrap_or_default();
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
            "Enter the client ID for a Google Desktop app."
        );
        Ok(self)
    }

    pub async fn from_settings(args: &Value) -> Result<Self> {
        if let Some(path) = crate::optional(args, "path") {
            ensure!(
                args["client_id"].is_null() && args["client_secret"].is_null(),
                "Choose a JSON file or enter your desktop client details."
            );
            return import(Path::new(
                path.as_str()
                    .context("Choose a Google Desktop OAuth JSON file.")?,
            ))
            .await;
        }
        let client_id = args["client_id"]
            .as_str()
            .context("Enter your Google desktop client ID.")?;
        let client_secret = match &args["client_secret"] {
            Value::Null => String::new(),
            Value::String(value) => value.clone(),
            _ => bail!("Enter a valid Google desktop client secret."),
        };
        Self {
            client_id: client_id.to_owned(),
            client_secret,
        }
        .validated()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Session {
    pub account: String,
    pub access: Access,
    pub token: String,
    refresh: String,
    expires: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Credentials {
    pub desktop: Option<Desktop>,
    pub session: Option<Session>,
}

impl Credentials {
    pub fn status(&self) -> Value {
        json!({
            "configured": self.desktop.is_some(),
            "connected": self.session.is_some(),
            "account": self.session.as_ref().map(|s| &s.account),
            "access": self.session.as_ref().map(|s| s.access),
        })
    }
}

/// One atomic item for a single active Google identity. A different data directory
/// must not automatically pick up the user's regular connector session.
pub(crate) struct Vault {
    key: String,
}

impl Vault {
    pub fn new(root: &Path) -> Self {
        Self {
            key: format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes())),
        }
    }

    pub fn load(&self) -> Result<Credentials> {
        match passwords::get_generic_password(SERVICE, &self.key) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| anyhow!("Gmail credentials in Keychain are unreadable.")),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(Credentials::default()),
            Err(_) => bail!("Could not access Helix Gmail in Keychain."),
        }
    }

    pub fn save(&self, credentials: &Credentials) -> Result<()> {
        if credentials.desktop.is_none() {
            match passwords::delete_generic_password(SERVICE, &self.key) {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == ITEM_NOT_FOUND => return Ok(()),
                Err(_) => bail!("Could not remove Helix Gmail from Keychain."),
            }
        }
        passwords::set_generic_password(SERVICE, &self.key, &serde_json::to_vec(credentials)?)
            .map_err(|_| anyhow!("Could not save Helix Gmail in Keychain."))
    }
}

async fn import(path: &Path) -> Result<Desktop> {
    const MAX: u64 = 64 * 1024;
    ensure!(
        path.is_absolute(),
        "Choose a Google Desktop OAuth JSON file."
    );
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|_| anyhow!("The selected OAuth client file is unavailable."))?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX,
        "Choose a regular Google Desktop JSON file under 64 KB."
    );
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= MAX as usize,
        "The OAuth client file is too large."
    );
    #[derive(Deserialize)]
    struct File {
        installed: Desktop,
    }
    let File { installed } = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow!("Choose the original JSON for a Google Desktop app OAuth client."))?;
    // Ignore any endpoints in the user-provided file.
    installed.validated()
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow!("Could not start a secure Gmail sign-in."))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn callback_code(request: &str, host: &str, state: &str) -> Result<String> {
    let invalid = || anyhow!("Invalid Google sign-in callback.");
    let mut lines = request.split("\r\n");
    let target = lines
        .next()
        .and_then(|l| l.strip_prefix("GET "))
        .and_then(|v| v.strip_suffix(" HTTP/1.1"))
        .ok_or_else(invalid)?;
    ensure!(target.starts_with("/?"), invalid());
    let mut hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.eq_ignore_ascii_case("host"));
    ensure!(
        hosts.next().map(|(_, v)| v.trim()) == Some(host) && hosts.next().is_none(),
        invalid()
    );
    let url = Url::parse(&format!("http://{host}{target}")).map_err(|_| invalid())?;
    let unique = |name: &str| -> Result<Option<String>> {
        let mut values = url.query_pairs().filter(|(key, _)| key == name);
        let first = values.next().map(|(_, v)| v.into_owned());
        ensure!(values.next().is_none(), invalid());
        Ok(first)
    };
    ensure!(
        unique("state")?.as_deref() == Some(state),
        "Google sign-in state mismatch."
    );
    ensure!(unique("error")?.is_none(), "Google sign-in declined.");
    unique("code")?
        .filter(|code| !code.is_empty())
        .ok_or_else(invalid)
}

async fn receive(mut socket: TcpStream) -> Option<(TcpStream, String)> {
    let mut request = Vec::new();
    let mut buf = [0; 1024];
    loop {
        let n = socket.read(&mut buf).await.ok()?;
        if n == 0 || request.len() + n > 16384 {
            return None;
        }
        request.extend_from_slice(&buf[..n]);
        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            request.truncate(end + 4);
            break;
        }
    }
    if !request.starts_with(b"GET /?") {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return None;
    }
    Some((socket, String::from_utf8(request).ok()?))
}

async fn callback(listener: TcpListener, host: &str, state: &str) -> Result<String> {
    // A browser may keep a speculative connection idle while sending the
    // redirect on another socket. Dropping the attempt cancels all reads.
    let wait = async move {
        let mut reads = JoinSet::new();
        loop {
            tokio::select! {
                result = reads.join_next(), if !reads.is_empty() => {
                    if let Some(Ok(Ok(Some(request)))) = result {
                        return Ok::<_, std::io::Error>(request);
                    }
                }
                accepted = listener.accept() => {
                    let (socket, peer) = accepted?;
                    if peer.ip().is_loopback() {
                        reads.spawn(timeout(Duration::from_secs(5), receive(socket)));
                    }
                }
            }
        }
    };
    let (mut socket, request) = timeout(Duration::from_secs(180), wait)
        .await
        .context("Google sign-in timed out. Try again.")??;
    let code = callback_code(&request, host, state);
    let (status, message) = if code.is_ok() {
        ("200 OK", "Return to Helix to finish connecting Gmail.")
    } else {
        (
            "400 Bad Request",
            "Sign-in did not complete. Return to Helix.",
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
        message.len()
    );
    let _ = timeout(
        Duration::from_secs(5),
        socket.write_all(response.as_bytes()),
    )
    .await;
    code
}

pub(crate) async fn login(
    desktop: &Desktop,
    http: &Client,
    access: Access,
    expected: Option<&str>,
) -> Result<Session> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let redirect = format!("http://{host}/");
    let verifier = random()?;
    let state = random()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    url.query_pairs_mut()
        .append_pair("client_id", &desktop.client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", &access.scopes().join(" "))
        .append_pair("access_type", "offline")
        .append_pair(
            "prompt",
            if expected.is_some() {
                "consent"
            } else {
                "consent select_account"
            },
        )
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state);
    if let Some(account) = expected {
        url.query_pairs_mut()
            .append_pair("login_hint", mailbox(account)?);
    }
    let opened = Command::new("/usr/bin/open")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    ensure!(
        opened.success(),
        "Could not open Google sign-in in your browser."
    );
    let code = callback(listener, &host, &state).await?;
    exchange(
        desktop,
        http,
        access,
        expected,
        None,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
        ],
    )
    .await
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Session {
    pub fn expires_soon(&self) -> bool {
        self.expires <= now() + 90
    }

    pub async fn refresh(&self, desktop: &Desktop, http: &Client) -> Result<Session> {
        exchange(
            desktop,
            http,
            self.access,
            Some(&self.account),
            Some(&self.refresh),
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.refresh),
            ],
        )
        .await
    }

    pub async fn revoke(&self, http: &Client) -> bool {
        http.post("https://oauth2.googleapis.com/revoke")
            .form(&[("token", &self.refresh)])
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }
}

/// Google no longer accepts the saved grant. Only a new sign-in helps.
#[derive(Debug)]
pub struct SignInRequired;

impl std::error::Error for SignInRequired {}
impl std::fmt::Display for SignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Google couldn’t refresh the connection. Sign in to Gmail again.")
    }
}

/// A revoked or expired grant is HTTP 400, and a removed client 401. A busy or
/// failing server says nothing about the grant.
pub(crate) fn refresh_failed(status: reqwest::StatusCode) -> anyhow::Error {
    if matches!(status.as_u16(), 400 | 401 | 403) {
        SignInRequired.into()
    } else {
        anyhow!("Google sign-in is unavailable. Try again later.")
    }
}

async fn exchange(
    desktop: &Desktop,
    http: &Client,
    access: Access,
    expected: Option<&str>,
    previous: Option<&str>,
    fields: &[(&str, &str)],
) -> Result<Session> {
    let mut parameters = fields.to_vec();
    parameters.push(("client_id", &desktop.client_id));
    if !desktop.client_secret.is_empty() {
        parameters.push(("client_secret", &desktop.client_secret));
    }
    let response = http
        .post(TOKEN_URL)
        .form(&parameters)
        .send()
        .await
        .map_err(|_| anyhow!("Could not reach Google sign-in."))?;
    if !response.status().is_success() {
        if previous.is_some() {
            return Err(refresh_failed(response.status()));
        }
        bail!("Google rejected sign-in. Check the desktop client ID and secret, then try again.");
    }
    #[derive(Deserialize)]
    struct Tokens {
        access_token: String,
        token_type: String,
        expires_in: u64,
        refresh_token: Option<String>,
        scope: Option<String>,
    }
    let tokens: Tokens = response
        .json()
        .await
        .map_err(|_| anyhow!("Google returned incomplete credentials."))?;
    ensure!(
        tokens.token_type.eq_ignore_ascii_case("Bearer") && !tokens.access_token.is_empty(),
        "Google did not return a bearer token."
    );
    match tokens.scope {
        Some(scopes) => access.verify(&scopes)?,
        None => ensure!(
            previous.is_some(),
            "Google did not confirm the Gmail permissions."
        ),
    }
    let refresh = tokens
        .refresh_token
        .or_else(|| previous.map(str::to_string))
        .filter(|s| !s.is_empty())
        .context("Google did not grant offline Gmail access.")?;
    let api = Api::new(http, &tokens.access_token);
    let profile = api.get("profile").await?;
    let account = mailbox(
        profile["emailAddress"]
            .as_str()
            .context("Google did not confirm the account.")?,
    )?
    .to_ascii_lowercase();
    ensure!(
        expected.is_none_or(|v| v.eq_ignore_ascii_case(&account)),
        "The selected Google account does not match this Gmail connection."
    );
    Ok(Session {
        account,
        access,
        token: tokens.access_token,
        refresh,
        expires: now().saturating_add(tokens.expires_in),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pasted_and_bundled_clients_stay_out_of_account_status() -> Result<()> {
        let id = "test.apps.googleusercontent.com";
        for secret in [Value::Null, json!("synthetic")] {
            let desktop = Desktop::from_settings(&json!({
                "client_id":format!(" {id}\n"), "client_secret":secret, "access":"modify"
            }))
            .await?;
            assert!(
                desktop.client_id == id
                    && desktop.client_secret == secret.as_str().unwrap_or_default()
            );
            let credentials = Credentials {
                desktop: Some(desktop),
                session: None,
            };
            let stored: Credentials = serde_json::from_slice(&serde_json::to_vec(&credentials)?)?;
            assert!(
                stored.status()
                    == json!({
                        "configured":true,"connected":false,"account":null,"access":null
                    })
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn import_accepts_a_link_to_a_desktop_client_file() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("helix-mail-{}", random()?));
        std::fs::create_dir(&dir)?;
        let file = dir.join("client.json");
        let link = dir.join("link.json");
        std::fs::write(&file, br#"{"installed":{"client_id":"test.apps.googleusercontent.com","client_secret":"synthetic"}}"#)?;
        std::os::unix::fs::symlink("client.json", &link)?;
        let result = Desktop::from_settings(&json!({"path":link})).await;
        std::fs::remove_dir_all(dir)?;
        assert!(result.is_ok());
        Ok(())
    }

    #[tokio::test]
    async fn browser_preconnect_and_favicon_do_not_consume_the_callback() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let host = listener.local_addr()?.to_string();
        let browser = async {
            let _idle = TcpStream::connect(&host).await?;
            for (path, status) in [
                ("/favicon.ico", "HTTP/1.1 404"),
                ("/?state=expected&code=accepted", "HTTP/1.1 200"),
            ] {
                let mut socket = TcpStream::connect(&host).await?;
                let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
                socket.write_all(request.as_bytes()).await?;
                let mut response = String::new();
                socket.read_to_string(&mut response).await?;
                assert!(response.starts_with(status));
            }
            Ok::<_, anyhow::Error>(())
        };
        let (code, ()) = timeout(Duration::from_secs(2), async {
            tokio::try_join!(callback(listener, &host, "expected"), browser)
        })
        .await??;
        assert!(code == "accepted");
        Ok(())
    }

    #[test]
    fn callback_is_bound_to_the_pending_attempt_even_on_denial() {
        let host = "127.0.0.1:32123";
        let parse = |q: &str| {
            callback_code(
                &format!("GET /?{q} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
                host,
                "expected",
            )
        };
        assert_eq!(parse("state=expected&code=accepted").unwrap(), "accepted");
        assert!(parse("state=wrong&code=invalid").is_err());
        assert!(parse("state=expected&state=wrong&code=invalid").is_err());
        assert!(parse("state=expected&error=access_denied&code=invalid").is_err());
        assert!(
            parse("state=wrong&error=access_denied")
                .unwrap_err()
                .to_string()
                .contains("mismatch")
        );
    }

    #[test]
    fn partial_consent_does_not_enable_sending() {
        assert!(Access::Compose.verify(READ).is_err());
        assert!(Access::Compose.verify(&format!("{READ} {COMPOSE}")).is_ok());
    }
}
