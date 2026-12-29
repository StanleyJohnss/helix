//! Assemble one app-server turn from its authoritative item completions.

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub struct Reply {
    pub text: String,
    pub images: Vec<Vec<u8>>,
    pub items: Vec<String>,
    pub total: Value,
    pub first: Value,
    pub usage: Value,
}

pub struct Turn {
    thread: String,
    turn: String,
    prior: Option<Value>,
    total: Value,
    first: Option<Value>,
    text: Vec<String>,
    images: Vec<Vec<u8>>,
    items: Vec<String>,
    status: Option<String>,
}

impl Turn {
    /// Only a new thread has a known zero baseline. Pass `Some(json!({}))` when the
    /// previous turn's totals are unknown rather than charging for its history.
    pub fn new(thread: &str, turn: &str, prior: Option<Value>) -> Self {
        Self {
            thread: thread.into(),
            turn: turn.into(),
            prior,
            total: json!({}),
            first: None,
            text: Vec::new(),
            images: Vec::new(),
            items: Vec::new(),
            status: None,
        }
    }

    pub fn event(&mut self, method: &str, params: &Value) -> Result<bool> {
        if self.status.is_some() {
            return Ok(true);
        }
        let id = if method == "turn/completed" {
            &params["turn"]["id"]
        } else {
            &params["turnId"]
        };
        // Resume can replay a usage update for the previous turn.
        if params["threadId"] != self.thread || id != &self.turn {
            return Ok(false);
        }
        match method {
            "thread/tokenUsage/updated" => {
                // A tool call can produce multiple snapshots. `last` covers
                // only one request, and summing snapshots counts it twice.
                self.total = params["tokenUsage"]["total"].clone();
                self.first
                    .get_or_insert_with(|| params["tokenUsage"]["last"].clone());
            }
            "item/completed" => {
                let item = &params["item"];
                let kind = item["type"]
                    .as_str()
                    .context("Missing app-server item type.")?;
                match kind {
                    "agentMessage" => self.text.push(
                        item["text"]
                            .as_str()
                            .context("Missing app-server message text.")?
                            .into(),
                    ),
                    "imageGeneration" if item["status"] == "completed" => {
                        self.images.push(generated_png(item)?);
                    }
                    _ => {}
                }
                self.items.push(kind.into());
            }
            "model/rerouted" => bail!("The app-server switched away from the requested model."),
            "turn/completed" => {
                let status = params["turn"]["status"]
                    .as_str()
                    .context("Missing app-server turn status.")?;
                self.status = Some(status.into());
            }
            _ => {}
        }
        Ok(self.status.is_some())
    }

    pub fn finish(self) -> Result<Reply> {
        match self.status.as_deref() {
            Some("completed") => {}
            Some("interrupted") => bail!("The app-server turn was interrupted."),
            Some(_) => bail!("The app-server turn failed."),
            None => bail!("The app-server stream ended before turn completion."),
        }
        let mut usage = json!({});
        for field in [
            "inputTokens",
            "cachedInputTokens",
            "outputTokens",
            "cacheWriteInputTokens",
        ] {
            let start = match &self.prior {
                Some(prior) => prior[field].as_u64(),
                None => Some(0),
            };
            if let Some(start) = start
                && let Some(end) = self.total[field].as_u64()
                && let Some(delta) = end.checked_sub(start)
            {
                usage[field] = delta.into();
            }
        }
        Ok(Reply {
            text: self.text.join("\n"),
            images: self.images,
            items: self.items,
            total: self.total,
            first: self.first.unwrap_or_default(),
            usage,
        })
    }
}

fn generated_png(item: &Value) -> Result<Vec<u8>> {
    let result = item["result"]
        .as_str()
        .context("No inline generated image returned.")?;
    let bytes = STANDARD
        .decode(result)
        .ok()
        .context("Invalid generated image encoding.")?;
    ensure!(png_container(&bytes), "Expected a complete generated PNG.");
    Ok(bytes)
}

