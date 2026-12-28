//! Externalize only verified, service-owned image bodies. The reference lives
//! in the replay item. A small index allows the service to prefetch visible
//! images before admitting new messages, without scanning the transcript.
use super::Block;
use crate::Memory;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) struct Image {
    source: String,
    call: Option<String>,
    mime: String,
}

fn image_field(item: &Value) -> Option<&'static str> {
    if item["role"] == "user" {
        Some("content")
    } else if item["type"] == "function_call_output" {
        Some("output")
    } else {
        None
    }
}

impl Memory<'_> {
    // An upload label or tool receipt alone cannot prove that the image bytes
    // are retrievable. Keep unknown and mismatched parts inline.
    fn stored_mime<'a>(&self, source: &str, part: &'a Value) -> Result<Option<&'a str>> {
        let Some((mime, body)) = part["image_url"]
            .as_str()
            .and_then(|url| url.strip_prefix("data:"))
            .and_then(|url| url.split_once(";base64,"))
            .filter(|(mime, _)| mime.starts_with("image/"))
        else {
            return Ok(None);
        };
        let digest = self
            .db
            .prepare_cached(
                "SELECT digest FROM memory_blocks WHERE id=? AND project=? AND thread=? AND run=?
                 AND kind='file' AND binary=1",
            )?
            .query_row(params![source, self.project, self.thread, self.run], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        if let Some(digest) = digest
            && let Ok(bytes) = STANDARD.decode(body)
            && format!("{:x}", Sha256::digest(&bytes)) == digest
        {
            return Ok(Some(mime));
        }
        Ok(None)
    }

    pub(super) fn encode_images(&self, items: &[&Value]) -> Result<(String, usize, Vec<Image>)> {
        let mut stored: Vec<_> = items.iter().copied().map(Cow::Borrowed).collect();
        let mut images = Vec::new();
        for item in &mut stored {
            let Some(field) = image_field(item) else {
                continue;
            };
            let user = field == "content";
            let Some(parts) = item[field].as_array() else {
                continue;
            };
            if !parts.iter().any(|p| p["type"] == "input_image") {
                continue;
            }
            let meta = if user {
                None
            } else {
                parts
                    .first()
                    .and_then(|p| p["text"].as_str())
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
            };
            let call = item["call_id"].as_str().map(str::to_owned);
            let mut frame = 0;
            for pos in 1..parts.len() {
                let part = &item[field][pos];
                if part["type"] != "input_image" {
                    continue;
                }
                let source = if let Some(data) = &meta {
                    let record = if let Some(frames) = data["frames"].as_array() {
                        let found = frames.get(frame);
                        frame += 1;
                        found
                    } else {
                        Some(data)
                    };
                    record.and_then(|v| v["source_id"].as_str())
                } else if user {
                    item[field][pos - 1]["text"]
                        .as_str()
                        .and_then(|s| s.rsplit_once(", source ").map(|(_, id)| id))
                } else {
                    None
                };
                let Some(id) = source else { continue };
                let Some(mime) = self.stored_mime(id, part)? else {
                    continue;
                };
                images.push(Image {
                    source: id.to_owned(),
                    call: call.clone(),
                    mime: mime.to_owned(),
                });
                let reference = json!({"helix_image":id,"mime":mime});
                item.to_mut()[field][pos]["image_url"] = reference;
            }
        }
        let encoded = serde_json::to_string(&stored)?;
        let size = if images.is_empty() {
            encoded.len()
        } else {
            crate::replay::encoded_len(&items)? as usize
        };
        Ok((encoded, size, images))
    }

    pub(super) fn index_images(&self, owner: &str, images: Vec<Image>) -> Result<()> {
        for (position, image) in images.into_iter().enumerate() {
            self.db
                .prepare_cached(
                    "INSERT OR IGNORE INTO memory_images(owner,position,source,mime,slot)
                     SELECT ?1,?2,?3,?4,coalesce((SELECT key FROM json_each(slots)
                        WHERE key=?3 OR json_extract(value,'$.output.call_id')=?5), '')
                     FROM memory_views WHERE owner=?1",
                )?
                .execute(params![
                    owner,
                    position,
                    image.source,
                    image.mime,
                    image.call
                ])?;
        }
        Ok(())
    }

    fn image_file(&self, owner: &str, id: &str) -> Result<Option<Block>> {
        // A thread can be moved or rewound during a detached read. Recheck
        // both rows at delivery, including the producing run, not just its ID.
        let mut source = self.db.prepare_cached(
            "SELECT f.seq,f.id,f.kind,f.label,f.thread,f.run,f.observed,f.bytes,f.digest,
                f.shared,f.binary,f.redacted,NULL AS pending
             FROM memory_blocks f JOIN memory_blocks b
                ON b.run=f.run AND b.thread=f.thread AND b.project=f.project
             WHERE b.id=? AND b.project=? AND b.thread=? AND f.id=?
                AND f.kind='file' AND f.binary=1",
        )?;
        Ok(source
            .query_row(
                params![owner, self.project, self.thread, id],
                Block::from_row,
            )
            .optional()?)
    }

    pub(crate) fn images_ready(&self, hidden: &BTreeSet<String>) -> Result<bool> {
        let Some(excerpts) = self.excerpts else {
            return Ok(true);
        };
        let mut cache = excerpts.images.borrow_mut();
        cache.uses.clear();
        let mut query = self.db.prepare_cached(
            "SELECT i.owner,i.source,i.slot,i.mime FROM memory_images i
             JOIN memory_blocks b ON b.id=i.owner WHERE b.project=? AND b.thread=?",
        )?;
        let mut rows = query.query([self.project, self.thread])?;
        while let Some(row) = rows.next()? {
            let owner = row.get_ref(0)?.as_str()?;
            let source = row.get_ref(1)?.as_str()?;
            if hidden.contains(owner) || hidden.contains(row.get_ref(2)?.as_str()?) {
                continue;
            }
            *cache.uses.entry(source.to_owned()).or_default() += 1;
            if !cache.ready.contains_key(source)
                && !cache.pending.contains_key(source)
                && let Some(block) = self.image_file(owner, source)?
            {
                cache.pending.insert(
                    source.to_owned(),
                    (self.root.to_owned(), block, row.get(3)?),
                );
            }
        }
        Ok(cache.pending.is_empty())
    }

    pub(crate) fn hydrate_images(&self, owner: &str, items: &mut [Value]) -> Result<()> {
        for item in items {
            let Some(field) = image_field(item) else {
                continue;
            };
            let Some(parts) = item.get_mut(field).and_then(Value::as_array_mut) else {
                continue;
            };
            for part in parts {
                if part["type"] != "input_image" {
                    continue;
                }
                let reference = &part["image_url"];
                let Some(source) = reference["helix_image"].as_str() else {
                    continue;
                };
                let mime = reference["mime"].as_str().context("Missing image type")?;
                let body = if let Some(block) = self.image_file(owner, source)? {
                    let cached = self
                        .excerpts
                        .and_then(|batch| batch.images.borrow_mut().take_url(&block, mime));
                    match cached {
                        Some(encoded) => encoded,
                        // A new upload may have just joined the inbox.
                        None => read_url(&block, self.root, mime, &|| false).ok(),
                    }
                } else {
                    None
                };
                if let Some(body) = body {
                    part["image_url"] = Value::String(body);
                } else {
                    *part = json!({"type":"input_text","text":format!("[Helix: archived image {source} is unavailable or changed.]")});
                }
            }
        }
        Ok(())
    }
}

