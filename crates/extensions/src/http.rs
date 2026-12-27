//! MCP Streamable HTTP. The session ID is used only by legacy
//! servers and never appears in catalog metadata or the agent's result.
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{
    Client, Request, RequestBuilder, Response, StatusCode, Url,
    header::{
        ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_TYPE, HOST, HeaderMap, HeaderName,
        HeaderValue, PROXY_AUTHORIZATION, REFERER,
    },
};
use serde_json::{Value, json};

use crate::{
    config::expand,
    oauth::{Authorization, Challenge, Credential, bearer, challenge},
    wire::MODERN,
};

#[cfg(target_os = "macos")]
mod macos;

const TOO_MANY_HEADERS: &str = "Too many MCP headers";

pub fn route(builder: reqwest::ClientBuilder, endpoint: &Url) -> reqwest::ClientBuilder {
    #[cfg(target_os = "macos")]
    let builder = macos::route(builder, endpoint);
    builder
}

pub struct Http {
    client: Client,
    defaults: HeaderMap,
    endpoint: Url,
    session: Option<HeaderValue>,
    incoming: Option<Incoming>,
    authorization: Authorization,
    // The token of the last request. Closing a session must not renew it.
    token: Option<HeaderValue>,
    challenge: Option<Challenge>,
    // The last request went out without a sign-in that may exist.
    unread: bool,
    // A sign-in is for one address. Once a request carries it, a redirect is
    // an error instead of a second address that receives the call.
    stay: Arc<AtomicBool>,
}

/// The server no longer knows the session that a request named. It answers so
/// without running the request.
#[derive(Debug)]
pub struct SessionLost;

impl std::fmt::Display for SessionLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MCP HTTP request failed (404 Not Found): the session ended")
    }
}

impl std::error::Error for SessionLost {}

enum Incoming {
    Json(Value),
    Stream(Response, Events),
}

