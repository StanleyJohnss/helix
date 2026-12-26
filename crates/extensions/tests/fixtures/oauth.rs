//! A loopback MCP server that is also its own authorization server, and a
//! stand-in for the browser. Shared with the service tests.
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub headers: String,
    pub body: String,
}

impl Seen {
    pub fn rpc(&self) -> Option<String> {
        let body: Value = serde_json::from_str(&self.body).ok()?;
        Some(body["method"].as_str()?.to_owned())
    }

    pub fn field(&self, name: &str) -> Option<String> {
        form(&self.body, name)
    }
}

/// How the server behaves. Tests change it between requests.
pub struct Behavior {
    /// The MCP endpoint asks for a token.
    pub protected: bool,
    /// Reject even a token the server just issued.
    pub refuse_access: bool,
    pub registration: bool,
    pub pkce: bool,
    pub expires_in: u64,
    /// Replaces `issuer` in the metadata document.
    pub issuer: Option<String>,
    /// Replaces `iss` in the reply to the browser.
    pub iss: Option<String>,
    /// Replaces `resource` in the resource metadata.
    pub resource: Option<String>,
    /// Replaces the list in the resource metadata.
    pub authorization_servers: Option<Vec<String>>,
    /// Status and error code for every renewal.
    pub refuse_refresh: Option<(&'static str, &'static str)>,
    /// Hold token requests until notified.
    pub hold_refresh: Option<Arc<Notify>>,
    /// Read a tools/call and drop the connection without a reply.
    pub drop_call: bool,
    /// Hold tools/call until the client gives up.
    pub hold_call: bool,
    /// The scope tools/call asks for with 403.
    pub needs_scope: Option<String>,
    pub redirect: Option<String>,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            protected: true,
            refuse_access: false,
            registration: true,
            pkce: true,
            expires_in: 3600,
            issuer: None,
            iss: None,
            resource: None,
            authorization_servers: None,
            refuse_refresh: None,
            hold_refresh: None,
            drop_call: false,
            hold_call: false,
            needs_scope: None,
            redirect: None,
        }
    }
}

#[derive(Default)]
struct Grants {
    issued: usize,
    challenge: String,
    access: HashSet<String>,
    refresh: HashSet<String>,
}

pub struct Server {
    pub origin: String,
    pub behavior: Mutex<Behavior>,
    log: Mutex<Vec<Seen>>,
    grants: Mutex<Grants>,
    executed: Mutex<usize>,
    pub calling: Notify,
    pub holding_token: Notify,
}