fn read_url(
    block: &Block,
    root: &Path,
    mime: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    let mut bytes = Vec::new();
    block.verify(root, cancelled, &mut bytes)?;
    let mut url = format!("data:{mime};base64,");
    url.reserve_exact(bytes.len().div_ceil(3) * 4);
    STANDARD.encode_string(bytes, &mut url);
    Ok(url)
}

#[derive(Default)]
pub(crate) struct ImageReads {
    pending: BTreeMap<String, (PathBuf, Block, String)>,
    ready: BTreeMap<String, (String, String, Option<String>)>,
    uses: BTreeMap<String, usize>,
}

impl ImageReads {
    // Several printed frames or memory reads can share one archive file.
    // Move the buffer into its final occurrence without another copy.
    fn take_url(&mut self, block: &Block, mime: &str) -> Option<Option<String>> {
        let (digest, kind, url) = self.ready.get(&block.id)?;
        if digest != &block.digest || kind != mime {
            return None;
        }
        let remaining = self.uses.get_mut(&block.id)?;
        if *remaining > 1 {
            *remaining -= 1;
            Some(url.clone())
        } else {
            Some(self.ready.remove(&block.id)?.2)
        }
    }

    pub(crate) fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(crate) fn read(&mut self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        for (id, (root, block, mime)) in std::mem::take(&mut self.pending) {
            ensure!(!cancelled(), "Cancelled");
            let body = read_url(&block, &root, &mime, cancelled).ok();
            ensure!(!cancelled(), "Cancelled");
            self.ready.insert(id, (block.digest, mime, body));
        }
        Ok(())
    }
}
