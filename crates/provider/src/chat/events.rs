//! Decode event streams and assemble terminal replies for HTTP and WebSocket turns.
use super::{
    failure::{Failure, admission, request_id},
    output,
};
use crate::{
    Attempts,
    limits::PlanLimits,
    net::{NetworkError, network_error},
    state::Credentials,
};
use anyhow::{Context, Result, anyhow, ensure};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Response;
use serde_json::{Value, json};
use tokio::sync::mpsc::Sender;

pub(super) struct Terminal {
    pub(super) event: Value,
    pub(super) failure: Option<Failure>,
    pub(super) usage: Value,
}

pub(super) async fn send(events: &Sender<Value>, event: Value) -> Result<()> {
    events
        .send(event)
        .await
        .map_err(|_| anyhow!("ChatGPT event consumer closed."))
}

pub(super) async fn consume(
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

pub(super) async fn forward(events: &Sender<Value>, mut event: Value, offset: usize) -> Result<()> {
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
pub(super) struct Completed(pub(super) std::collections::BTreeMap<u64, Value>);

impl Completed {
    pub(super) fn consume(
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
