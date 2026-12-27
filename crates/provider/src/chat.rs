use crate::{
    Attempts, Provider,
    limits::{PlanLimits, reset_time},
    net::{
        NetworkError, SHORT, backoff, body_bytes, decode, diagnostic, identifier, network_error,
    },
    oauth::OAuthError,
    state::{Account, Availability, Capabilities, Credentials, LIMIT, Model, NO_ASTRA, SpeedTier},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Utc};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Response;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{sync::mpsc::Sender, time::Instant};
use tokio_util::sync::CancellationToken;

pub(crate) mod ws;

const UNSUPPORTED: &str = "subscription_sharing_unsupported_capability";
const EXCEEDED: &str = "subscription_sharing_usage_limit_exceeded";
const SOURCES: &str = "web_search_call.action.sources";
const CACHE_KEY: &str = "prompt_cache_key";
const MISSING_INPUT: &str = "ChatGPT needs a complete input array.";

/// A stable key for one registration and replay history. No message or path is involved.
pub fn prompt_cache_key(account: &str, scope: &str) -> String {
    // A tuple of UTF-8 strings always encodes as JSON and Vec has no I/O failure.
    let pair = serde_json::to_vec(&("helix-prompt-v1", account, scope)).expect("JSON string tuple");
    format!("{:x}", Sha256::digest(pair))
}

fn models(body: &Value) -> Result<Vec<Model>> {
    let mut seen = std::collections::HashSet::new();
    Ok(body["models"]
        .as_array()
        .context("Missing ChatGPT model catalog.")?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let slug = m["slug"].as_str().filter(|s| !s.trim().is_empty())?;
            if !seen.insert(slug) {
                return None;
            }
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
            Some(Model {
                effort_levels,
                default_effort,
                advertises_persistent,
                supports_persistent: m["supports_persistent"].as_bool(),
                context_window: m["context_window"].as_u64().filter(|n| *n > 0),
                capabilities: Capabilities::default(),
                persistent_reason: None,
                speed_tiers: speeds(&m["service_tiers"]),
                fast_tier: None,
                slug: slug.into(),
                display_name: m["display_name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(slug)
                    .into(),
            })
        })
        .collect())
}

/// The normal speed is the absence of a tier, so an entry for it is left out.
fn speeds(tiers: &Value) -> Vec<SpeedTier> {
    let mut found: Vec<SpeedTier> = vec![];
    for tier in tiers.as_array().into_iter().flatten() {
        let text = |key: &str| tier[key].as_str().unwrap_or_default().trim().to_owned();
        let id = text("id");
        // Keep the exact wire ID, including legacy Fast IDs. Only fill a
        // missing label for an explicitly listed, recognized tier.
        let name = match text("name") {
            name if !name.is_empty() => name,
            _ if id == "fast" || id == "priority" => "Fast".into(),
            _ if id == "ultrafast" => "Ultrafast".into(),
            _ => continue,
        };
        if id.is_empty()
            || ["auto", "default", "standard"].contains(&id.as_str())
            || found.iter().any(|t| t.id == id)
        {
            continue;
        }
        found.push(SpeedTier {
            id,
            name,
            note: text("description"),
            refused: false,
        });
    }
    found
}