impl Http {
    pub async fn new(
        raw_url: &str,
        headers: &BTreeMap<String, String>,
        authorization: Authorization,
    ) -> Result<Self> {
        let endpoint = Url::parse(&expand(raw_url).await?).context("Invalid MCP URL")?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https"),
            "Use an HTTP or HTTPS MCP URL"
        );
        let mut defaults = HeaderMap::new();
        for (key, value) in headers {
            let mut item = HeaderValue::from_str(&expand(value).await?)?;
            item.set_sensitive(true);
            defaults
                .try_insert(HeaderName::from_bytes(key.as_bytes())?, item)
                .context(TOO_MANY_HEADERS)?;
        }
        let stay = Arc::new(AtomicBool::new(false));
        let pinned = stay.clone();
        let client = route(Client::builder(), &endpoint)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if pinned.load(Ordering::Relaxed) {
                    attempt.stop()
                } else {
                    reqwest::redirect::Policy::default().redirect(attempt)
                }
            }))
            .retry(reqwest::retry::never())
            .build()?;
        Ok(Self {
            client,
            defaults,
            endpoint,
            session: None,
            incoming: None,
            authorization,
            token: None,
            challenge: None,
            unread: false,
            stay,
        })
    }

    pub fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    /// Follow no redirects from now on.
    pub fn stay(&self) {
        self.stay.store(true, Ordering::Relaxed);
    }

    /// The last request for sign-in from the server.
    pub fn challenge(&self) -> Option<Challenge> {
        self.challenge.clone()
    }

    pub fn unread(&self) -> bool {
        self.unread
    }

    // Reqwest merges defaults using infallible HeaderMap::entry. Merge here
    // so a large set of parameter headers plus defaults can fail before I/O.
    fn request(&self, builder: RequestBuilder, fields: &HeaderMap) -> Result<Request> {
        let mut request = builder.build().map_err(reqwest::Error::without_url)?;
        let headers = request.headers_mut();
        for (name, value) in fields.iter().chain(&self.defaults) {
            if !headers.contains_key(name) {
                headers
                    .try_insert(name, value.clone())
                    .context(TOO_MANY_HEADERS)?;
            }
        }
        // Only missing transport fields need space. The final slot is for
        // Content-Length or an entry lookup, which also reserves on a hit.
        let mut extra = [ACCEPT, ACCEPT_ENCODING, HOST]
            .iter()
            .filter(|name| !headers.contains_key(*name))
            .count();
        if self.endpoint.scheme() == "http" && !headers.contains_key(PROXY_AUTHORIZATION) {
            extra += 1;
        }
        if !self.stay.load(Ordering::Relaxed) && !headers.contains_key(REFERER) {
            extra += 1;
        }
        headers.try_reserve(extra + 1).context(TOO_MANY_HEADERS)?;
        Ok(request)
    }

    /// Post once, with the owner's sign-in if there is one. A 401 means that
    /// the server refused to run the request, so it is sent again once with a
    /// renewed token. No other outcome is ever repeated.
    async fn post(&mut self, headers: &HeaderMap, message: &Value) -> Result<Response> {
        let mut renewed = None;
        self.unread = false;
        loop {
            let token = match (&self.authorization, renewed.take()) {
                (_, Some(token)) => Some((token, true)),
                (Authorization::User(access), None) => match access.token(&self.endpoint).await? {
                    Credential::Token(token) => Some((token, false)),
                    // The owner's session does not go on as nobody.
                    _ if self.token.is_some() => {
                        return Err(access.required(&self.endpoint).await);
                    }
                    Credential::Missing => None,
                    Credential::Unread => {
                        self.unread = true;
                        None
                    }
                },
                _ => None,
            };
            let mut request = self.client.post(self.endpoint.clone());
            if let Some((token, _)) = &token {
                self.stay();
                let value = bearer(token)?;
                self.token = Some(value.clone());
                request = request.header(AUTHORIZATION, value);
            }
            let request = self.request(request.json(message), headers)?;
            let response = self
                .client
                .execute(request)
                .await
                .map_err(reqwest::Error::without_url)?;
            let asked = match response.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => challenge(response.headers()),
                status if status.is_redirection() && self.stay.load(Ordering::Relaxed) => bail!(
                    "The MCP server redirects to another address ({status}). Put the final address in mcp.json."
                ),
                status => {
                    // A handshake may be open to everyone and proves nothing.
                    if status.is_success()
                        && matches!(
                            message["method"].as_str(),
                            Some("tools/list" | "tools/call")
                        )
                        && let Authorization::User(access) = &self.authorization
                    {
                        let token = token.as_ref().map(|(token, _)| token.as_str());
                        access.accepted(&self.endpoint, token);
                    }
                    return Ok(response);
                }
            };
            if response.status() == StatusCode::FORBIDDEN {
                if let (Authorization::User(access), Some(_), Some(asked)) =
                    (&self.authorization, &token, asked)
                    && asked.insufficient
                {
                    return Err(access.insufficient(&self.endpoint, asked.scope).await);
                }
                return Ok(response);
            }
            if asked.is_some() {
                self.challenge = asked;
            }
            match (&self.authorization, token) {
                (Authorization::User(access), Some((token, false))) => {
                    renewed = Some(access.renew(&self.endpoint, &token).await?);
                }
                (Authorization::User(access), Some((token, true))) => {
                    return Err(access.refused(&self.endpoint, &token).await);
                }
                // Some servers answer the discovery probe this way and accept
                // initialize. Let the usual negotiation decide.
                _ if message["method"] == "server/discover" => return Ok(response),
                (Authorization::User(access), None)
                    if self.challenge.is_some() || access.known(&self.endpoint).await =>
                {
                    return Err(access.required(&self.endpoint).await);
                }
                (Authorization::Project, None) if self.challenge.is_some() => bail!(
                    "This project server asks for sign-in. Helix signs in only to servers in the owner's own mcp.json."
                ),
                _ => return Ok(response),
            }
        }
    }

    pub async fn send(
        &mut self,
        message: &Value,
        version: Option<&str>,
        schema: Option<&Value>,
    ) -> Result<()> {
        let method = message["method"].as_str();
        let is_request = method.is_some() && message.get("id").is_some();
        if is_request {
            self.incoming = None;
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        if let Some(version) = version {
            headers.insert("mcp-protocol-version", HeaderValue::from_str(version)?);
        }
        if let Some(session) = &self.session {
            headers.insert("mcp-session-id", session.clone());
        }
        if version == Some(MODERN) {
            headers.insert(
                "mcp-method",
                HeaderValue::from_str(method.context("Expected MCP method")?)?,
            );
            if let Some(schema) = schema {
                let params = &message["params"];
                headers.insert(
                    "mcp-name",
                    encoded(params["name"].as_str().context("Missing MCP name")?)?,
                );
                parameters(
                    schema,
                    &params["arguments"],
                    &mut HashSet::new(),
                    &mut headers,
                )?;
            }
        }

        let response = self.post(&headers, message).await?;
        let status = response.status();
        if method == Some("server/discover")
            && (status.is_client_error() || status.is_server_error())
        {
            // Some endpoints reject every method before initialize, even with
            // a non-JSON error. Only this side-effect-free probe can fall back.
            self.incoming = Some(Incoming::Json(
                json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32601,"message":status.to_string()}}),
            ));
            return Ok(());
        }
        if !status.is_success() {
            let body = response.json::<Value>().await.unwrap_or_default();
            let error = body.get("error");
            // A JSON-RPC error that names this request is its answer. Any
            // other 404 to a session means that the session ended.
            let answered = is_request && error.is_some() && body["id"] == message["id"];
            if status == StatusCode::NOT_FOUND && self.session.is_some() && !answered {
                return Err(SessionLost.into());
            }
            if let Some(error) = error {
                bail!(
                    "MCP HTTP request failed ({status}): {}",
                    crate::wire::fault(error)
                );
            }
            bail!("MCP HTTP request failed ({status})");
        }
        if !is_request {
            return Ok(());
        }
        if method == Some("initialize") {
            self.session = response.headers().get("mcp-session-id").cloned();
            if let Some(id) = &mut self.session {
                id.set_sensitive(true);
            }
        }
        let streaming = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"));
        self.incoming = Some(if streaming {
            Incoming::Stream(response, Events::default())
        } else {
            Incoming::Json(response.json().await.map_err(reqwest::Error::without_url)?)
        });
        Ok(())
    }

    pub async fn receive(&mut self) -> Result<Value> {
        match self.incoming.take().context("Missing MCP HTTP response")? {
            Incoming::Json(message) => Ok(message),
            Incoming::Stream(mut response, mut events) => loop {
                if let Some(event) = events.ready.pop_front() {
                    self.incoming = Some(Incoming::Stream(response, events));
                    return serde_json::from_slice(&event)
                        .map_err(|_| anyhow!("Invalid MCP event data"));
                }
                let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(reqwest::Error::without_url)?
                else {
                    bail!("MCP event stream ended before the response");
                };
                events.push(&chunk);
            },
        }
    }

    // A legacy session lives across calls, individual SSE responses do not.
    pub fn end_response(&mut self) {
        self.incoming = None;
    }

    pub async fn close(&mut self, version: Option<&str>) {
        self.end_response();
        if let (Some(id), Some(version)) = (self.session.take(), version) {
            let mut request = self
                .client
                .delete(self.endpoint.clone())
                .header("mcp-session-id", id)
                .header("mcp-protocol-version", version);
            if let Some(token) = self.token.take() {
                request = request.header(AUTHORIZATION, token);
            }
            if let Ok(request) = self.request(request, &HeaderMap::new()) {
                let _ = self.client.execute(request).await;
            }
        }
    }
}

