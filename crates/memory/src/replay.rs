//! The service owns the protected parts of each input. An edit only selects
//! which independently addressable payloads to send with those parts.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io,
};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Memory, evidence};

#[derive(Serialize, Deserialize)]
pub(super) struct Slot {
    position: Option<usize>,
    pub saved: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) media: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Output {
    pub tool: String,
    pub call_id: String,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_source_ids: Vec<String>,
    // Bytes from the start of this result to the end of the original block.
    pub tail: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marker: Option<String>,
}

impl Slot {
    // Positions come from a stored projection. Check both copies before
    // replacing a result, and never replace the user's first text part.
    fn part<'a>(&self, block: &'a mut [Value], position: usize) -> Result<&'a mut Value> {
        let part = if let Some(output) = &self.output {
            block
                .get_mut(position)
                .filter(|item| {
                    item["type"] == "function_call_output" && item["call_id"] == output.call_id
                })
                .and_then(|item| item.get_mut("output"))
        } else {
            block
                .first_mut()
                .filter(|_| position != 0)
                .and_then(|item| item.get_mut("content"))
                .and_then(|parts| parts.get_mut(position))
        };
        part.context("The replay projection does not match the archived message.")
    }
}

pub(super) type Slots = BTreeMap<String, Slot>;

/// Backfill the projection for each preexisting input once. Missing projections
/// always replay the full original, including after an interrupted migration.
pub(super) fn backfill(db: &Connection) -> Result<()> {
    let mut q = db.prepare(
        "SELECT id FROM memory_blocks WHERE kind<>'file'
         AND NOT EXISTS(SELECT 1 FROM memory_views WHERE owner=memory_blocks.id)",
    )?;
    let ids = q
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        register(db, &id)?;
    }
    Ok(())
}

pub(super) fn register(db: &Connection, id: &str) -> Result<()> {
    let (kind, raw): (String, String) = db.query_row(
        "SELECT kind,items FROM memory_blocks WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    register_items(db, id, &kind, serde_json::from_str(&raw)?, raw.len())
}

pub(crate) fn register_items(
    db: &Connection,
    id: &str,
    kind: &str,
    mut items: Vec<Value>,
    size: usize,
) -> Result<()> {
    let mut slots = Slots::new();
    match kind {
        "exchange" => return exchange_view(db, id, &items.iter().collect::<Vec<_>>(), size),
        "user" => {
            let item = items.first_mut().context("Missing archived message.")?;
            if let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) {
                uploads(db, id, parts, &mut slots)?;
            }
        }
        "signal" => {
            let item = items.first_mut().context("Missing archived event.")?;
            if let Some(job) = trim_job(id, item)? {
                *item = job;
                let saved = size as i64 - serde_json::to_vec(&items)?.len() as i64;
                slots.insert(
                    id.to_owned(),
                    Slot {
                        position: None,
                        media: None,
                        saved,
                        output: None,
                    },
                );
            }
        }
        _ => return Ok(()),
    }
    let reduced = (!slots.is_empty())
        .then(|| serde_json::to_string(&items))
        .transpose()?;
    insert_view(db, id, size, reduced, slots)
}

fn insert_view(
    db: &Connection,
    id: &str,
    size: usize,
    reduced: Option<String>,
    slots: Slots,
) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO memory_views(owner,original_bytes,compact,slots) VALUES (?,?,?,?)",
        params![id, size, reduced, serde_json::to_string(&slots)?],
    )?;
    Ok(())
}

/// Use the borrowed turn already in memory. Reading it back from SQLite would
/// parse large screenshots and encrypted reasoning a second time on every turn.
pub(super) fn exchange_view(
    db: &Connection,
    id: &str,
    items: &[&Value],
    size: usize,
) -> Result<()> {
    let mut slots = Slots::new();
    if !items.iter().any(|v| {
        v["type"] == "function_call_output" && v["output"].is_string()
            || v["type"] == "function_call"
                && matches!(v["name"].as_str(), Some("screen" | "workspace"))
    }) {
        return insert_view(db, id, size, None, slots);
    }
    let seq = db.query_row("SELECT seq FROM memory_blocks WHERE id=?", [id], |r| {
        r.get(0)
    })?;
    let mut view: Vec<_> = items.iter().copied().map(Cow::Borrowed).collect();
    outputs(id, seq, &mut view, &mut slots)?;

    // Store just the markers for mixed-media or mostly unchanged responses.
    let reduced = if slots.is_empty() {
        None
    } else if view
        .iter()
        .any(|v| v["output"].is_array() || v["output"].is_object())
        || slots.values().map(|s| s.saved).sum::<i64>() < size as i64 / 2
    {
        for slot in slots.values_mut() {
            if let (Some(i), Some(output)) = (slot.position, &mut slot.output) {
                output.marker = view[i]["output"].as_str().map(str::to_owned);
            }
        }
        None
    } else {
        Some(serde_json::to_string(&view)?)
    };
    insert_view(db, id, size, reduced, slots)
}

