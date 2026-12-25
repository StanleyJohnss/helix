//! Only selected Gmail fields, inert text and explicitly requested bytes leave
//! this module. A MIME filename is never used as a filesystem path.
use crate::{
    api::{Api, link, number},
    id, required,
};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use mail_parser::html_to_text;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{Mutex, OnceCell};

pub(crate) const MAX_ATTACHMENT: usize = 16 * 1024 * 1024;

pub(crate) struct Attachment {
    pub filename: String,
    pub mime: String,
    pub data: Vec<u8>,
}

struct CachedFile {
    message: String,
    attachment: String,
    file: Arc<OnceCell<Attachment>>,
}

/// Retain up to four recently paged attachments per connected session.
/// A new login gets a new cache, even when Gmail reuses an attachment ID.
#[derive(Default)]
pub(crate) struct AttachmentCache(Mutex<VecDeque<CachedFile>>);

impl AttachmentCache {
    async fn entry(&self, message: &str, attachment: &str) -> Arc<OnceCell<Attachment>> {
        let mut cache = self.0.lock().await;
        let entry = cache
            .iter()
            .position(|item| item.message == message && item.attachment == attachment)
            .and_then(|index| cache.remove(index))
            .unwrap_or_else(|| CachedFile {
                message: message.to_owned(),
                attachment: attachment.to_owned(),
                file: Arc::default(),
            });
        let file = entry.file.clone();
        cache.push_front(entry);
        cache.truncate(4);
        file
    }
}

pub(crate) fn filename(value: &str) -> String {
    let mut name = String::new();
    for ch in value.trim().trim_start_matches('.').chars() {
        if name.len() + ch.len_utf8() > 160 {
            break;
        }
        if ch.is_alphanumeric() || " _.-()".contains(ch) {
            name.push(ch);
        } else {
            name.push('_');
        }
    }
    if name.is_empty() {
        "attachment.bin".into()
    } else {
        name
    }
}