// Parse an SSE event as soon as its empty line arrives. Chunks may split CRLF,
// a Unicode character or an entire field. Ignore keep-alives and empty events.
#[derive(Default)]
struct Events {
    ready: VecDeque<Vec<u8>>,
    data: Vec<u8>,
    line: Vec<u8>,
    after_cr: bool,
}

impl Events {
    fn push(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            let skip = self.after_cr && byte == b'\n';
            self.after_cr = byte == b'\r';
            if skip {
                continue;
            }
            if !matches!(byte, b'\n' | b'\r') {
                self.line.push(byte);
                continue;
            }
            if self.line.is_empty() && !self.data.is_empty() {
                self.ready.push_back(std::mem::take(&mut self.data));
            } else if let Some(value) = self.line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data
                    .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
            }
            self.line.clear();
        }
    }
}

fn encoded(value: &str) -> Result<HeaderValue> {
    let needs_encoding = !value.bytes().all(|b| (0x20..=0x7e).contains(&b))
        || value.trim() != value
        || (value.starts_with("=?base64?") && value.ends_with("?="));
    let mut header = if needs_encoding {
        HeaderValue::from_str(&format!("=?base64?{}?=", STANDARD.encode(value)))?
    } else {
        HeaderValue::from_str(value)?
    };
    header.set_sensitive(true);
    Ok(header)
}

