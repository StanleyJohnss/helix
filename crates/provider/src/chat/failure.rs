//! Classify provider failures and limit retries to refusals before work begins.
use super::{
    CACHE_KEY, EXCEEDED, SOURCES, UNSUPPORTED, output,
    request::{OptionalFeature, has_tool},
};
use crate::{
    Provider,
    limits::reset_time,
    net::{NetworkError, backoff, body_bytes, diagnostic, identifier},
    oauth::OAuthError,
    state::{Account, Credentials, LIMIT},
};
use anyhow::Result;
use chrono::Utc;
use reqwest::Response;
use serde_json::Value;

/// Preserve provider explanations for chat and search while keeping OAuth
/// credentials and request URLs out of the displayed error.
#[derive(Debug)]
pub(super) struct Failure {
    pub(super) code: String,
    param: Option<String>,
    status: u16,
    shape: &'static str,
    rejects_native: bool,
    pub(super) rejected_media: Option<&'static str>,
    pub(super) rejected_working_note: bool,
    request_id: Option<String>,
    reason: Option<String>,
    pub(super) reset: Option<i64>,
    pub(super) before_work: bool,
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
    pub(super) fn parse(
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
    pub(super) fn media_refusal(&self, body: &Value) -> Option<&'static str> {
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
        fn kind(audio: bool, video: bool) -> Option<&'static str> {
            match (audio, video) {
                (true, true) => Some("both"),
                (true, false) => Some("audio"),
                (false, true) => Some("video"),
                _ => None,
            }
        }
        fn modality(value: &str) -> Option<&'static str> {
            let words = || value.split(|c: char| !c.is_ascii_alphanumeric());
            kind(words().any(|w| w == "audio"), words().any(|w| w == "video"))
        }
        if let Some(kind) = modality(field).or_else(|| modality(&self.code)) {
            return Some(kind);
        }
        if !matches!(field, "" | "input" | "tools") && self.indexed_field("input").is_none() {
            return None;
        }
        let detail = self.reason.as_deref()?.to_ascii_lowercase();
        // Some plan refusals enumerate the accepted inputs instead of naming
        // the rejected ones. Only withdraw recordings actually in this request.
        if self.code == UNSUPPORTED
            && field == "input"
            && detail.starts_with("user subscription sharing supports text, image, and file input.")
        {
            let mut audio = false;
            let mut video = false;
            for part in body["input"]
                .as_array()?
                .iter()
                .filter(|item| item["role"] == "user")
                .filter_map(|item| item["content"].as_array())
                .flatten()
            {
                audio |= part["type"] == "input_audio";
                video |= part["type"] == "input_video_reference";
            }
            return kind(audio, video);
        }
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
    pub(super) fn note_refusal(&self, body: &Value) -> bool {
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

    pub(super) fn optional_refusal(&self, body: &Value) -> Option<OptionalFeature> {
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
        // Only the cache hint lives at the top level. A refusal of a
        // screenshot in input[].content[] does not identify this option.
        if self.before_work
            && matches!(self.status, 400 | 422)
            && body["image"]["context_compression"].is_string()
            && (matches!(field, "image" | "image.context_compression")
                || field.is_empty()
                    && matches!(
                        detail.trim_end_matches('.'),
                        "unsupported parameter: image"
                            | "unsupported parameter: image.context_compression"
                    ))
        {
            return Some(OptionalFeature::ImageCompression);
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

    pub(super) fn native_refusal(&self, body: &Value) -> bool {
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
            "invalid_prompt" => {
                "ChatGPT rejected the prompt. Review the request before sending again."
            }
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

pub(super) fn request_id(response: &Response) -> Option<String> {
    identifier(
        response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok()),
    )
    .map(String::from)
}

pub(super) async fn admission(response: Response, credentials: &Credentials) -> (Failure, Value) {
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

#[derive(Default)]
pub(super) struct AdmissionRetries {
    transient: u32,
    renewed: bool,
}

impl AdmissionRetries {
    /// Only an HTTP refusal before streaming can be retried. Keep the
    /// renewable-session recovery separate from the temporary refusal budget.
    pub(super) async fn retry(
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