// Check framing, not pixel decoding: require a header, nonempty image data
// and a terminal IEND chunk. A PNG signature alone survives truncation.
fn png_container(bytes: &[u8]) -> bool {
    let Some(header) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") else {
        return false;
    };
    if header.len() < 17 || header[..4] == [0; 4] || header[4..8] == [0; 4] {
        return false;
    }
    let mut chunks = &header[17..]; // 13 bytes of IHDR plus CRC
    let mut data = false;
    while chunks.len() >= 12 {
        let len = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        match &chunks[4..8] {
            b"IDAT" => data |= len != 0,
            b"IEND" => return data && len == 0 && chunks.len() == 12,
            _ => {}
        }
        let Some(rest) = chunks[12..].get(len..) else {
            return false;
        };
        chunks = rest;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

    fn image(thread: &str) -> Value {
        json!({
            "threadId":thread, "turnId":"b",
            "item":{"type":"imageGeneration", "status":"completed", "result":PNG}
        })
    }

    fn complete(mut turn: Turn) -> Result<Reply> {
        assert!(turn.event(
            "turn/completed",
            &json!({
                "threadId":"t", "turn":{"id":"b", "status":"completed"}
            })
        )?);
        turn.finish()
    }

    #[test]
    fn resume_counts_the_whole_tool_turn_once() -> Result<()> {
        let prior = json!({"inputTokens":100, "cachedInputTokens":60, "outputTokens":9});
        let mut turn = Turn::new("t", "b", Some(prior.clone()));
        let total = json!({
            "inputTokens":400, "cachedInputTokens":250,
            "outputTokens":28, "cacheWriteInputTokens":20
        });
        for (id, snapshot) in [
            ("b", json!({"inputTokens":240})),
            ("b", total.clone()),
            ("a", prior),
        ] {
            let update = json!({
                "threadId":"t", "turnId":id,
                "tokenUsage":{"total":snapshot, "last":{"inputTokens":160}}
            });
            assert!(!turn.event("thread/tokenUsage/updated", &update)?);
        }
        let reply = complete(turn)?;
        assert_eq!(reply.total, total);
        // No previous cache-write reading: the thread's total isn't this turn's count.
        assert_eq!(
            reply.usage,
            json!({"inputTokens":300, "cachedInputTokens":190, "outputTokens":19})
        );
        Ok(())
    }

    #[test]
    fn text_alone_does_not_prove_generation() -> Result<()> {
        let mut turn = Turn::new("t", "b", None);
        turn.event("item/completed", &image("other"))?;
        turn.event(
            "item/completed",
            &json!({
                "threadId":"t", "turnId":"b", "item":{"type":"agentMessage", "text":"Done."}
            }),
        )?;
        let reply = complete(turn)?;
        assert_eq!(reply.text, "Done.");
        assert_eq!(reply.items, ["agentMessage"]);
        assert!(reply.images.is_empty());
        assert_eq!(reply.usage, json!({}));
        Ok(())
    }

    #[test]
    fn a_stale_completion_cannot_publish_an_interrupted_turn() -> Result<()> {
        let mut turn = Turn::new("t", "b", None);
        turn.event("item/completed", &image("t"))?;
        let stale = json!({"threadId":"t", "turn":{"id":"a", "status":"completed"}});
        assert!(!turn.event("turn/completed", &stale)?);
        let stop = json!({"threadId":"t", "turn":{"id":"b", "status":"interrupted"}});
        assert!(turn.event("turn/completed", &stop)?);
        assert!(turn.finish().is_err());
        Ok(())
    }

    #[test]
    fn only_a_complete_inline_png_is_delivered() -> Result<()> {
        let mut turn = Turn::new("t", "b", None);
        let event = image("t");
        turn.event("item/started", &event)?;
        turn.event("item/completed", &event)?;
        let png = STANDARD.decode(PNG)?;
        let truncated = STANDARD.encode(&png[..png.len() - 12]);
        assert_eq!(complete(turn)?.images, [png]);
        assert!(generated_png(&json!({"result":truncated})).is_err());
        Ok(())
    }
}