impl Server {
    pub async fn start() -> Result<Arc<Self>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let server = Arc::new(Self {
            origin: format!("http://{}", listener.local_addr()?),
            behavior: Mutex::default(),
            log: Mutex::default(),
            grants: Mutex::default(),
            executed: Mutex::default(),
            calling: Notify::new(),
            holding_token: Notify::new(),
        });
        let accepting = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = accepting.clone();
                tokio::spawn(async move { server.serve(stream).await });
            }
        });
        Ok(server)
    }

    pub fn url(&self) -> String {
        format!("{}/mcp", self.origin)
    }

    pub fn change(&self, edit: impl FnOnce(&mut Behavior)) {
        edit(&mut self.behavior.lock().unwrap());
    }

    pub fn seen(&self, path: &str) -> Vec<Seen> {
        let log = self.log.lock().unwrap();
        log.iter().filter(|s| s.path == path).cloned().collect()
    }

    pub fn forget(&self) {
        self.log.lock().unwrap().clear();
    }

    /// Token requests of one grant type.
    pub fn grants(&self, kind: &str) -> usize {
        let requests = self.seen("/token");
        requests
            .iter()
            .filter(|s| s.field("grant_type").as_deref() == Some(kind))
            .count()
    }

    /// Tool calls that ran, not merely arrived.
    pub fn executed(&self) -> usize {
        *self.executed.lock().unwrap()
    }

    /// Make every issued access token invalid, as an early expiry does.
    pub fn expire(&self) {
        self.grants.lock().unwrap().access.clear();
    }

    pub fn accepts(&self, token: &str) -> bool {
        let grants = self.grants.lock().unwrap();
        grants.access.contains(token) || grants.refresh.contains(token)
    }

    fn issue(&self) -> Value {
        let expires_in = self.behavior.lock().unwrap().expires_in;
        let mut grants = self.grants.lock().unwrap();
        grants.issued += 1;
        let (access, refresh) = (
            format!("access-secret-{}", grants.issued),
            format!("refresh-secret-{}", grants.issued),
        );
        grants.access.insert(access.clone());
        // Rotation: only the newest refresh token works.
        grants.refresh = HashSet::from([refresh.clone()]);
        json!({"access_token":access,"refresh_token":refresh,"token_type":"Bearer","expires_in":expires_in})
    }

    async fn serve(&self, stream: TcpStream) -> Result<()> {
        let mut reader = BufReader::new(stream);
        loop {
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                if reader.read_line(&mut head).await? == 0 {
                    return Ok(());
                }
            }
            let length = head
                .to_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
                .unwrap_or(0);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await?;
            let line = head.lines().next().unwrap_or_default();
            let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let seen = Seen {
                path: path.to_owned(),
                headers: head.clone(),
                body: if query.is_empty() {
                    String::from_utf8(body)?
                } else {
                    query.to_owned()
                },
            };
            self.log.lock().unwrap().push(seen.clone());
            let Some((status, headers, body)) = self.reply(&seen).await else {
                return Ok(());
            };
            let response = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            reader.get_mut().write_all(response.as_bytes()).await?;
            if head.contains("Connection: close") {
                return Ok(());
            }
        }
    }

    async fn reply(&self, seen: &Seen) -> Option<(&'static str, String, String)> {
        let origin = &self.origin;
        let json = |value: Value| Some(("200 OK", String::new(), value.to_string()));
        let refuse = |code: &str| {
            Some((
                "400 Bad Request",
                String::new(),
                json!({"error":code}).to_string(),
            ))
        };
        match seen.path.as_str() {
            "/mcp" => self.mcp(seen).await,
            "/meta" if self.behavior.lock().unwrap().protected => {
                let behavior = self.behavior.lock().unwrap();
                let resource = behavior.resource.clone().unwrap_or_else(|| self.url());
                let servers = behavior.authorization_servers.clone();
                let servers = servers.unwrap_or_else(|| vec![origin.clone()]);
                json(json!({"resource":resource,"authorization_servers":servers}))
            }
            "/.well-known/oauth-authorization-server"
                if self.behavior.lock().unwrap().protected =>
            {
                let behavior = self.behavior.lock().unwrap();
                let mut data = json!({
                    "issuer":behavior.issuer.as_ref().unwrap_or(origin),
                    "authorization_endpoint":format!("{origin}/authorize"),
                    "token_endpoint":format!("{origin}/token"),
                    "revocation_endpoint":format!("{origin}/revoke"),
                    "authorization_response_iss_parameter_supported":true,
                    "scopes_supported":["files:read","offline_access"]
                });
                if behavior.registration {
                    data["registration_endpoint"] = json!(format!("{origin}/register"));
                }
                if behavior.pkce {
                    data["code_challenge_methods_supported"] = json!(["S256"]);
                }
                json(data)
            }
            "/register" => {
                let count = self.seen("/register").len();
                json(json!({"client_id":format!("client-{count}")}))
            }
            "/authorize" => {
                let iss = self.behavior.lock().unwrap().iss.clone();
                self.grants.lock().unwrap().challenge = seen.field("code_challenge")?;
                let location = format!(
                    "{}?code=the-code&state={}&iss={}",
                    seen.field("redirect_uri")?,
                    seen.field("state")?,
                    iss.as_ref().unwrap_or(origin)
                );
                Some((
                    "302 Found",
                    format!("Location: {location}\r\n"),
                    String::new(),
                ))
            }
            "/token" => {
                let (refused, hold) = {
                    let behavior = self.behavior.lock().unwrap();
                    (behavior.refuse_refresh, behavior.hold_refresh.clone())
                };
                if seen.field("grant_type")? == "authorization_code" {
                    let verifier = seen.field("code_verifier")?;
                    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
                    let expected = self.grants.lock().unwrap().challenge.clone();
                    if seen.field("code")? != "the-code" || challenge != expected {
                        return refuse("invalid_grant");
                    }
                    let reply = self.issue();
                    if let Some(hold) = hold {
                        self.holding_token.notify_one();
                        hold.notified().await;
                    }
                    return json(reply);
                }
                if let Some((status, code)) = refused {
                    let body = json!({"error":code}).to_string();
                    return Some((status, String::new(), body));
                }
                let known = {
                    let mut grants = self.grants.lock().unwrap();
                    grants.refresh.remove(&seen.field("refresh_token")?)
                };
                if !known {
                    return refuse("invalid_grant");
                }
                let reply = self.issue();
                if let Some(hold) = hold {
                    self.holding_token.notify_one();
                    hold.notified().await;
                }
                json(reply)
            }
            "/revoke" => {
                let token = seen.field("token")?;
                let mut grants = self.grants.lock().unwrap();
                if grants.refresh.remove(&token) {
                    grants.access.clear();
                }
                Some(("200 OK", String::new(), String::new()))
            }
            _ => Some(("404 Not Found", String::new(), String::new())),
        }
    }

    async fn mcp(&self, seen: &Seen) -> Option<(&'static str, String, String)> {
        let token = seen
            .headers
            .lines()
            .find_map(|line| line.strip_prefix("authorization: Bearer "));
        {
            let behavior = self.behavior.lock().unwrap();
            if let Some(location) = &behavior.redirect {
                let header = format!("Location: {location}\r\n");
                return Some(("307 Temporary Redirect", header, String::new()));
            }
            let valid =
                token.is_some_and(|token| self.grants.lock().unwrap().access.contains(token));
            if behavior.protected && (!valid || behavior.refuse_access) {
                let header = format!(
                    "WWW-Authenticate: Bearer resource_metadata=\"{}/meta\", scope=\"files:read\"\r\n",
                    self.origin
                );
                return Some(("401 Unauthorized", header, String::new()));
            }
        }
        let request: Value = serde_json::from_str(&seen.body).ok()?;
        let result = match request["method"].as_str()? {
            "server/discover" => {
                json!({"supportedVersions":["2026-07-28"],"capabilities":{"tools":{}}})
            }
            "tools/list" => {
                json!({"ttlMs":60_000,"tools":[{"name":"save","inputSchema":{"type":"object"}}]})
            }
            "tools/call" => {
                let (hold, drop, scope) = {
                    let behavior = self.behavior.lock().unwrap();
                    (
                        behavior.hold_call,
                        behavior.drop_call,
                        behavior.needs_scope.clone(),
                    )
                };
                if let Some(scope) = scope {
                    let header = format!(
                        "WWW-Authenticate: Bearer error=\"insufficient_scope\", scope=\"{scope}\"\r\n"
                    );
                    return Some(("403 Forbidden", header, String::new()));
                }
                *self.executed.lock().unwrap() += 1;
                self.calling.notify_one();
                if drop {
                    return None;
                }
                if hold {
                    std::future::pending::<()>().await;
                }
                json!({"content":[{"type":"text","text":"Saved"}]})
            }
            _ => return None,
        };
        let reply = json!({"jsonrpc":"2.0","id":request["id"],"result":result});
        Some(("200 OK", String::new(), reply.to_string()))
    }
}

pub fn form(text: &str, name: &str) -> Option<String> {
    text.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| decode(value))
    })
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap_or(b'?'));
                i += 2;
            }
            b'+' => out.push(b' '),
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

/// Open the page and follow its redirect back to Helix, as a browser would
/// for an owner who approves at once.
pub fn approve(page: &str) -> Result<()> {
    ensure!(
        page.starts_with("http://127.0.0.1:"),
        "Only a loopback page"
    );
    let page = page.to_owned();
    tokio::spawn(async move {
        let response = get(&page).await?;
        let next = response
            .lines()
            .find_map(|line| line.strip_prefix("Location: "))
            .context("Missing redirect")?;
        get(next).await
    });
    Ok(())
}

async fn get(url: &str) -> Result<String> {
    let rest = url.strip_prefix("http://").context("Expected HTTP")?;
    let (host, path) = rest.split_once('/').context("Expected a path")?;
    let mut stream = TcpStream::connect(host).await?;
    stream
        .write_all(
            format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}
