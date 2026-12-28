//! Prepare the outgoing request and withdraw optional fields on a definite refusal.
#[cfg(feature = "fixture")]
use super::catalog::models;
use super::{CACHE_KEY, MISSING_INPUT, SOURCES};
use crate::state::Model;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub(super) fn prepare(mut body: Value, model: &Model) -> Result<Value> {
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
    let instructions = format!(
        "You are OpenAI {name} (model ID {slug}), running in Helix, an independent macOS app connected through the user's ChatGPT plan.\n\n{role}"
    );
    // Astra charges top-level instructions on every continuation. Fold the
    // adapter identity into the existing developer item without shifting
    // the service's durable item count or its attachment indices.
    if slug == "gpt-6.3-astra"
        && !persistent
        && body.get("instructions").is_none()
        && let Some(first) = input.first()
        && first["role"] == "developer"
        && let Some(text) = first["content"].as_str()
    {
        body["input"][0]["content"] = Value::String(format!("{instructions}\n\n{text}"));
    } else {
        body["instructions"] = Value::String(instructions);
    }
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
        .map_err(|_| anyhow::anyhow!("Expected one catalog model."))?;
    // Same serializer as RequestBuilder::json.
    Ok(serde_json::to_vec(&prepare(request, &model)?)?)
}

pub(super) fn has_tool(body: &Value, name: &str) -> bool {
    body["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["type"] == name))
}

#[derive(Clone, Copy)]
pub(super) enum OptionalFeature {
    Summary,
    Search,
    Sources,
    Speed,
    CacheKey,
    ImageCompression,
}

impl OptionalFeature {
    // A dedicated research request would be useless without search. Only a
    // regular agent turn has a local tool namespace it can continue with.
    pub(super) fn omit(self, body: &mut Value) -> bool {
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
            Self::ImageCompression => {
                let Some(image) = fields.get_mut("image").and_then(Value::as_object_mut) else {
                    return false;
                };
                if image.remove("context_compression").is_none() {
                    return false;
                }
                if image.is_empty() {
                    fields.remove("image");
                }
            }
        }
        true
    }
}