pub(crate) fn mime_type(raw: &str) -> String {
    let valid = |value: &str| {
        !value.is_empty()
            && value.len() <= 127
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    if let Some((major, sub)) = raw.split_once('/')
        && valid(major)
        && valid(sub)
        && !major.eq_ignore_ascii_case("multipart")
    {
        raw.to_ascii_lowercase()
    } else {
        "application/octet-stream".into()
    }
}

pub(crate) fn decode(data: &str, cap: usize) -> Result<Vec<u8>> {
    ensure!(
        data.len() <= cap.div_ceil(3) * 4,
        "Gmail content exceeds the size limit."
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .map_err(|_| anyhow!("Invalid Gmail data."))?;
    ensure!(bytes.len() <= cap, "Gmail content exceeds the size limit.");
    Ok(bytes)
}

pub(crate) fn header<'a>(payload: &'a Value, name: &str) -> Option<&'a str> {
    payload["headers"].as_array()?.iter().find(|v| {
        v["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    })?["value"]
        .as_str()
}

/// A message never changes, so its part numbers are lasting names. Gmail may
/// issue another attachmentId each time the same message is fetched.
fn attachment_id(part: &Value) -> String {
    // A message that is itself one file has an empty number.
    match part["partId"].as_str() {
        Some(number) => format!("part:{number}"),
        None => part["body"]["attachmentId"]
            .as_str()
            .unwrap_or("part:")
            .to_owned(),
    }
}

/// Chats may still hold a name from Gmail or from an earlier version.
fn has_name(part: &Value, requested: &str) -> bool {
    attachment_id(part) == requested
        || part["body"]["attachmentId"] == requested
        || requested.strip_prefix("inline:") == Some(part["partId"].as_str().unwrap_or_default())
}

fn is_file(part: &Value) -> bool {
    !part["filename"].as_str().unwrap_or_default().is_empty()
        || part["body"]["attachmentId"].is_string()
        || header(part, "Content-Disposition")
            .is_some_and(|h| h.to_ascii_lowercase().starts_with("attachment"))
        || !matches!(part["mimeType"].as_str(), Some("text/plain" | "text/html"))
}

fn leaf_parts(payload: &Value) -> Vec<&Value> {
    let mut queue = vec![payload];
    let mut leaves = vec![];
    while let Some(part) = queue.pop() {
        if let Some(parts) = part["parts"].as_array()
            && !parts.is_empty()
        {
            queue.extend(parts.iter().rev());
        } else {
            leaves.push(part);
        }
    }
    leaves
}

/// The readable text of a part. Only the children of multipart/alternative
/// say the same thing twice. Everywhere else, each text belongs to the message.
fn body_text(part: &Value) -> Result<String> {
    if let Some(parts) = part["parts"].as_array().filter(|parts| !parts.is_empty()) {
        let mut texts = vec![];
        for child in parts {
            let text = body_text(child)?;
            if text.trim().is_empty() {
                continue;
            }
            texts.push((child["mimeType"] == "text/plain", text));
        }
        if part["mimeType"] == "multipart/alternative" {
            // Later versions are richer. Plain text needs no conversion.
            let plain = texts.iter().position(|(plain, _)| *plain);
            let chosen = plain.or(texts.len().checked_sub(1));
            return Ok(chosen.map_or_else(String::new, |i| texts.swap_remove(i).1));
        }
        let texts: Vec<_> = texts.into_iter().map(|(_, text)| text).collect();
        return Ok(texts.join("\n"));
    }
    let Some(encoded) = part["body"]["data"].as_str().filter(|_| !is_file(part)) else {
        return Ok(String::new());
    };
    let decoded = decode(encoded, MAX_ATTACHMENT)?;
    let text = String::from_utf8_lossy(&decoded);
    Ok(if part["mimeType"] == "text/html" {
        html_to_text(&text)
    } else {
        text.into_owned()
    })
}

pub(crate) fn summary(account: &str, message: &Value, args: &Value) -> Result<Value> {
    let thread = id(required(message, "threadId")?)?;
    let payload = &message["payload"];
    let mut result = json!({
        "id": id(required(message, "id")?)?, "thread_id": thread, "url": link(account, thread)?,
        "date": header(payload, "Date"), "internal_date": message["internalDate"],
        "from": header(payload, "From"), "reply_to": header(payload, "Reply-To"),
        "to": header(payload, "To"), "cc":header(payload,"Cc"), "bcc":header(payload,"Bcc"),
        "subject": header(payload, "Subject"), "message_id": header(payload,"Message-ID"),
        "labels": message["labelIds"],
    });
    if args["headers_only"] == true {
        return Ok(result);
    }
    result["snippet"] = message["snippet"].clone();
    let mut attachments = vec![];
    for part in leaf_parts(payload) {
        if is_file(part) {
            attachments.push(json!({
                "attachment_id": attachment_id(part),
                "filename": filename(part["filename"].as_str().unwrap_or_default()),
                "mime": mime_type(part["mimeType"].as_str().unwrap_or_default()),
                "size": part["body"]["size"],
            }));
        }
    }
    let body = body_text(payload)?;
    let offset = number(args, "offset", 0, 0, usize::MAX)?;
    let limit = number(args, "limit", 16000, 1, 256000)?;
    let length = body.chars().count();
    result["body"] = json!(body.chars().skip(offset).take(limit).collect::<String>());
    result["body_chars"] = json!(length);
    result["truncated"] = json!(offset > 0 || offset.saturating_add(limit) < length);
    result["attachments"] = json!(attachments);
    Ok(result)
}

impl Api<'_> {
    pub async fn load_attachment(&self, message_id: &str, requested: &str) -> Result<Attachment> {
        let message_id = id(message_id)?;
        let message = self.get(&format!("messages/{message_id}")).await?;
        ensure!(
            message["id"] == message_id,
            "Gmail returned a different message."
        );
        let part = leaf_parts(&message["payload"])
            .into_iter()
            .find(|p| is_file(p) && has_name(p, requested))
            .context("The selected attachment is unavailable.")?;
        let size = part["body"]["size"]
            .as_u64()
            .context("Missing Gmail attachment size.")?;
        ensure!(
            size <= MAX_ATTACHMENT as u64,
            "Gmail attachments are limited to 16 MiB."
        );
        let remote;
        let body = if let Some(aid) = part["body"]["attachmentId"].as_str() {
            remote = self
                .get(&format!("messages/{message_id}/attachments/{}", id(aid)?))
                .await?;
            &remote
        } else {
            &part["body"]
        };
        let data = decode(
            body["data"].as_str().context("Attachment is missing.")?,
            MAX_ATTACHMENT,
        )?;
        ensure!(data.len() as u64 == size, "Incomplete Gmail attachment.");
        Ok(Attachment {
            filename: filename(part["filename"].as_str().unwrap_or_default()),
            mime: mime_type(part["mimeType"].as_str().unwrap_or_default()),
            data,
        })
    }

    pub async fn attachment(&self, args: &Value) -> Result<Value> {
        let message = id(required(args, "id")?)?;
        let aid = required(args, "attachment_id")?;
        let entry = self.attachments.entry(message, aid).await;
        let file = entry
            .get_or_try_init(|| self.load_attachment(message, aid))
            .await?;
        let size = file.data.len();
        let offset = number(args, "offset", 0, 0, size)?;
        let limit = number(args, "limit", 16384, 1, 131072)?;
        let end = size.min(offset + limit);
        let slice = &file.data[offset..end];
        Ok(json!({
            "filename":file.filename, "mime":file.mime, "size":size,
            "offset":offset, "next_offset":(end < size).then_some(end),
            "data_base64":STANDARD.encode(slice),
            "text":std::str::from_utf8(slice).ok().filter(|s| !s.contains('\0')),
        }))
    }
}