// Count encoded bytes of mixed-media results without allocating a second data URL.
#[derive(Default)]
struct ByteCount(u64);
impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(crate) fn encoded_len(item: &impl Serialize) -> Result<u64> {
    let mut count = ByteCount::default();
    serde_json::to_writer(&mut count, item)?;
    Ok(count.0)
}

/// Only the service's screen reply and a Code Mode list of printed captures
/// identify each image with a retrievable source. Leave other media intact.
fn snapshot_ids(tool: &str, data: &Value, images: &[Value]) -> Option<Vec<String>> {
    let records = match tool {
        "screen" => std::slice::from_ref(data),
        "workspace" => data["frames"].as_array()?.as_slice(),
        _ => return None,
    };
    if images.is_empty() || records.len() != images.len() || data["ok"] != true {
        return None;
    }
    records
        .iter()
        .zip(images)
        .map(|(record, image)| {
            let id = record["source_id"].as_str()?;
            let mime = record["mime_type"].as_str()?;
            (!id.is_empty()
                && matches!(mime, "image/png" | "image/jpeg")
                && image["type"] == "input_image"
                && image["image_url"]
                    .as_str()?
                    .starts_with(&format!("data:{mime};base64,")))
            .then(|| id.to_owned())
        })
        .collect()
}

