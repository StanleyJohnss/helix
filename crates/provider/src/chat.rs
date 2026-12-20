use crate::{
    Attempts, Provider,
    limits::{PlanLimits, reset_time},
    net::{SHORT, backoff, body_bytes, decode, diagnostic, identifier, network_error},
    state::{Account, Availability, Capabilities, Credentials, LIMIT, Model},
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
            // Catalogs may expose the fixed levels as strings or presets.
            // Only retain mode metadata, never provider-supplied instructions.
            let mut advertises_persistent = m["default_reasoning_level"] == "persistent";
            let effort_levels = m["supported_reasoning_levels"].as_array().map(|levels| {
                let mut allowed = Vec::new();
                for item in levels {
                    let Some(level) = item.as_str().or_else(|| item["effort"].as_str()) else {
                        continue;
                    };
                    if level == "persistent" {
                        advertises_persistent = true;
                    }
                    if Model::EFFORTS.contains(&level) && !allowed.iter().any(|s| s == level) {
                        allowed.push(level.to_owned());
                    }
                }
                allowed
            });
            let default_effort = m["default_reasoning_level"]
                .as_str()
                .filter(|level| Model::EFFORTS.contains(level))
                .map(str::to_owned);
            Ok(Model {
                effort_levels,
                default_effort,
                advertises_persistent,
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
    }
    // Use the same catalog choice for routing and self-identification, on every request.
    let model = identifier(Some(slug)).context("Unexpected Astra catalog identifier.")?;
    let role = body["instructions"]
        .as_str()
        .unwrap_or("Follow the user's instructions.");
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

#[derive(Clone, Copy)]
enum ModeError {
    Unavailable(&'static str),
    InvalidReply(&'static str),
}

// The first reply must establish a valid deadline. A missing timing item on
// continuation keeps the existing cutoff. A protocol error in a single run
// should not disable the mode for every other run on the account.
fn check_mode(
    request: &Value,
    terminal: &Terminal,
    prior: Option<DateTime<Utc>>,
) -> Option<ModeError> {
    use ModeError::{InvalidReply, Unavailable};
    let persistent = request
        .pointer("/reasoning/experimental/persistent")
        .is_some();
    if let Some(error) = &terminal.failure {
        return (persistent && error.native_refusal(request)).then_some(Unavailable(
            "ChatGPT rejected native Persistent. Choose a fixed effort or select Check again in Settings."
        ));
    }
    let response = &terminal.event["response"];
    if !persistent {
        let requested = request["reasoning"]["effort"].as_str()?;
        let actual = response["reasoning"]["effort"].as_str()?;
        return (requested!=actual).then_some(InvalidReply(
            "ChatGPT reported a different reasoning effort. Helix stopped before running local tools."
        ));
    }
    let mut expected = prior;
    for item in output(response)
        .iter()
        .filter(|i| i["type"] == "reasoning_deadline")
    {
        let Ok(end) = cutoff(item) else {
            return Some(InvalidReply(
                "ChatGPT returned an invalid Persistent deadline.",
            ));
        };
        if expected.is_some_and(|deadline| deadline != end) {
            return Some(InvalidReply(
                "ChatGPT changed the native Persistent deadline. Helix stopped before running local tools.",
            ));
        }
        if end <= Utc::now() {
            return Some(InvalidReply(
                "ChatGPT returned an expired Persistent deadline. Start a new run.",
            ));
        }
        expected = Some(end);
    }
    expected.is_none().then_some(Unavailable(
        "ChatGPT did not confirm a native Persistent deadline. Choose a fixed effort or select Check again in Settings."
    ))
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

/// Preserve provider explanations for chat and search while keeping OAuth
/// credentials and request URLs out of the displayed error.
#[derive(Debug)]
struct Failure {
    code: String,
    param: Option<String>,
    status: u16,
    shape: &'static str,
    rejects_native: bool,
    request_id: Option<String>,
    reason: Option<String>,
    reset: Option<i64>,
    before_work: bool,
}

impl Failure {
    fn parse(
        body: &Value,
        status: u16,
        request_id: Option<String>,
        default: &'static str,
        credentials: &Credentials,
    ) -> Self {
        let (shape, error) = if body.get("error").is_some() {
            ("error", &body["error"])
        } else if let Some(detail) = body.get("detail") {
            ("detail", if detail.is_object() { detail } else { body })
        } else {
            (default, body)
        };
        let secrets = [
            credentials.access_token.as_str(),
            credentials.refresh_token.as_str(),
            credentials.id_token.as_str(),
        ];
        let safe = |field: &str| !secrets.iter().any(|s| !s.is_empty() && field.contains(s));
        let code = identifier(
            error["code"]
                .as_str()
                .or_else(|| error["reason"].as_str())
                .or_else(|| error["type"].as_str())
                .or_else(|| error.as_str()),
        )
        .filter(|id| safe(id))
        .unwrap_or(default)
        .to_owned();
        let message = error["message"]
            .as_str()
            .or_else(|| body["message"].as_str())
            .or_else(|| error["detail"].as_str())
            .or_else(|| body["detail"].as_str())
            .or_else(|| error["reason"].as_str())
            .or_else(|| error.as_str())
            .unwrap_or_default();
        let detail = message.to_ascii_lowercase();
        let reason = diagnostic(message, &secrets);
        let reason = (!reason.is_empty() && reason != code).then_some(reason);
        let now = Utc::now().timestamp();
        let reset = reset_time(error, now)
            .or_else(|| reset_time(&error["details"], now))
            .or_else(|| reset_time(body, now));
        let rejects_native = (detail.contains("clock") || detail.contains("persistent"))
            && (code == UNSUPPORTED
                || [
                    "not supported",
                    "unsupported",
                    "not available",
                    "unavailable",
                    "not allowed",
                    "not enabled",
                    "not permitted",
                    "unknown parameter",
                ]
                .iter()
                .any(|s| detail.contains(s)));
        Self {
            code,
            rejects_native,
            param: identifier(error["param"].as_str())
                .filter(|s| safe(s))
                .map(String::from),
            status,
            shape,
            request_id: request_id.filter(|id| safe(id)),
            reason,
            reset,
            before_work: false,
        }
    }

    fn native_refusal(&self, body: &Value) -> bool {
        if !self.can_reject_capability() {
            return false;
        }
        if self.rejects_native {
            return true;
        }
        let Some(param) = self.param.as_deref() else {
            return false;
        };
        if self.code != UNSUPPORTED
            && !matches!(
                self.code.as_str(),
                "unsupported_value" | "unsupported_parameter" | "unsupported_tool"
            )
        {
            return false;
        }
        if param.starts_with("reasoning.experimental.persistent")
            || matches!(param, "reasoning" | "reasoning.experimental" | "clock")
        {
            return true;
        }
        // A rejection of an unrelated local tool does not rule out the clock.
        let idx = param
            .strip_prefix("tools[")
            .and_then(|s| s.split_once(']').map(|x| x.0))
            .or_else(|| {
                param
                    .strip_prefix("tools.")
                    .and_then(|s| s.split('.').next())
            });
        idx.and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|i| body["tools"][i]["type"] == "clock")
    }

    fn quota(&self) -> bool {
        matches!(
            self.code.as_str(),
            EXCEEDED | "insufficient_quota" | "usage_limit_reached"
        )
    }

    fn temporary(&self) -> bool {
        if self.quota() {
            return false;
        }
        matches!(self.status, 429 | 500 | 502 | 503 | 504)
            || matches!(
                self.code.as_str(),
                "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable"
            )
    }

    fn can_reject_capability(&self) -> bool {
        matches!(self.status, 200 | 400 | 403 | 422)
            && !self.quota()
            && !self.temporary()
            && !matches!(
                self.code.as_str(),
                "server_error" | "rate_limit_exceeded" | "temporarily_unavailable"
            )
    }

    fn guidance(&self) -> &'static str {
        match &*self.code {
            EXCEEDED => LIMIT,
            _ if self.temporary() && self.status == 429 => {
                "ChatGPT is receiving too many requests. Try again shortly."
            }
            _ if self.temporary() => "ChatGPT is temporarily unavailable. Try again later.",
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
        write!(f, ")")?;
        if let Some(reason) = &self.reason {
            write!(f, " {reason}")?;
        }
        Ok(())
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

async fn admission(response: Response, credentials: &Credentials) -> (Failure, Value) {
    let status = response.status().as_u16();
    let id = request_id(&response);
    let bytes = body_bytes(response).await;
    let complete = bytes.is_ok();
    let body = match bytes {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) => Value::String(error.to_string()),
    };
    let payload = body
        .get("response")
        .filter(|v| v.is_object())
        .unwrap_or(&body);
    let usage = payload.get("usage").unwrap_or(&body["usage"]).clone();
    let mut failure = Failure::parse(payload, status, id, "admission", credentials);
    // An HTTP failure can still carry a response or billed usage. In that
    // case count the work and return the error without a second generation.
    failure.before_work =
        complete && body["response"].is_null() && usage.is_null() && output(payload).is_empty();
    (failure, usage)
}

struct Terminal {
    event: Value,
    failure: Option<Failure>,
    usage: Value,
}

async fn send(events: &Sender<Value>, event: Value) -> Result<()> {
    events
        .send(event)
        .await
        .map_err(|_| anyhow!("ChatGPT event consumer closed."))
}

async fn consume(
    response: Response,
    events: &Sender<Value>,
    limits: &PlanLimits,
    credentials: &Credentials,
    model: &str,
) -> Result<Terminal> {
    limits.headers(response.headers());
    let id = request_id(&response);
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let (failure, usage) = admission(response, credentials).await;
        return Ok(Terminal {
            event: Value::Null,
            failure: Some(failure),
            usage,
        });
    }
    let mut stream = response.bytes_stream().eventsource();
    while let Some(frame) = stream.next().await {
        let data = frame
            .map_err(|error| match error {
                eventsource_stream::EventStreamError::Transport(e) => {
                    network_error("ChatGPT event stream interrupted.", e)
                }
                _ => anyhow!("Invalid ChatGPT event stream encoding."),
            })?
            .data;
        if data.trim() == "[DONE]" {
            break;
        }
        let event: Value =
            serde_json::from_str(&data).map_err(|_| anyhow!("Malformed ChatGPT stream event."))?;
        let kind = event["type"]
            .as_str()
            .context("ChatGPT event type missing.")?;
        limits.event(&event, model);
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
                credentials,
            )),
            "response.incomplete" => Some(Failure::parse(
                &event["response"]["incomplete_details"],
                status,
                id,
                "response.incomplete",
                credentials,
            )),
            "error" => Some(Failure::parse(&event, status, id, "error", credentials)),
            _ => {
                send(events, event).await?;
                continue;
            }
        };
        let usage = event["response"]["usage"].clone();
        return Ok(Terminal {
            event,
            failure,
            usage,
        });
    }
    bail!("ChatGPT stream interrupted before response.completed.")
}

#[derive(PartialEq)]
pub(super) enum Catalog {
    IfStale,
    Refresh,
    CheckAgain,
}

#[derive(Default)]
struct AdmissionRetries {
    transient: u32,
    renewed: bool,
}

impl AdmissionRetries {
    /// Only an HTTP refusal before streaming can be retried. Keep the
    /// renewable-session recovery separate from the temporary refusal budget.
    async fn retry(
        &mut self,
        provider: &Provider,
        account: &Account,
        error: &Failure,
        previous: Credentials,
    ) -> Result<Option<Credentials>> {
        if !error.before_work {
            return Ok(None);
        }
        if error.status == 401 {
            if self.renewed || previous.refresh_token.is_empty() || error.quota() {
                return Ok(None);
            }
            self.renewed = true;
            return provider
                .credentials_after(account, Some(previous))
                .await
                .map(Some)
                .map_err(|cause| anyhow!("{error} {cause}"));
        }
        if !error.temporary() || self.transient >= 2 {
            return Ok(None);
        }
        backoff(self.transient).await;
        self.transient += 1;
        provider.credentials(account).await.map(Some)
    }
}

impl Provider {
    pub(super) async fn catalog(&self, account: &Account, refresh: Catalog) -> Result<()> {
        let mut last = account.session.catalog.lock().await;
        self.current(account)?;
        if refresh == Catalog::IfStale
            && last.is_some_and(|time| time.elapsed() < Duration::from_secs(900))
        {
            return Ok(());
        }
        *last = None;
        let mut credentials = self.credentials(account).await?;
        let mut retries = AdmissionRetries::default();
        let http = &self.0.http;
        loop {
            self.current(account)?;
            let response = http
                .client
                .get(format!("{}/models", http.resource))
                .bearer_auth(&credentials.access_token)
                .timeout(SHORT)
                .send()
                .await
                .map_err(|e| network_error("ChatGPT model catalog is unreachable.", e))?;
            account.session.limits.headers(response.headers());
            if !response.status().is_success() {
                let (error, _) = admission(response, &credentials).await;
                if let Some(next) = retries.retry(self, account, &error, credentials).await? {
                    credentials = next;
                    continue;
                }
                if error.code == EXCEEDED {
                    self.0
                        .state
                        .update(account, |a| a.pause_usage(error.reset))?;
                }
                return Err(error.into());
            }
            let visible = models(&decode(response).await?)?;
            self.current(account)?;
            self.0.state.update(account, |a| {
                if a.display_name.is_none() {
                    a.display_name = credentials.saved_display_name(a);
                }
                let previous = a.model().map(str::to_owned);
                a.models = visible;
                if a.model() != previous.as_deref() {
                    a.capabilities = Capabilities::default();
                    a.persistent_reason = None;
                } else if refresh != Catalog::IfStale {
                    // A catalog refresh allows a fresh attempt. Only an
                    // actual response can verify support for these features.
                    if matches!(a.capabilities.persistent, Availability::Unavailable) {
                        a.capabilities.persistent = Availability::NotTested;
                        a.persistent_reason = None;
                    }
                    if matches!(a.capabilities.web_search, Availability::Unavailable) {
                        a.capabilities.web_search = Availability::NotTested;
                    }
                }
                if refresh == Catalog::CheckAgain {
                    a.resume_usage();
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
    }

    pub(super) async fn stream(
        &self,
        account: &Account,
        request: Value,
        events: Sender<Value>,
        cancel: CancellationToken,
        attempts: Attempts,
    ) -> Result<Value> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("ChatGPT request cancelled."),
            _ = account.session.end.cancelled() => bail!("ChatGPT session ended."),
            result = self.infer(account,request,&events,&attempts) => result,
        }
    }

    async fn infer(
        &self,
        account: &Account,
        request: Value,
        events: &Sender<Value>,
        attempts: &Attempts,
    ) -> Result<Value> {
        self.current(account)?.check_inference()?;
        self.catalog(account, Catalog::IfStale).await?;
        let current = self.current(account)?;
        let slug = current.model().context(NO_ASTRA)?;
        let body = prepare(request, slug)?;
        let persistent = body.pointer("/reasoning/experimental/persistent").is_some();
        let prior = if persistent {
            body["input"]
                .as_array()
                .and_then(|items| {
                    items
                        .iter()
                        .rev()
                        .find(|item| item["type"] == "reasoning_deadline")
                })
                .map(cutoff)
                .transpose()?
        } else {
            None
        };
        let web = body["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|x| x["type"] == "web_search"));
        let http = &self.0.http;
        let mut credentials = self.credentials(account).await?;
        let mut retries = AdmissionRetries::default();
        loop {
            let request = http
                .client
                .post(format!("{}/responses", http.resource))
                .bearer_auth(&credentials.access_token)
                .json(&body)
                .header("Accept", "text/event-stream");
            // A refresh or backoff can cross the native cutoff.
            ensure!(
                prior.is_none_or(|end| end > Utc::now()),
                "The native Persistent deadline has expired. Start a new run."
            );
            self.0
                .state
                .start_attempt(account, slug, &body["reasoning"])?;
            attempts.begin();
            let response = request
                .send()
                .await
                .map_err(|e| network_error("ChatGPT could not start a response.", e))?;
            let mut terminal = consume(
                response,
                events,
                &account.session.limits,
                &credentials,
                slug,
            )
            .await?;
            let response = &terminal.event["response"];
            attempts.settle(&terminal.usage);
            let mode_error = check_mode(&body, &terminal, prior);
            self.0.state.update(account, |a| {
                a.usage.settle(&terminal.usage);
                if !a.connected || a.model() != Some(slug) {
                    return;
                }
                if let Some(error) = mode_error {
                    if let ModeError::Unavailable(reason) = error {
                        a.capabilities.persistent = Availability::Unavailable;
                        a.persistent_reason = Some(reason.into());
                    }
                } else if let Some(error) = &terminal.failure {
                    if error.code == EXCEEDED {
                        a.pause_usage(error.reset);
                    } else if error.can_reject_capability()
                        && error.code == UNSUPPORTED
                        && web
                        && !persistent
                    {
                        a.capabilities.web_search = Availability::Unavailable;
                    }
                } else {
                    if persistent {
                        a.capabilities.persistent = Availability::Verified;
                        a.persistent_reason = None;
                    }
                    if !text(response).is_empty() {
                        a.capabilities.chat = Availability::Verified;
                    }
                    if web && cited_search(response) {
                        a.capabilities.web_search = Availability::Verified;
                    }
                }
            })?;
            if let Some(ModeError::Unavailable(reason) | ModeError::InvalidReply(reason)) =
                mode_error
            {
                if let Some(error) = terminal.failure {
                    if !terminal.event.is_null() {
                        send(events, terminal.event).await?;
                    }
                    bail!("{reason} {error}");
                }
                bail!("{reason}");
            }
            if let Some(error) = terminal.failure {
                if !terminal.event.is_null() {
                    send(events, terminal.event).await?;
                } else if let Some(next) = retries.retry(self, account, &error, credentials).await?
                {
                    credentials = next;
                    continue;
                }
                return Err(error.into());
            }
            send(events, terminal.event.clone()).await?;
            return Ok(terminal.event["response"].take());
        }
    }
}