fn prepare(mut body: Value, model: &Model) -> Result<Value> {
    let input = body["input"].as_array().context(MISSING_INPUT)?;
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
    let name = &model.display_name;
    let slug = &model.slug;
    let role = body["instructions"]
        .as_str()
        .unwrap_or("Follow the user's instructions.");
    body["instructions"] = json!(format!(
        "You are OpenAI {name} (model ID {slug}), running in Helix, an independent macOS app connected through the user's ChatGPT plan.\n\n{role}"
    ));
    body["model"] = json!(slug);
    body["store"] = json!(false);
    body["stream"] = json!(true);
    // HTTP recovery can add context_compression to the image settings from a socket turn.
    ensure!(
        body["image"].is_null() || body["image"].is_object(),
        "Expected a ChatGPT image settings object."
    );
    let fields = body
        .as_object_mut()
        .context("Expected a ChatGPT request object.")?;
    // A model that lost the tier continues at its normal speed. Only a tier
    // from the catalog is ever sent.
    if let Some(tier) = fields.get("service_tier") {
        ensure!(!persistent, "Persistent has no speed setting.");
        if !model.speeds().any(|t| tier == t.id.as_str()) {
            fields.remove("service_tier");
        }
    }
    let include = fields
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
                Some("video_read") if tool["execution"] == "client" => hosted.push(tool),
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
        let mut namespace = json!({"type":"namespace","name":"helix","description":"Local tools provided by Helix."});
        namespace["tools"] = Value::Array(functions);
        hosted.push(namespace);
    }
    if persistent && !hosted.iter().any(|t| t["type"] == "clock") {
        hosted.push(json!({"type":"clock"}));
    }
    if !hosted.is_empty() {
        // Put optional tools after the shared prefix even if a caller supplied
        // them first. Keep the order of functions within each namespace intact.
        hosted.sort_by_key(|tool| match tool["type"].as_str() {
            Some("namespace") if tool["name"] == "helix" => 0,
            Some("web_search") => 1,
            Some("clock") => 3,
            Some("video_read") => 4,
            _ => 2,
        });
        body["tools"] = Value::Array(hosted);
    }
    Ok(body)
}

