use crate::{
    Attempts, Provider,
    net::{SHORT, backoff, decode, identifier},
    state::{Account, Availability, Capabilities, LIMIT, Model},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Utc};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Response;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc::Sender, time::Instant};
use tokio_util::sync::CancellationToken;

const ASTRA: &str = "gpt-6.3-astra";
const NO_ASTRA: &str = "GPT-6.3 Astra is unavailable for this ChatGPT account. Check your workspace or refresh the model list.";
const UNSUPPORTED: &str = "subscription_sharing_unsupported_capability";
const EXCEEDED: &str = "subscription_sharing_usage_limit_exceeded";

fn models(body: &Value) -> Result<Vec<Model>> {
    body["models"]
        .as_array()
        .context("Missing ChatGPT model catalog.")?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .map(|m| {
            Ok(Model {
                slug: m["slug"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Missing model ID.")?
                    .into(),
                display_name: m["display_name"]
                    .as_str()
                    .context("Missing model name.")?
                    .into(),
            })
        })
        .collect()
}

fn prepare(mut body: Value, slug: &str) -> Result<Value> {
    ensure!(
        body.get("model").is_none_or(|m| m == slug || m == ASTRA),
        "Only GPT-6.3 Astra can be used in Helix."
    );
    let input = body["input"]
        .as_array()
        .context("ChatGPT needs a complete input array.")?;
    ensure!(
        !input.iter().any(|item| item["role"] == "system"),
        "Use developer instructions for ChatGPT."
    );
    for field in [
        "background",
        "conversation",
        "max_output_tokens",
        "max_tool_calls",
        "metadata",
        "moderation",
        "multi_agent",
        "previous_response_id",
        "prompt",
        "prompt_cache_retention",
        "safety_identifier",
        "temperature",
        "top_logprobs",
        "top_p",
        "truncation",
        "user",
    ] {
        ensure!(
            body.get(field).is_none(),
            "ChatGPT plan usage does not support {field}."
        );
    }
    let persistent = body.pointer("/reasoning/experimental/persistent").is_some();
    if persistent {
        ensure!(
            body.pointer("/reasoning/experimental/persistent/deadline") == Some(&json!("24h"))
                && body.pointer("/reasoning/effort").is_none(),
            "Native Persistent requires a 24h deadline and no effort setting."
        );
        if let Some(deadline) = input
            .iter()
            .rev()
            .find(|i| i["type"] == "reasoning_deadline")
        {
            ensure!(
                cutoff(deadline)? > Utc::now(),
                "The native Persistent deadline has expired. Choose local continuation or start a new run."
            );
        }
    }
    // Use the same catalog choice for routing and self-identification, on every request.
    let model = identifier(Some(slug)).context("Unexpected Astra catalog identifier.")?;
    let role = body["instructions"].as_str().unwrap_or(
        "You are running an isolated capability check. Follow its test instruction exactly.",
    );
    body["instructions"] = json!(format!(
        "You are OpenAI GPT-6.3 Astra (model ID {model}), running in Helix, an independent macOS app connected through the user's ChatGPT plan. {role}"
    ));
    body["model"] = json!(slug);
    body["store"] = json!(false);
    body["stream"] = json!(true);
    let include = body
        .as_object_mut()
        .unwrap()
        .entry("include")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("Expected a list of ChatGPT result fields.")?;
    if !include.iter().any(|v| v == "reasoning.encrypted_content") {
        include.push(json!("reasoning.encrypted_content"));
    }
    // The direct plan route accepts local functions grouped in a namespace.
    let mut hosted = vec![];
    let mut functions = vec![];
    if let Some(tools) = body.get_mut("tools") {
        for tool in tools
            .as_array_mut()
            .context("Expected a list of ChatGPT tools.")?
            .drain(..)
        {
            match tool["type"].as_str() {
                Some("function" | "custom") => functions.push(tool),
                Some("web_search" | "clock" | "namespace") => hosted.push(tool),
                _ => bail!("Unsupported tool for ChatGPT plan usage."),
            }
        }
    }
    if !functions.is_empty() {
        ensure!(
            !hosted
                .iter()
                .any(|t| t["type"] == "namespace" && t["name"] == "helix"),
            "Duplicate Helix tool namespace."
        );
        hosted.push(json!({"type":"namespace","name":"helix","description":"Local tools provided by Helix.","tools":functions}));
    }
    if persistent && !hosted.iter().any(|t| t["type"] == "clock") {
        hosted.push(json!({"type":"clock"}));
    }
    if !hosted.is_empty() {
        body["tools"] = Value::Array(hosted);
    }
    Ok(body)
}

fn cutoff(item: &Value) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(
        item["deadline"]
            .as_str()
            .context("Missing native deadline.")?,
    )
    .context("Invalid native deadline.")?
    .to_utc())
}