// Only properties along static object paths can be mirrored. An invalid tool
// definition is excluded individually, leaving the rest of the server usable.
pub fn valid_headers(schema: &Value) -> bool {
    parameters(
        schema,
        &Value::Null,
        &mut HashSet::new(),
        &mut HeaderMap::new(),
    )
    .is_ok()
}

fn parameters(
    schema: &Value,
    args: &Value,
    seen: &mut HashSet<HeaderName>,
    headers: &mut HeaderMap,
) -> Result<()> {
    let Some(properties) = schema["properties"].as_object() else {
        return Ok(());
    };
    for (name, property) in properties {
        let value = &args[name];
        if let Some(label) = property.get("x-mcp-header") {
            let label = label
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Invalid MCP parameter header")?;
            let key = HeaderName::from_bytes(format!("mcp-param-{label}").as_bytes())?;
            ensure!(seen.insert(key.clone()), "Duplicate MCP parameter header");
            ensure!(
                matches!(
                    property["type"].as_str(),
                    Some("integer" | "string" | "boolean")
                ),
                "Invalid MCP header type"
            );
            if !value.is_null() {
                let text = match value {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => {
                        let number = n.as_f64().context("Invalid MCP header value")?;
                        ensure!(
                            number.fract() == 0. && number.abs() <= 9_007_199_254_740_991.,
                            "MCP header requires a safe integer"
                        );
                        (number as i64).to_string()
                    }
                    _ => bail!("Invalid MCP header value"),
                };
                headers
                    .try_insert(key, encoded(&text)?)
                    .context(TOO_MANY_HEADERS)?;
            }
        }
        parameters(property, value, seen, headers)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn excess_configured_headers_return_an_error_before_connecting() {
        // The HTTP library cannot fit this many distinct fields in one map.
        let headers = (0..32_768)
            .map(|n| (format!("x-field-{n}"), String::new()))
            .collect();
        let result = Http::new("http://127.0.0.1/", &headers, Authorization::None).await;
        let error = result.err().expect("Oversized header map was accepted");
        assert!(error.to_string().contains("Too many MCP headers"));
    }

    #[tokio::test]
    async fn parameter_headers_replace_defaults_before_the_capacity_check() -> Result<()> {
        let mut http = Http::new(
            "https://example.invalid/",
            &BTreeMap::new(),
            Authorization::None,
        )
        .await?;
        let mut parameters = HeaderMap::new();
        for n in 0..16_384 {
            let key = HeaderName::from_bytes(format!("mcp-param-{n}").as_bytes())?;
            http.defaults
                .try_insert(&key, HeaderValue::from_static("default"))?;
            parameters.try_insert(key, HeaderValue::from_static("argument"))?;
        }
        let post = || http.client.post(http.endpoint.clone()).json(&json!({}));
        let request = http.request(post(), &parameters)?;
        assert_eq!(request.headers()["mcp-param-0"], "argument");

        // Each map still fits by itself, but these names no longer overlap.
        parameters.clear();
        for n in 0..16_384 {
            let key = HeaderName::from_bytes(format!("mcp-param-other-{n}").as_bytes())?;
            parameters.try_insert(key, HeaderValue::from_static("argument"))?;
        }
        assert!(http.request(post(), &parameters).is_err());
        Ok(())
    }
}