/// The body that would be sent for this catalog entry, for the local payload
/// audit. It needs no account and dispatches nothing.
#[cfg(feature = "fixture")]
pub fn wire(request: Value, catalog: &Value) -> Result<Vec<u8>> {
    let [model] = models(&json!({"models":[catalog]}))?
        .try_into()
        .map_err(|_| anyhow!("Expected one catalog model."))?;
    // Same serializer as RequestBuilder::json.
    Ok(serde_json::to_vec(&prepare(request, &model)?)?)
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

fn has_tool(body: &Value, name: &str) -> bool {
    body["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["type"] == name))
}

#[derive(Clone, Copy)]
enum OptionalFeature {
    Summary,
    Search,
    Sources,
    Speed,
    CacheKey,
}

impl OptionalFeature {
    // A dedicated research request would be useless without search. Only a
    // regular agent turn has a local tool namespace it can continue with.
    fn omit(self, body: &mut Value) -> bool {
        let Some(fields) = body.as_object_mut() else {
            return false;
        };
        match self {
            Self::Summary => {
                let Some(reasoning) = fields.get_mut("reasoning").and_then(Value::as_object_mut)
                else {
                    return false;
                };
                if reasoning.get("summary").and_then(Value::as_str) != Some("auto") {
                    return false;
                }
                reasoning.remove("summary");
                if reasoning.is_empty() {
                    fields.remove("reasoning");
                }
            }
            Self::Search => {
                let Some(tools) = fields.get_mut("tools").and_then(Value::as_array_mut) else {
                    return false;
                };
                if !tools.iter().any(|t| t["type"] == "namespace") {
                    return false;
                }
                let count = tools.len();
                tools.retain(|t| t["type"] != "web_search");
                if count == tools.len() {
                    return false;
                }
                Self::Sources.omit(body);
            }
            Self::Sources => {
                let Some(include) = fields.get_mut("include").and_then(Value::as_array_mut) else {
                    return false;
                };
                let count = include.len();
                include.retain(|v| v != SOURCES);
                return count != include.len();
            }
            Self::Speed => return fields.remove("service_tier").is_some(),
            Self::CacheKey => return fields.remove(CACHE_KEY).is_some(),
        }
        true
    }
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

fn has_text(response: &Value) -> bool {
    output(response)
        .iter()
        .filter(|m| m["type"] == "message" && m["phase"] != "commentary")
        .flat_map(|m| m["content"].as_array().into_iter().flatten())
        .any(|part| part["text"].as_str().is_some_and(|s| !s.is_empty()))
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
    rejected_media: Option<&'static str>,
    rejected_working_note: bool,
    request_id: Option<String>,
    reason: Option<String>,
    reset: Option<i64>,
    before_work: bool,
}

fn field_index(suffix: &str) -> Option<usize> {
    suffix
        .strip_prefix('[')
        .and_then(|s| s.split_once(']').map(|x| x.0))
        .or_else(|| suffix.strip_prefix('.').and_then(|s| s.split('.').next()))?
        .parse()
        .ok()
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
            rejected_media: None,
            rejected_working_note: false,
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

    fn unsupported(&self, detail: &str) -> bool {
        matches!(
            self.code.as_str(),
            UNSUPPORTED
                | "unsupported_value"
                | "unsupported_parameter"
                | "unsupported_tool"
                | "unknown_parameter"
        ) || [
            "not supported",
            "unsupported",
            "not available",
            "not allowed",
            "disabled",
            "not enabled",
            "unknown parameter",
        ]
        .iter()
        .any(|hint| detail.contains(hint))
    }

    // Resolve indexed fields against the exact request after tool namespacing.
    // A plain "unsupported capability" does not tell us which input failed.
    fn media_refusal(&self, body: &Value) -> Option<&'static str> {
        if !self.before_work || !self.can_reject_capability() {
            return None;
        }
        if let Some(tool) = self.tool_field(body) {
            return (tool == "video_read").then_some("video");
        }
        let field = self.param.as_deref().unwrap_or_default();
        if let Some(index) = self.indexed_field("input") {
            let item = &body["input"][index];
            if item["type"]
                .as_str()
                .is_some_and(|kind| kind.starts_with("video_"))
            {
                return Some("video");
            }
            if let Some((_, content)) = field.split_once(".content")
                && let Some(part) = field_index(content)
            {
                return match item["content"][part]["type"].as_str()? {
                    "input_audio" => Some("audio"),
                    "input_video_reference" => Some("video"),
                    _ => None,
                };
            }
        }
        fn modality(value: &str) -> Option<&'static str> {
            let words = || value.split(|c: char| !c.is_ascii_alphanumeric());
            match (words().any(|w| w == "audio"), words().any(|w| w == "video")) {
                (true, true) => Some("both"),
                (true, false) => Some("audio"),
                (false, true) => Some("video"),
                _ => None,
            }
        }
        if let Some(kind) = modality(field).or_else(|| modality(&self.code)) {
            return Some(kind);
        }
        if !matches!(field, "" | "input" | "tools") && self.indexed_field("input").is_none() {
            return None;
        }
        let detail = self.reason.as_deref()?.to_ascii_lowercase();
        if detail.contains("web_search") || detail.contains("web search") {
            return None;
        }
        if self.unsupported(&detail) || detail.contains("invalid") || detail.contains("too large") {
            return modality(&detail);
        }
        None
    }

    // Admit recovery only for a specific new note, never a user quoting
    // one, an older fragment, or an error naming the input in general.
    fn note_refusal(&self, body: &Value) -> bool {
        if !self.before_work
            || self.rejected_media.is_some()
            || !matches!(self.status, 400 | 422)
            || !matches!(
                self.code.as_str(),
                "invalid_request_error" | "invalid_value"
            )
        {
            return false;
        }
        let Some(index) = self.indexed_field("input") else {
            return false;
        };
        let field = self.param.as_deref().unwrap_or_default();
        let item = field.strip_suffix(".content").unwrap_or(field);
        if item != format!("input[{index}]") && item != format!("input.{index}") {
            return false;
        }
        let Some(items) = body["input"].as_array() else {
            return false;
        };
        let note = |item: &Value| {
            let Some((label, payload)) = item["content"].as_str().and_then(|s| s.split_once('\n'))
            else {
                return false;
            };
            item["role"] == "assistant"
                && matches!(
                    label,
                    "[Helix Working memory]" | "[Helix Working memory continued]"
                )
                && serde_json::from_str::<Value>(payload)
                    .is_ok_and(|data| data["note"].as_str().is_some_and(|note| !note.is_empty()))
        };
        items.iter().rposition(note) == Some(index)
    }

    fn optional_refusal(&self, body: &Value) -> Option<OptionalFeature> {
        if self.rejected_media.is_some() || !self.can_reject_capability() {
            return None;
        }
        let field = self.param.as_deref().unwrap_or_default();
        let detail = self
            .reason
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if self.before_work
            && body.get(CACHE_KEY).is_some()
            && (field == CACHE_KEY
                || field.is_empty()
                    && detail
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .any(|word| word == CACHE_KEY)
                    && (self.unsupported(&detail)
                        || detail.contains("unrecognized")
                        || detail.contains("not permitted")))
        {
            return Some(OptionalFeature::CacheKey);
        }
        if !self.unsupported(&detail) {
            return None;
        }
        if body.get("service_tier").is_some()
            && (field == "service_tier"
                || detail.contains("service_tier")
                || detail.contains("service tier"))
        {
            return Some(OptionalFeature::Speed);
        }
        if body["reasoning"]["summary"] == "auto"
            && (field == "reasoning.summary"
                || (field == "reasoning" && body["reasoning"].as_object()?.len() == 1)
                || detail.contains("reasoning.summary")
                || detail.contains("reasoning summaries"))
        {
            return Some(OptionalFeature::Summary);
        }
        if detail.contains(SOURCES)
            || self
                .indexed_field("include")
                .is_some_and(|i| body["include"][i] == SOURCES)
        {
            return body["include"]
                .as_array()?
                .iter()
                .any(|v| v == SOURCES)
                .then_some(OptionalFeature::Sources);
        }
        if has_tool(body, "web_search")
            && (self.tool_field(body) == Some("web_search")
                || field == "web_search"
                || detail.contains("web_search")
                || detail.contains("web search")
                || (self.code == UNSUPPORTED
                    && field.is_empty()
                    && body["tools"].as_array()?.len() == 1))
        {
            return Some(OptionalFeature::Search);
        }
        None
    }

    fn native_refusal(&self, body: &Value) -> bool {
        if self.rejected_media.is_some() || !self.can_reject_capability() {
            return false;
        }
        if let Some(tool) = self.tool_field(body) {
            return tool == "clock"
                && (self.rejects_native
                    || matches!(
                        self.code.as_str(),
                        UNSUPPORTED
                            | "unsupported_value"
                            | "unsupported_parameter"
                            | "unsupported_tool"
                    ));
        }
        if self.rejects_native && self.optional_refusal(body).is_none() {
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
        param.starts_with("reasoning.experimental.persistent")
            || matches!(param, "reasoning" | "reasoning.experimental" | "clock")
    }

    fn tool_field<'a>(&self, body: &'a Value) -> Option<&'a str> {
        body["tools"][self.indexed_field("tools")?]["type"].as_str()
    }

    fn indexed_field(&self, name: &str) -> Option<usize> {
        field_index(self.param.as_deref()?.strip_prefix(name)?)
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
            _ if self.temporary() && self.status == 429 || self.code == "rate_limit_exceeded" => {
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

/// The rejected input kind ("audio", "video", or "both") for a definite
/// admission refusal before work. Soundtracks are part of a video read.
pub fn rejected_media(error: &anyhow::Error) -> Option<&'static str> {
    error.downcast_ref::<Failure>()?.rejected_media
}

/// A pre-work invalid input error naming the last working note in the exact request.
pub fn rejected_working_note(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Failure>()
        .is_some_and(|e| e.rejected_working_note)
}

/// The request was refused because it does not fit into the model's window.
pub fn too_long(error: &anyhow::Error) -> bool {
    let Some(error) = error.downcast_ref::<Failure>() else {
        return false;
    };
    let detail = error.reason.as_deref().unwrap_or_default();
    let detail = detail.to_ascii_lowercase();
    error.code == "context_length_exceeded"
        || matches!(error.status, 200 | 400 | 413 | 422)
            && !error.quota()
            && !error.temporary()
            && ["context window", "context length"]
                .iter()
                .any(|name| detail.contains(name))
            && ["exceed", "too long", "too large", "maximum"]
                .iter()
                .any(|name| detail.contains(name))
}

/// How far a request got before a failure that can pass on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    /// ChatGPT was not reached or refused before doing any work.
    BeforeWork,
    /// The response stopped partway and may have used plan limits.
    Midway,
}

/// None means that repeating the request cannot help, for example after a
/// rejected request, a sign-out or a reached plan limit.
pub fn interruption(error: &anyhow::Error) -> Option<Interruption> {
    if let Some(error) = error.downcast_ref::<NetworkError>() {
        return Some(if error.sent {
            Interruption::Midway
        } else {
            Interruption::BeforeWork
        });
    }
    if let Some(error) = error.downcast_ref::<OAuthError>() {
        return error.temporary().then_some(Interruption::BeforeWork);
    }
    let error = error.downcast_ref::<Failure>()?;
    let busy = error.temporary()
        || !error.quota()
            && matches!(
                error.code.as_str(),
                "server_error" | "rate_limit_exceeded" | "temporarily_unavailable"
            );
    busy.then_some(if error.before_work {
        Interruption::BeforeWork
    } else {
        Interruption::Midway
    })
}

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
    attempts: &Attempts,
    offset: usize,
) -> Result<Terminal> {
    limits.headers(response.headers(), Some(model));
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
    // eventsource-stream 0.2.3 slices a three-byte BOM at byte one. Strip
    // leading markers across HTTP chunks without copying normal event data.
    const BOM: &[u8] = b"\xef\xbb\xbf";
    let mut prefix = Some(0);
    // A chunk may carry only part of an event. Time the first bytes before
    // SSE decoding, without taking the usage lock for subsequent chunks.
    let mut first = true;
    let mut stream = response
        .bytes_stream()
        .inspect(|chunk| {
            if first && chunk.as_ref().is_ok_and(|bytes| !bytes.is_empty()) {
                first = false;
                attempts.first_byte();
            }
        })
        .map(move |chunk| {
            chunk.map(|bytes| {
                let Some(mut matched) = prefix else {
                    return bytes;
                };
                for (at, &byte) in bytes.iter().enumerate() {
                    if byte != BOM[matched] {
                        prefix = None;
                        return if matched == 0 {
                            bytes.slice(at..)
                        } else {
                            [&BOM[..matched], &bytes[at..]].concat().into()
                        };
                    }
                    matched = (matched + 1) % BOM.len();
                }
                prefix = Some(matched);
                bytes.slice(..0)
            })
        })
        .eventsource();
    let mut completed = Completed::default();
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
        let mut event: Value =
            serde_json::from_str(&data).map_err(|_| anyhow!("Malformed ChatGPT stream event."))?;
        limits.event(&event, model);
        if let Some(terminal) = completed.consume(&mut event, status, id.as_deref(), credentials)? {
            return Ok(terminal);
        }
        forward(events, event, offset).await?;
    }
    Err(NetworkError {
        message: "ChatGPT stream interrupted before response.completed.".into(),
        sent: true,
    }
    .into())
}