fn output(response: &Value) -> &[Value] {
    response["output"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn text(response: &Value) -> String {
    output(response)
        .iter()
        .filter(|m| m["type"] == "message" && m["phase"] != "commentary")
        .flat_map(|m| m["content"].as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .collect()
}

fn cited_search(response: &Value) -> bool {
    let items = output(response);
    items
        .iter()
        .any(|i| i["type"] == "web_search_call" && i["status"] == "completed")
        && items
            .iter()
            .filter(|m| m["type"] == "message" && m["phase"] != "commentary")
            .flat_map(|m| m["content"].as_array().into_iter().flatten())
            .filter(|part| part["text"].as_str().is_some_and(|s| !s.is_empty()))
            .flat_map(|part| part["annotations"].as_array().into_iter().flatten())
            .any(|a| {
                a["type"] == "url_citation"
                    && a["url"]
                        .as_str()
                        .and_then(|s| reqwest::Url::parse(s).ok())
                        .is_some_and(|u| {
                            matches!(u.scheme(), "https" | "http")
                                && u.host_str().is_some()
                                && u.username().is_empty()
                                && u.password().is_none()
                        })
            })
}

/// Only safe identifiers leave this boundary. Arbitrary admission error text
/// can include user input and must never appear in event logs.
#[derive(Debug)]
struct Failure {
    code: String,
    param: Option<String>,
    status: u16,
    shape: &'static str,
    request_id: Option<String>,
}

impl Failure {
    fn parse(body: &Value, status: u16, request_id: Option<String>, default: &'static str) -> Self {
        let (shape, error) = if body.get("error").is_some() {
            ("error", &body["error"])
        } else if body.get("detail").is_some() {
            ("detail", body)
        } else {
            (default, body)
        };
        let code = identifier(
            error["code"]
                .as_str()
                .or_else(|| error["reason"].as_str())
                .or_else(|| error.as_str()),
        )
        .unwrap_or(default)
        .to_owned();
        Self {
            code,
            param: identifier(error["param"].as_str()).map(String::from),
            status,
            shape,
            request_id,
        }
    }

    fn temporary(&self) -> bool {
        matches!(
            &*self.code,
            "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable"
        ) || self.status == 503 && self.code == "admission"
    }

    fn guidance(&self) -> &'static str {
        match &*self.code {
            EXCEEDED => LIMIT,
            UNSUPPORTED => {
                "The ChatGPT plan route rejected a capability. Check available modes and tools."
            }
            "subscription_sharing_user_not_eligible" => {
                "This account or workspace cannot use the ChatGPT plan here."
            }
            "subscription_sharing_invalid_user" => {
                "ChatGPT could not verify this account. Check your sign-in."
            }
            "subscription_sharing_route_not_supported" => {
                "The selected ChatGPT plan route is unsupported."
            }
            "response.incomplete" => "ChatGPT did not complete the response.",
            _ if self.temporary() => {
                "ChatGPT plan usage is temporarily unavailable. Try again later."
            }
            _ if self.status == 401 => "ChatGPT could not verify sign-in or plan access.",
            _ if self.status == 403 => {
                "The workspace or serving policy blocked this ChatGPT request."
            }
            _ => "ChatGPT request failed.",
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (HTTP {}, {}, {}",
            self.guidance(),
            self.status,
            self.shape,
            self.code
        )?;
        if let Some(param) = &self.param {
            write!(f, ", field {param}")?;
        }
        if let Some(id) = &self.request_id {
            write!(f, ", request {id}")?;
        }
        write!(f, ")")
    }
}
impl std::error::Error for Failure {}

fn request_id(response: &Response) -> Option<String> {
    identifier(
        response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok()),
    )
    .map(String::from)
}

async fn admission(response: Response) -> Failure {
    let status = response.status().as_u16();
    let id = request_id(&response);
    let body: Value = decode(response).await.unwrap_or_default();
    Failure::parse(&body, status, id, "admission")
}

struct Terminal {
    event: Value,
    failure: Option<Failure>,
    emitted: bool,
}

async fn send(events: Option<&Sender<Value>>, event: Value) -> Result<()> {
    if let Some(tx) = events {
        tx.send(event)
            .await
            .map_err(|_| anyhow!("ChatGPT event consumer closed."))?;
    }
    Ok(())
}

async fn consume(response: Response, events: Option<&Sender<Value>>) -> Result<Terminal> {
    let id = request_id(&response);
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Ok(Terminal {
            event: Value::Null,
            failure: Some(admission(response).await),
            emitted: false,
        });
    }
    let mut stream = response.bytes_stream().eventsource();
    let mut emitted = false;
    while let Some(frame) = stream.next().await {
        let data = frame
            .map_err(|_| anyhow!("ChatGPT event stream interrupted."))?
            .data;
        if data.trim() == "[DONE]" {
            break;
        }
        let event: Value =
            serde_json::from_str(&data).map_err(|_| anyhow!("Malformed ChatGPT stream event."))?;
        let kind = event["type"]
            .as_str()
            .context("ChatGPT event type missing.")?;
        let failure = match kind {
            "response.completed" => {
                ensure!(
                    event["response"]["output"].is_array()
                        && event["response"]
                            .get("status")
                            .is_none_or(|s| s == "completed"),
                    "Invalid ChatGPT completion."
                );
                None
            }
            "response.failed" => Some(Failure::parse(
                &event["response"],
                status,
                id,
                "response.failed",
            )),
            "response.incomplete" => Some(Failure::parse(
                &event["response"]["incomplete_details"],
                status,
                id,
                "response.incomplete",
            )),
            "error" => Some(Failure::parse(&event, status, id, "error")),
            _ => {
                if !matches!(
                    kind,
                    "response.created" | "response.in_progress" | "response.queued"
                ) {
                    emitted = true;
                }
                send(events, event).await?;
                continue;
            }
        };
        return Ok(Terminal {
            event,
            failure,
            emitted,
        });
    }
    bail!("ChatGPT stream interrupted before response.completed.")
}

impl Provider {
    pub(super) async fn catalog(&self, account: &Account, force: bool) -> Result<()> {
        let mut last = account.session.catalog.lock().await;
        self.current(account)?;
        if !force && last.is_some_and(|time| time.elapsed() < Duration::from_secs(900)) {
            return Ok(());
        }
        *last = None;
        let credentials = self.credentials(account).await?;
        let http = &self.0.http;
        for attempt in 0..3 {
            self.current(account)?;
            let response = http
                .client
                .get(format!("{}/models", http.resource))
                .bearer_auth(&credentials.access_token)
                .timeout(SHORT)
                .send()
                .await
                .map_err(|_| anyhow!("ChatGPT model catalog is unreachable."))?;
            if !response.status().is_success() {
                let error = admission(response).await;
                if error.temporary() && attempt < 2 {
                    backoff(attempt).await;
                    continue;
                }
                if error.code == EXCEEDED {
                    self.0.state.update(account, |a| {
                        a.usage_limited = true;
                        a.notice = Some(LIMIT.into());
                    })?;
                }
                return Err(error.into());
            }
            let visible = models(&decode(response).await?)?;
            self.current(account)?;
            self.0.state.update(account, |a| {
                let previous = a.model().map(str::to_owned);
                a.models = visible;
                if a.model() != previous.as_deref() {
                    a.capabilities = Capabilities::default();
                }
                if a.model().is_none() {
                    a.capabilities.chat = Availability::Unavailable;
                    a.notice = Some(NO_ASTRA.into());
                } else if !a.usage_limited {
                    a.notice = None;
                }
            })?;
            *last = Some(Instant::now());
            return Ok(());
        }
        unreachable!()
    }

    pub(super) async fn stream(
        &self,
        account: &Account,
        request: Value,
        events: Option<Sender<Value>>,
        cancel: CancellationToken,
        attempts: Attempts,
    ) -> Result<Value> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("ChatGPT request cancelled."),
            _ = account.session.end.cancelled() => bail!("ChatGPT session ended."),
            result = self.infer(account,request,events.as_ref(),&attempts) => result,
        }
    }

    async fn infer(
        &self,
        account: &Account,
        request: Value,
        events: Option<&Sender<Value>>,
        attempts: &Attempts,
    ) -> Result<Value> {
        self.current(account)?.check_inference()?;
        self.catalog(account, false).await?;
        let current = self.current(account)?;
        let slug = current.model().context(NO_ASTRA)?;
        let body = prepare(request, slug)?;
        let persistent = body.pointer("/reasoning/experimental/persistent").is_some();
        let web = body["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|x| x["type"] == "web_search"));
        let http = &self.0.http;
        for attempt in 0..3 {
            let credentials = self.credentials(account).await?;
            let request = http
                .client
                .post(format!("{}/responses", http.resource))
                .bearer_auth(&credentials.access_token)
                .json(&body)
                .header("Accept", "text/event-stream");
            self.0.state.start_attempt(account, slug)?;
            attempts.begin();
            let response = request.send().await.map_err(|_| {
                anyhow!("ChatGPT could not start a response. Check your connection.")
            })?;
            let mut terminal = consume(response, events).await?;
            let response = &terminal.event["response"];
            attempts.settle(&response["usage"]);
            self.0.state.update(account, |a| {
                a.usage.settle(&response["usage"]);
                if !a.connected || a.model() != Some(slug) {
                    return;
                }
                if let Some(error) = &terminal.failure {
                    if error.code == EXCEEDED {
                        a.usage_limited = true;
                        a.notice = Some(LIMIT.into());
                    } else if error.code == UNSUPPORTED {
                        if persistent
                            && (!web
                                || error.param.as_deref().is_some_and(|p| {
                                    p.contains("reasoning") || p.contains("clock")
                                }))
                        {
                            a.capabilities.persistent = Availability::Unavailable;
                        } else if web && !persistent {
                            a.capabilities.web_search = Availability::Unavailable;
                        }
                    }
                } else {
                    if events.is_some() && !text(response).is_empty() {
                        a.capabilities.chat = Availability::Verified;
                    }
                    if web && cited_search(response) {
                        a.capabilities.web_search = Availability::Verified;
                    }
                }
            })?;
            if let Some(error) = terminal.failure {
                // Retry only an explicit temporary refusal, before any output,
                // usage or local function can have affected the caller.
                if error.temporary()
                    && attempt < 2
                    && !terminal.emitted
                    && response["usage"].is_null()
                    && output(response).is_empty()
                {
                    backoff(attempt).await;
                    continue;
                }
                if !terminal.event.is_null() {
                    send(events, terminal.event).await?;
                }
                return Err(error.into());
            }
            if events.is_some() {
                send(events, terminal.event.clone()).await?;
            }
            return Ok(terminal.event["response"].take());
        }
        unreachable!()
    }

    pub(super) async fn probe(&self, account: &Account, kind: &str) -> Result<()> {
        let ask = |body| {
            self.stream(
                account,
                body,
                None,
                CancellationToken::new(),
                Attempts::default(),
            )
        };
        match kind {
            "chat" => {
                let result =
                    ask(json!({"input":[{"role":"user","content":"Reply with exactly OK."}]}))
                        .await?;
                ensure!(
                    text(&result).trim() == "OK",
                    "Astra completed the request without the expected OK."
                );
                self.0
                    .state
                    .update(account, |a| a.capabilities.chat = Availability::Verified)?;
            }
            "web_search" => {
                let result = ask(json!({
                    "input":[{"role":"user","content":"Use web search to find the IANA page about example domains. Reply in one short sentence and cite its URL."}],
                    "tools":[{"type":"web_search"}]
                })).await?;
                ensure!(
                    cited_search(&result),
                    "Search was not verified. A completed web search and URL citation are required."
                );
            }
            "persistent" => {
                let mut body = json!({
                    "input":[{"role":"user","content":"Call confirm_probe exactly once, then reply with exactly OK after it returns true."}],
                    "tools":[{"type":"function","name":"confirm_probe","description":"Local connectivity check that returns true.","strict":true,
                        "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}],
                    "reasoning":{"experimental":{"persistent":{"deadline":"24h"}}}
                });
                let first = ask(body.clone()).await?;
                let deadline = cutoff(
                    output(&first)
                        .iter()
                        .find(|i| i["type"] == "reasoning_deadline")
                        .context("Native Persistent did not return a deadline.")?,
                )?;
                let mut calls = output(&first)
                    .iter()
                    .filter(|i| i["type"] == "function_call");
                let call = calls
                    .next()
                    .context("Native Persistent did not request the local check.")?;
                ensure!(
                    calls.next().is_none()
                        && call["name"] == "confirm_probe"
                        && call["call_id"].is_string(),
                    "Unexpected Persistent probe call."
                );
                let input = body["input"].as_array_mut().unwrap();
                input.extend(output(&first).iter().cloned());
                input.push(json!({"type":"function_call_output","call_id":call["call_id"],"output":"true"}));
                let next = ask(body).await?;
                if let Some(item) = output(&next)
                    .iter()
                    .find(|i| i["type"] == "reasoning_deadline")
                {
                    ensure!(
                        cutoff(item)? == deadline,
                        "The native Persistent cutoff changed during the probe."
                    );
                }
                ensure!(
                    text(&next).trim() == "OK",
                    "Persistent continuation did not return the expected OK."
                );
                self.0.state.update(account, |a| {
                    a.capabilities.persistent = Availability::Verified
                })?;
            }
            _ => bail!("Unknown ChatGPT capability check."),
        }
        Ok(())
    }
}
