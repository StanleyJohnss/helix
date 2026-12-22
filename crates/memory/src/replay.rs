//! The service owns the protected parts of each input. An edit only selects
//! which independently addressable payloads to send with those parts.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Memory, evidence};

#[derive(Serialize, Deserialize)]
struct Slot {
    position: Option<usize>,
    saved: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media: Option<String>,
}

type Slots = BTreeMap<String, Slot>;

/// Backfill the projection for each preexisting input once. Missing projections
/// always replay the full original, including after an interrupted migration.
pub(super) fn backfill(db: &Connection) -> Result<()> {
    let mut q = db.prepare(
        "SELECT id FROM memory_blocks WHERE kind IN ('signal','user')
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
    let mut items: Vec<Value> = serde_json::from_str(&raw)?;
    let mut slots = Slots::new();
    let item = items.first_mut().context("Missing archived message.")?;
    match kind.as_str() {
        "user" => {
            if let Some(parts) = item["content"].as_array_mut() {
                uploads(db, id, parts, &mut slots)?;
            }
        }
        "signal" => {
            if let Some(job) = trim_job(id, item)? {
                *item = job;
                let saved = raw.len() as i64 - serde_json::to_vec(&items)?.len() as i64;
                slots.insert(
                    id.to_owned(),
                    Slot {
                        position: None,
                        media: None,
                        saved,
                    },
                );
            }
        }
        _ => return Ok(()),
    }
    let reduced = (!slots.is_empty())
        .then(|| serde_json::to_string(&items))
        .transpose()?;
    db.execute(
        "INSERT OR IGNORE INTO memory_views(owner,original_bytes,compact,slots) VALUES (?,?,?,?)",
        params![id, raw.len(), reduced, serde_json::to_string(&slots)?],
    )?;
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
        let replacement = if let Some((file, _)) = text.strip_prefix("Attachment ").and_then(|s| {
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
            && text
                .strip_prefix(kind)
                .and_then(|s| s.strip_prefix(' '))
                .and_then(|s| s.strip_suffix(&format!(", source {source}")))
                .is_some_and(matches_label)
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
            },
        );
        parts[pos] = reduced;
        pos += 1;
    }
    Ok(())
}

impl Memory<'_> {
    pub(super) fn hideable(&self) -> Result<BTreeMap<String, String>> {
        let mut q = self.db.prepare(
            "SELECT id,'exchange' FROM memory_blocks
             WHERE project=?1 AND thread=?2 AND kind='exchange'
             UNION ALL
             SELECT s.key, CASE b.kind WHEN 'user' THEN 'upload' ELSE 'job_output' END
             FROM memory_blocks b JOIN memory_views v ON v.owner=b.id JOIN json_each(v.slots) s
             WHERE b.project=?1 AND b.thread=?2 AND v.compact IS NOT NULL",
        )?;
        Ok(
            q.query_map([self.project, self.thread], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?,
        )
    }

    pub(super) fn replay(&self, hidden: &BTreeSet<String>) -> Result<Vec<Value>> {
        // Ordinary replay needs neither the projection join nor the hidden ID set.
        let sql = if hidden.is_empty() {
            "SELECT items,NULL,NULL FROM memory_blocks
             WHERE project=?1 AND thread=?2 AND kind <> 'file' ORDER BY seq"
        } else {
            // Avoid loading original data URLs for fully omitted uploads.
            "WITH hidden AS MATERIALIZED (SELECT value FROM json_each(?3))
             SELECT CASE WHEN v.compact IS NOT NULL AND NOT EXISTS
                       (SELECT 1 FROM json_each(v.slots) WHERE key NOT IN hidden)
                      THEN NULL ELSE b.items END, v.compact, v.slots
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
        let mut input = Vec::new();
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(0)?.as_str_or_null()?;
            let compact = row.get_ref(1)?.as_str_or_null()?;
            let mut block: Vec<Value> =
                serde_json::from_str(raw.or(compact).context("Missing replay data.")?)?;
            if let (Some(_), Some(compact)) = (raw, compact) {
                // A user can upload several files in the same message.
                let slots: Slots = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
                let mut positions = slots
                    .iter()
                    .filter_map(|(id, s)| {
                        if hidden.contains(id) {
                            s.position
                        } else {
                            None
                        }
                    })
                    .peekable();
                if positions.peek().is_some() {
                    let mut trimmed: Vec<Value> = serde_json::from_str(compact)?;
                    for i in positions {
                        block[0]["content"][i] = trimmed[0]["content"][i].take();
                    }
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
            input.append(&mut block);
        }
        Ok(input)
    }
}