async fn forward(events: &Sender<Value>, mut event: Value, offset: usize) -> Result<()> {
    if let Some(index) = event["output_index"].as_u64() {
        event["output_index"] = json!(
            index
                .checked_add(offset as u64)
                .context("Invalid output index.")?
        );
    }
    send(events, event).await
}

#[derive(Default)]
struct Completed(std::collections::BTreeMap<u64, Value>);

impl Completed {
    fn consume(
        &mut self,
        event: &mut Value,
        status: u16,
        id: Option<&str>,
        credentials: &Credentials,
    ) -> Result<Option<Terminal>> {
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
                // SIWC can finish with an empty output array. Only trust
                // completed items, and never dispatch a partially received call.
                if output(&event["response"]).is_empty() && !self.0.is_empty() {
                    ensure!(
                        self.0.keys().copied().eq(0..self.0.len() as u64),
                        "ChatGPT omitted a response item."
                    );
                    event["response"]["output"] =
                        Value::Array(std::mem::take(&mut self.0).into_values().collect());
                }
                None
            }
            "response.failed" => Some(Failure::parse(
                &event["response"],
                status,
                id.map(str::to_owned),
                "response.failed",
                credentials,
            )),
            "response.incomplete" => Some(Failure::parse(
                &event["response"]["incomplete_details"],
                status,
                id.map(str::to_owned),
                "response.incomplete",
                credentials,
            )),
            "error" => Some(Failure::parse(
                event,
                status,
                id.map(str::to_owned),
                "error",
                credentials,
            )),
            _ => {
                if kind == "response.output_item.done" {
                    let index = event["output_index"]
                        .as_u64()
                        .context("Missing response item index.")?;
                    ensure!(
                        event["item"]["type"].is_string()
                            && self.0.insert(index, event["item"].clone()).is_none(),
                        "Invalid or duplicate ChatGPT response item."
                    );
                }
                return Ok(None);
            }
        };
        let usage = event["response"]["usage"].clone();
        Ok(Some(Terminal {
            event: event.take(),
            failure,
            usage,
        }))
    }
}