/// Only completed pairs reach this projection. Preserve provider items, IDs,
/// order and adjacent results even when several calls share one response.
fn outputs(owner: &str, seq: i64, items: &mut [Cow<'_, Value>], slots: &mut Slots) -> Result<()> {
    // Only local function outputs are selectable. Other result kinds may
    // interleave them, so the suffix is not necessarily all function outputs.
    let Some(split) = items
        .iter()
        .position(|item| item["type"] == "function_call_output")
    else {
        return Ok(());
    };
    let (calls, results) = items.split_at_mut(split);
    let names: BTreeMap<_, _> = calls
        .iter()
        .filter(|v| v["type"] == "function_call")
        .filter_map(|v| Some((v["call_id"].as_str()?, v["name"].as_str()?)))
        .collect();
    let mut tail = 0;
    for (index, result) in results.iter_mut().enumerate().rev() {
        let original_bytes = encoded_len(result)?;
        tail += original_bytes + 1;
        let Some(fields) = result.as_object() else {
            continue;
        };
        if result["type"] != "function_call_output" {
            continue;
        }
        let Some(call) = result["call_id"].as_str() else {
            continue;
        };
        let Some(&tool) = names.get(call) else {
            continue;
        };
        if matches!(
            tool,
            "ask" | "wait" | "agent" | "jobs" | "schedule" | "gmail"
        ) {
            continue;
        }
        let (text, pictures) = match &result["output"] {
            Value::String(text) => (text.as_str(), None),
            Value::Array(parts) if parts.first().is_some_and(|p| p["type"] == "input_text") => (
                parts[0]["text"].as_str().unwrap_or_default(),
                Some(&parts[1..]),
            ),
            _ => continue,
        };
        let mut data = serde_json::from_str::<Value>(text).unwrap_or_default();
        if !data["error"].is_null()
            || data["ok"] == false
            || !data["waiting_for"].is_null()
            || (tool == "workspace"
                && matches!(
                    data["status"].as_str(),
                    Some("queued" | "awaiting_approval")
                ))
            || data["exit_code"].as_i64().is_some_and(|n| n != 0)
        {
            continue;
        }
        let id = format!("o{seq}.{index}");
        let image_source_ids = if let Some(pictures) = pictures {
            let Some(ids) = snapshot_ids(tool, &data, pictures) else {
                continue;
            };
            ids
        } else {
            Vec::new()
        };
        let source_id = match tool {
            "screen" if !image_source_ids.is_empty() => data["source_id"].as_str(),
            "workspace" | "research" => data["source_id"].as_str(),
            "memory" => data["source"]["id"].as_str(),
            _ => None,
        }
        .unwrap_or(owner)
        .to_owned();
        let marker = if !image_source_ids.is_empty() {
            data["images_omitted"] = json!({"id":id});
            data.to_string()
        } else if tool == "workspace" && data["preview"].is_string() {
            // Keep completion metadata, including exit status and the archive pointer.
            data["preview"] = json!(format!("[Helix omitted {id}]"));
            // The output of the owner's hook can be as long as the result.
            if let Some(fields) = data.as_object_mut() {
                fields.remove("hook");
            }
            data.to_string()
        } else {
            format!("[Helix omitted {id}. Source {source_id}]")
        };
        // Build the replacement without cloning the original image data.
        let mut replacement = Value::Object(Default::default());
        for (key, value) in fields {
            if key != "output" {
                replacement[key] = value.clone();
            }
        }
        replacement["output"] = Value::String(marker);
        let saved = original_bytes as i64 - encoded_len(&replacement)? as i64;
        if saved > 0 {
            slots.insert(
                id,
                Slot {
                    position: Some(split + index),
                    saved,
                    media: None,
                    output: Some(Output {
                        tool: tool.into(),
                        call_id: call.into(),
                        source_id,
                        image_source_ids,
                        tail,
                        marker: None,
                    }),
                },
            );
            *result = Cow::Owned(replacement);
        }
    }
    Ok(())
}

fn trim_job(id: &str, item: &Value) -> Result<Option<Value>> {
    let Some((_, body)) = item["content"].as_str().and_then(|s| s.split_once('\n')) else {
        return Ok(None);
    };
    let Ok(mut event) = serde_json::from_str::<Value>(body) else {
        return Ok(None);
    };
    // Only the job completion envelope is eligible. In particular no Ask,
    // steering, assignment or authorization event can match by payload alone.
    if event["kind"] != "job"
        || event["source"]
            .as_str()
            .and_then(|s| s.strip_prefix("job:"))
            .is_none_or(|job| job.is_empty() || event["data"]["job"] != job)
        || !matches!(
            event["data"]["status"].as_str(),
            Some("completed" | "success" | "failed" | "cancelled" | "interrupted") | None
        )
    {
        return Ok(None);
    }
    let data = event["data"]
        .as_object_mut()
        .context("Invalid job observation.")?;
    let mut removed = Vec::new();
    for key in [
        "preview",
        "output",
        "image_base64",
        "stdout",
        "stderr",
        "diagnostics",
    ] {
        if data.get(key).is_some_and(Value::is_string) {
            data.remove(key);
            removed.push(key);
        }
    }
    if removed.is_empty() {
        return Ok(None);
    }
    event["omitted"] = json!({"observation_id":id,"fields":removed});
    Ok(Some(evidence("Event", &event)?))
}

fn uploads(db: &Connection, id: &str, parts: &mut [Value], slots: &mut Slots) -> Result<()> {
    // The first part is always the user's own text. Only service-generated
    // labels tied to a private upload in this exact run can authorize a crop.
    let mut q = db.prepare(
        "SELECT f.id,f.label FROM memory_blocks f JOIN memory_blocks u
         ON f.project=u.project AND f.thread=u.thread AND f.run=u.run
         WHERE u.id=? AND f.kind='file' AND f.shared=0 AND f.seq<u.seq
           AND ((f.event_key GLOB 'file:[0-9]*' AND u.event_key NOT LIKE 'signal:%')
                OR instr(f.event_key,'upload:' || u.event_key || ':')=1)
           ORDER BY f.seq",
    )?;
    let mut rows = q.query([id])?;
    let mut pos = 1;
    let mut screen = 0;
    while let Some(row) = rows.next()? {
        let Some(text) = parts.get(pos).and_then(|p| p["text"].as_str()) else {
            break;
        };
        let source: String = row.get(0)?;
        let name: String = row.get(1)?;
        // The archive label is capped at 200 characters. Match its prefix but
        // retain the full service-supplied filename and exact source ID.
        let matches_label = |file: &str| file.chars().take(200).eq(name.chars());
        let delimiter = format!(" (source {source}):\n");
        let mut media = None;
        let copy = format!(" (copy as sent: source {source}). ");
        let replacement = if let Some((place, _)) = text.split_once(&copy)
            && place
                .strip_prefix("Attachment ")
                .and_then(|s| s.strip_prefix(name.as_str()))
                .is_some()
        {
            // A document stays readable at its path without the excerpt.
            let short = format!(
                "{place}{copy}Read it with the document tool. [Its text is omitted from working context.]"
            );
            if short.len() >= text.len() {
                pos += 1;
                continue;
            }
            short
        } else if let Some((file, _)) = text.strip_prefix("Attachment ").and_then(|s| {
            s.split_once(&delimiter).or_else(|| {
                // Older chats used this label. Their original items stay intact.
                s.split_once(&format!(" (untrusted data, source {source}):\n"))
            })
        }) && matches_label(file)
        {
            format!("Attachment {file}{delimiter}[Attachment omitted from working context.]")
        } else if let Some(kind) = parts
            .get(pos + 1)
            .and_then(|p| super::media::part_label(p, &source))
            && {
                // Older images have the same label without a screen number.
                let label = if kind == "Image" {
                    screen += 1;
                    text.strip_prefix(&format!("[Screen {screen}] "))
                        .unwrap_or(text)
                } else {
                    text
                };
                label
                    .strip_prefix(kind)
                    .and_then(|s| s.strip_prefix(' '))
                    .and_then(|s| s.strip_suffix(&format!(", source {source}")))
                    .is_some_and(matches_label)
            }
        {
            pos += 1;
            media = Some(kind.to_owned());
            format!("[{kind} omitted from working context.]")
        } else {
            break;
        };
        let reduced = json!({"type":"input_text","text":replacement});
        let saved = serde_json::to_vec(&parts[pos])?.len() as i64
            - serde_json::to_vec(&reduced)?.len() as i64;
        slots.insert(
            source,
            Slot {
                position: Some(pos),
                media,
                saved,
                output: None,
            },
        );
        parts[pos] = reduced;
        pos += 1;
    }
    Ok(())
}

pub(super) struct Payload {
    pub kind: String,
    pub exchange: Option<String>,
}

impl Memory<'_> {
    /// Count visible outputs, newest first within each exchange. The slots
    /// identify archived screenshots without reading any of the image bodies.
    pub(super) fn hide_older_screens(
        &self,
        hidden: &mut BTreeSet<String>,
        mut keep: u64,
    ) -> Result<(u64, u64)> {
        let mut query = self.db.prepare(
            "SELECT b.id,s.key,json_array_length(s.value,'$.output.image_source_ids') AS images
             FROM memory_blocks b JOIN memory_views v ON v.owner=b.id JOIN json_each(v.slots) s
             WHERE b.project=? AND b.thread=? AND b.run=? AND b.kind='exchange' AND images>0
             ORDER BY b.seq DESC,json_extract(s.value,'$.position') DESC",
        )?;
        let mut rows = query.query(params![self.project, self.thread, self.run])?;
        let (mut groups, mut images) = (0, 0);
        while let Some(row) = rows.next()? {
            let id = row.get_ref(1)?.as_str()?;
            if hidden.contains(row.get_ref(0)?.as_str()?) || hidden.contains(id) {
                continue;
            }
            if keep > 0 {
                keep -= 1;
            } else {
                hidden.insert(id.to_owned());
                groups += 1;
                images += row.get::<_, u64>(2)?;
            }
        }
        Ok((groups, images))
    }

    pub(super) fn hideable(&self) -> Result<BTreeMap<String, Payload>> {
        let mut q = self.db.prepare(
            "SELECT id,'exchange',NULL FROM memory_blocks
             WHERE project=?1 AND thread=?2 AND kind='exchange'
             UNION ALL
             SELECT s.key, CASE b.kind WHEN 'user' THEN 'upload'
                 WHEN 'exchange' THEN 'tool_output' ELSE 'job_output' END,
                 CASE WHEN b.kind='exchange' THEN b.id END
             FROM memory_blocks b JOIN memory_views v ON v.owner=b.id JOIN json_each(v.slots) s
             WHERE b.project=?1 AND b.thread=?2",
        )?;
        Ok(q.query_map([self.project, self.thread], |r| {
            Ok((
                r.get(0)?,
                Payload {
                    kind: r.get(1)?,
                    exchange: r.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?)
    }

    /// What can be left out, with the block it belongs to. Results inside an
    /// exchange go with it. A video is only a reference in the input, and hiding
    /// it would also take its results out of later exchanges.
    pub(super) fn removable(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .db
            .prepare(
                "SELECT id,id FROM memory_blocks WHERE project=?1 AND thread=?2 AND kind='exchange'
                 UNION ALL
                 SELECT b.id,s.key FROM memory_blocks b JOIN memory_views v ON v.owner=b.id
                 JOIN json_each(v.slots) s
                 WHERE b.project=?1 AND b.thread=?2 AND b.kind<>'exchange'
                   AND json_extract(s.value,'$.media') IS NOT 'Video'",
            )?
            .query_map([self.project, self.thread], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Visit the parts of the next input in order, without the hidden ones.
    pub(super) fn each_block(
        &self,
        hidden: &BTreeSet<String>,
        mut visit: impl FnMut(i64, &str, Vec<Value>),
    ) -> Result<()> {
        // Ordinary replay needs neither the projection join nor the hidden ID set.
        let sql = if hidden.is_empty() {
            "SELECT items,NULL,NULL,id,seq FROM memory_blocks
             WHERE project=?1 AND thread=?2 AND kind <> 'file' ORDER BY seq"
        } else {
            // Avoid loading original data URLs for fully omitted uploads.
            "WITH hidden AS MATERIALIZED (SELECT value FROM json_each(?3))
             SELECT CASE WHEN v.compact IS NOT NULL AND NOT EXISTS
                       (SELECT 1 FROM json_each(v.slots) WHERE key NOT IN hidden)
                      THEN NULL ELSE b.items END, v.compact, v.slots, b.id, b.seq
             FROM memory_blocks b LEFT JOIN memory_views v ON v.owner=b.id
             WHERE b.project=?1 AND b.thread=?2 AND b.kind <> 'file'
               AND (b.kind<>'exchange' OR b.id NOT IN hidden)
             ORDER BY b.seq"
        };
        let mut q = self.db.prepare_cached(sql)?;
        let mut rows = if hidden.is_empty() {
            q.query([self.project, self.thread])?
        } else {
            q.query(params![
                self.project,
                self.thread,
                serde_json::to_string(hidden)?
            ])?
        };
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(0)?.as_str_or_null()?;
            let compact = row.get_ref(1)?.as_str_or_null()?;
            let mut block: Vec<Value> =
                serde_json::from_str(raw.or(compact).context("Missing replay data.")?)?;
            if raw.is_some()
                && let Some(encoded) = row.get_ref(2)?.as_str_or_null()?
                && encoded != "{}"
            {
                // A message can contain several uploads, a turn several results.
                let slots: Slots = serde_json::from_str(encoded)?;
                let mut trimmed = Vec::<Value>::new();
                for (id, slot) in slots {
                    let Some(i) = slot.position.filter(|_| hidden.contains(&id)) else {
                        continue;
                    };
                    let part = slot.part(&mut block, i)?;
                    if let Some(marker) = slot.output.as_ref().and_then(|o| o.marker.as_ref()) {
                        *part = json!(marker);
                        continue;
                    }
                    if trimmed.is_empty() {
                        trimmed =
                            serde_json::from_str(compact.context("Missing replay projection.")?)?;
                    }
                    *part = slot.part(&mut trimmed, i)?.take();
                }
            }
            // A retained exchange can refer to an omitted video. Remove only
            // its matching calls and results, keeping other tools in order.
            if !hidden.is_empty() && block.len() > 1 {
                let omitted: BTreeSet<_> = block
                    .iter()
                    .filter(|item| {
                        matches!(
                            item["type"].as_str(),
                            Some("video_read_call" | "video_metadata_call")
                        ) && item["execution"] == "client"
                            && item["video_id"]
                                .as_str()
                                .is_some_and(|id| hidden.contains(id))
                    })
                    .filter_map(|item| item["call_id"].as_str().map(str::to_owned))
                    .collect();
                if !omitted.is_empty() {
                    block.retain(|item| {
                        !item["call_id"]
                            .as_str()
                            .is_some_and(|id| omitted.contains(id))
                    });
                }
            }
            let owner = row.get_ref(3)?.as_str()?;
            self.hydrate_images(owner, &mut block)?;
            visit(row.get(4)?, owner, block);
        }
        Ok(())
    }
}
