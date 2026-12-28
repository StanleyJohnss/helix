//! Coordinate model selection, transport and accounting for a ChatGPT turn.
use crate::{
    Attempts, Provider,
    net::network_error,
    state::{Account, Availability},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

mod catalog;
mod events;
mod failure;
mod request;
pub(crate) mod ws;

pub(crate) use catalog::Catalog;
use events::{Terminal, consume, send};
use failure::AdmissionRetries;
pub use failure::{Interruption, interruption, rejected_media, rejected_working_note, too_long};
#[cfg(feature = "fixture")]
pub use request::wire;
use request::{OptionalFeature, has_tool, prepare};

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

impl Provider {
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
        let steering = steering.filter(|_| !persistent && slug.starts_with("gpt-6"));
        let fallback = steering.is_some();
        let mut first = if let Some(mut steering) = steering {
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
        let mut http_reason = fallback.then_some(replay.http_reason.unwrap_or("ws_unavailable"));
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
                attempts.route(
                    if fallback { "http_fallback" } else { "http" },
                    http_reason,
                    None,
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
                            Some(OptionalFeature::ImageCompression) => {
                                model.capabilities.image_compression = Availability::Unavailable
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
                        if body["image"]["context_compression"].is_string()
                            && !matches!(
                                model.capabilities.image_compression,
                                Availability::Unavailable
                            )
                        {
                            model.capabilities.image_compression = Availability::Verified;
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
                    if matches!(rejected, Some(OptionalFeature::ImageCompression)) {
                        http_reason = Some("image_hint_retry");
                    }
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