#[derive(PartialEq)]
pub(super) enum Catalog {
    IfStale,
    Refresh,
    CheckAgain,
    LimitsOnly,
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
                .map_err(|cause| {
                    // Keep the cause, so that a renewal which failed for a
                    // passing reason still counts as an interruption.
                    let message = format!("{error} {cause}");
                    cause.context(message)
                });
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
    /// Returns whether this catalog response supplied a usable plan reading.
    pub(super) async fn catalog(&self, account: &Account, refresh: Catalog) -> Result<bool> {
        let mut last = account.session.catalog.lock().await;
        self.current(account)?;
        if refresh == Catalog::IfStale
            && last.is_some_and(|time| time.elapsed() < Duration::from_secs(900))
        {
            return Ok(false);
        }
        if refresh != Catalog::LimitsOnly {
            *last = None;
        }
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
            let mut reported = account.session.limits.headers(response.headers(), None);
            if !response.status().is_success() {
                let (error, _) = admission(response, &credentials).await;
                if let Some(next) = retries.retry(self, account, &error, credentials).await? {
                    credentials = next;
                    continue;
                }
                if error.code == EXCEEDED {
                    self.0
                        .state
                        .update(account, |a| a.pause_usage(error.reset))
                        .await?;
                }
                return Err(error.into());
            }
            let body = decode(response).await?;
            let mut visible = models(&body)?;
            self.current(account)?;
            reported |= account.session.limits.metadata(&body, None);
            // Checking usage must neither lift a pause nor change the user's
            // models, capability checks or the age of the saved catalog.
            if refresh == Catalog::LimitsOnly {
                return Ok(reported);
            }
            self.0
                .state
                .update(account, |a| {
                    if a.display_name.is_none() {
                        a.display_name = credentials.saved_display_name(a);
                    }
                    for model in &mut visible {
                        let Some(previous) = a.models.iter().find(|m| m.slug == model.slug) else {
                            continue;
                        };
                        model.capabilities = previous.capabilities.clone();
                        model.persistent_reason = previous.persistent_reason.clone();
                        if refresh == Catalog::IfStale {
                            for tier in &mut model.speed_tiers {
                                tier.refused = previous
                                    .speed_tiers
                                    .iter()
                                    .any(|t| t.id == tier.id && t.refused);
                            }
                            continue;
                        }
                        if refresh == Catalog::CheckAgain {
                            for feature in [
                                &mut model.capabilities.websocket,
                                &mut model.capabilities.steering,
                            ] {
                                if matches!(feature, Availability::Unavailable) {
                                    *feature = Availability::NotTested;
                                }
                            }
                        }
                        // A catalog refresh allows a fresh attempt. Only an
                        // actual response can verify support for these features.
                        if matches!(model.capabilities.persistent, Availability::Unavailable) {
                            model.capabilities.persistent = Availability::NotTested;
                            model.persistent_reason = None;
                        }
                        if matches!(
                            model.capabilities.prompt_cache_key,
                            Availability::Unavailable
                        ) {
                            model.capabilities.prompt_cache_key = Availability::NotTested;
                        }
                        if matches!(model.capabilities.web_search, Availability::Unavailable) {
                            model.capabilities.web_search = Availability::NotTested;
                        }
                        if matches!(model.capabilities.search_sources, Availability::Unavailable) {
                            model.capabilities.search_sources = Availability::NotTested;
                        }
                        if matches!(
                            model.capabilities.reasoning_summary,
                            Availability::Unavailable
                        ) {
                            model.capabilities.reasoning_summary = Availability::NotTested;
                        }
                    }
                    a.models = visible;
                    if refresh == Catalog::CheckAgain {
                        a.resume_usage();
                    }
                    if a.model().is_none() {
                        a.notice = Some(NO_ASTRA.into());
                    } else if !a.usage_limited {
                        a.notice = None;
                    }
                })
                .await?;
            *last = Some(Instant::now());
            return Ok(reported);
        }
    }

    pub(super) async fn stream(
        &self,
        account: &Account,
        request: Value,
        events: Sender<Value>,
        cancel: CancellationToken,
        attempts: Attempts,
        steering: Option<ws::Steering>,
    ) -> Result<Value> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("ChatGPT request cancelled."),
            _ = account.session.end.cancelled() => bail!("ChatGPT session ended."),
            result = self.infer(account,request,&events,&attempts,steering) => result,
        }
    }

    async fn infer(
        &self,
        account: &Account,
        request: Value,
        events: &Sender<Value>,
        attempts: &Attempts,
        steering: Option<ws::Steering>,
    ) -> Result<Value> {
        self.current(account)?.check_inference()?;
        self.catalog(account, Catalog::IfStale).await?;
        let current = self.current(account)?;
        let selected = match request.get("model") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str().context("Invalid ChatGPT model.")?),
        };
        let model = current.resolve_model(selected)?;
        let slug = model.slug.as_str();
        let mut body = prepare(request, model)?;
        if matches!(
            model.capabilities.prompt_cache_key,
            Availability::Unavailable
        ) {
            OptionalFeature::CacheKey.omit(&mut body);
        }
        if matches!(
            model.capabilities.reasoning_summary,
            Availability::Unavailable
        ) {
            OptionalFeature::Summary.omit(&mut body);
        }
        if matches!(model.capabilities.web_search, Availability::Unavailable) {
            OptionalFeature::Search.omit(&mut body);
        }
        if matches!(model.capabilities.search_sources, Availability::Unavailable) {
            OptionalFeature::Sources.omit(&mut body);
        }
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
        let http = &self.0.http;
        let mut credentials = self.credentials(account).await?;
        let mut replay = ws::Replay::default();
        let mut first = if let Some(mut steering) =
            steering.filter(|_| !persistent && slug.starts_with("gpt-6"))
        {
            ws::Turn {
                provider: self,
                account,
                model,
                events,
                attempts,
                credentials: &credentials,
            }
            .request(&mut body, &mut steering, &mut replay)
            .await?
        } else {
            None
        };
        let mut retries = AdmissionRetries::default();
        loop {
            let mut terminal = if let Some(reply) = first.take() {
                reply
            } else {
                let request = http
                    .client
                    .post(format!("{}/responses", http.resource))
                    .bearer_auth(&credentials.access_token)
                    .json(&body)
                    .header("Accept", "text/event-stream")
                    // Avoid waiting for an intermediary to flush compressed deltas.
                    .header("Accept-Encoding", "identity");
                // A refresh or backoff can cross the native cutoff.
                ensure!(
                    prior.is_none_or(|end| end > Utc::now()),
                    "The native Persistent deadline has expired. Start a new run."
                );
                self.0
                    .state
                    .start_attempt(account, slug, &body["reasoning"])
                    .await?;
                self.current(account)?.check_inference()?;
                ensure!(
                    prior.is_none_or(|end| end > Utc::now()),
                    "The native Persistent deadline has expired. Start a new run."
                );
                attempts.begin();
                let response = request
                    .send()
                    .await
                    .map_err(|e| network_error("ChatGPT could not start a response.", e))?;
                // Only admission failures may retry. Release replay data before
                // waiting for a potentially long stream, retaining mode metadata.
                if response.status().is_success() {
                    body["input"] = Value::Null;
                    body["instructions"] = Value::Null;
                }
                consume(
                    response,
                    events,
                    &account.session.limits,
                    &credentials,
                    slug,
                    attempts,
                    replay.output.len(),
                )
                .await?
            };
            replay.finish(&mut terminal)?;
            let response = &terminal.event["response"];
            attempts.settle(&terminal.usage);
            if let Some(error) = &mut terminal.failure {
                error.rejected_media = error.media_refusal(&body);
                error.rejected_working_note = error.note_refusal(&body);
            }
            let mode_error = check_mode(&body, &terminal, prior);
            let rejected = terminal
                .failure
                .as_ref()
                .and_then(|error| error.optional_refusal(&body));
            self.0
                .state
                .update(account, |a| {
                    a.usage.settle(&terminal.usage);
                    if !a.connected {
                        return;
                    }
                    if let Some(error) = &terminal.failure
                        && error.code == EXCEEDED
                    {
                        a.pause_usage(error.reset);
                        return;
                    }
                    let Some(model) = a.models.iter_mut().find(|m| m.slug == slug) else {
                        return;
                    };
                    if let Some(error) = mode_error {
                        if let ModeError::Unavailable(reason) = error {
                            model.capabilities.persistent = Availability::Unavailable;
                            model.persistent_reason = Some(reason.into());
                        }
                    } else if terminal.failure.is_some() {
                        match rejected {
                            Some(OptionalFeature::Search) => {
                                model.capabilities.web_search = Availability::Unavailable
                            }
                            Some(OptionalFeature::Summary) => {
                                model.capabilities.reasoning_summary = Availability::Unavailable
                            }
                            Some(OptionalFeature::Sources) => {
                                model.capabilities.search_sources = Availability::Unavailable
                            }
                            Some(OptionalFeature::CacheKey) => {
                                model.capabilities.prompt_cache_key = Availability::Unavailable
                            }
                            Some(OptionalFeature::Speed) => {
                                for tier in &mut model.speed_tiers {
                                    tier.refused |= body["service_tier"] == tier.id.as_str();
                                }
                            }
                            None => {}
                        }
                    } else {
                        if persistent {
                            model.capabilities.persistent = Availability::Verified;
                            model.persistent_reason = None;
                        }
                        if body.get(CACHE_KEY).is_some()
                            && !matches!(
                                model.capabilities.prompt_cache_key,
                                Availability::Unavailable
                            )
                        {
                            model.capabilities.prompt_cache_key = Availability::Verified;
                        }
                        if has_text(response) {
                            model.capabilities.chat = Availability::Verified;
                        }
                        if has_tool(&body, "web_search") && cited_search(response) {
                            model.capabilities.web_search = Availability::Verified;
                        }
                        if output(response).iter().any(|item| {
                            item["type"] == "web_search_call"
                                && item["action"]["sources"].is_array()
                        }) {
                            model.capabilities.search_sources = Availability::Verified;
                        }
                        if output(response).iter().any(|item| {
                            item["type"] == "reasoning"
                                && item["summary"].as_array().is_some_and(|a| {
                                    a.iter().any(|part| {
                                        part["type"] == "summary_text" && part["text"].is_string()
                                    })
                                })
                        }) {
                            model.capabilities.reasoning_summary = Availability::Verified;
                        }
                    }
                })
                .await?;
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
                } else if error.before_work
                    && rejected.is_some_and(|feature| feature.omit(&mut body))
                {
                    continue;
                } else if let Some(next) = retries.retry(self, account, &error, credentials).await?
                {
                    credentials = next;
                    continue;
                }
                return Err(error.into());
            }
            // The caller receives the completed output here, once. The event
            // channel carries the incremental items and terminal failures.
            return Ok(terminal.event["response"].take());
        }
    }
}

#[cfg(test)]
mod tests;
