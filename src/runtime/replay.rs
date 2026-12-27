//! Build the model's replay items from stored tool results.
use super::repetition::{Observation, observation};
use crate::{hooks, media, s};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};

pub(super) struct TurnResults {
    pub(super) results: Vec<Value>,
    pub(super) observed: Vec<Observation>,
    pub(super) wait_note: Option<String>,
}

/// Drop the whitespace between JSON tokens. Everything else stays as sent.
fn minified(json: &str) -> String {
    let (mut quoted, mut escaped) = (false, false);
    json.chars()
        .filter(|&c| {
            if quoted {
                quoted = escaped || c != '"';
                escaped = !escaped && c == '\\';
                return true;
            }
            quoted = c == '"';
            !c.is_ascii_whitespace()
        })
        .collect()
}

/// MCP servers repeat structured content as text for older clients. Replay
/// needs one copy. Keep the text: parsing has already sorted the keys of the
/// other one and rounded its numbers. The timeline and scripts use the result
/// before this.
fn single_copy(result: &mut Value) {
    const SAME: &str = "[Same as text]";
    let data = &result["structuredContent"];
    if data.is_null() || data.to_string().len() <= SAME.len() + 2 {
        return;
    }
    let Some((index, text)) = result["text"].as_array().and_then(|parts| {
        parts.iter().enumerate().find_map(|(index, part)| {
            let copy: Value = serde_json::from_str(part.as_str()?).ok()?;
            (copy == *data).then(|| (index, minified(s(part))))
        })
    }) else {
        return;
    };
    result["text"][index] = text.into();
    result["structuredContent"] = SAME.into();
}

/// Move the pixels out of tool metadata before serializing that metadata as text.
fn take_image(result: &mut Value) -> Option<Value> {
    let fields = result.as_object_mut()?;
    let image = fields.get("image_base64")?.as_str()?;
    let mime = fields
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut url = format!("data:{mime};base64,");
    url.push_str(image);
    fields.remove("image_base64");
    let mut picture = json!({"type":"input_image"});
    picture["image_url"] = Value::String(url);
    Some(picture)
}

fn local_output(name: &str, mut result: Value) -> Value {
    let mut images = Vec::new();
    if name == "workspace"
        && let Some(frames) = result.get_mut("frames").and_then(Value::as_array_mut)
    {
        images.extend(frames.iter_mut().filter_map(take_image));
    } else if let Some(image) = take_image(&mut result) {
        images.push(image);
    }
    let text = result.to_string();
    if images.is_empty() {
        Value::String(text)
    } else {
        images.insert(0, json!({"type":"input_text","text":text}));
        Value::Array(images)
    }
}

pub(super) fn turn_results(db: &Connection, turn: &str) -> Result<TurnResults> {
    // Read one result directly from SQLite. Wrapping an image in json_array
    // first would reparse and reserialize its entire base64 payload.
    let mut statement = db.prepare_cached(
        "SELECT call_id,result,name,args,id FROM calls WHERE turn=? ORDER BY rowid",
    )?;
    let mut rows = statement.query([turn])?;
    let mut results = Vec::new();
    let mut observed = Vec::new();
    let mut wait_note = None;
    while let Some(row) = rows.next()? {
        let raw = row
            .get_ref(1)?
            .as_str_or_null()?
            .context("Missing tool result")?;
        let mut result: Value = serde_json::from_str(raw)?;
        ensure!(!result.is_null(), "Missing tool result");
        let name = row.get_ref(2)?.as_str()?;
        observed.push(observation(name, row.get_ref(3)?.as_str()?, &result)?);
        if matches!(name, media::READ | media::METADATA) {
            results.push(media::output(name, row.get_ref(0)?.as_str()?, result));
            continue;
        }
        if matches!(name, "wait" | "workspace") && result["waiting_for"].is_string() {
            wait_note = result["wait_note"].as_str().map(str::to_owned);
        }
        let note = hooks::note(db, row.get_ref(4)?.as_str()?)?;
        if let (Some(note), Some(fields)) = (&note, result.as_object_mut()) {
            fields.insert("hook".into(), json!(note));
        }

        if name == "extensions" {
            single_copy(&mut result);
        }
        // Move large strings into their final slots. json! serializes its
        // arguments by reference, which would copy the image at each level.
        let mut item = json!({"type":"function_call_output","call_id":row.get_ref(0)?.as_str()?});
        item["output"] = if name == "memory"
            && let Some(frames) = result.get_mut("frames").and_then(Value::as_array_mut)
        {
            let mut parts = media::frame_parts(frames);
            if let (Some(note), Some(parts)) = (note, parts.as_array_mut()) {
                parts.push(json!({"type":"input_text","text":json!({"hook":note}).to_string()}));
            }
            parts
        } else {
            local_output(name, result)
        };
        results.push(item);
    }
    Ok(TurnResults {
        results,
        observed,
        wait_note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn replay_keeps_image_bytes_while_repetition_tracks_content() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE calls(turn,call_id,result,name,args,id);")?;
        hooks::init(&db)?;
        let capture = |id: &str, bytes: &str| -> Result<TurnResults> {
            let result = json!({"image_base64":bytes,"mime_type":"image/png","source_id":id});
            db.execute(
                "INSERT INTO calls VALUES(?1, 'call', ?2, 'screen', '{}', ?1)",
                params![id, result.to_string()],
            )?;
            turn_results(&db, id)
        };
        let first = capture("one", "AQ==")?;
        let output = &first.results[0]["output"];
        assert_eq!(output[1]["image_url"], "data:image/png;base64,AQ==");
        let meta: Value = serde_json::from_str(s(&output[0]["text"]))?;
        assert_eq!(meta, json!({"source_id":"one","mime_type":"image/png"}));
        assert_eq!(first.observed, capture("two", "AQ==")?.observed);
        assert_ne!(first.observed, capture("three", "Ag==")?.observed);
        Ok(())
    }

    #[test]
    fn replay_sends_structured_mcp_content_once() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE calls(turn,call_id,result,name,args,id);")?;
        hooks::init(&db)?;
        let data = json!({"rows":[{"step":"settleQueue","ms":8462}]});
        // Servers repeat structured content as text for older clients.
        let result = json!({"ok":true,"structuredContent":data,
            "text":["Two notes.", serde_json::to_string_pretty(&data)?]});
        let replay = |name: &str, result: &Value| -> Result<Value> {
            db.execute("DELETE FROM calls", [])?;
            db.execute(
                "INSERT INTO calls VALUES('t','call',?,?,'{}','id')",
                params![result.to_string(), name],
            )?;
            let turn = turn_results(&db, "t")?;
            Ok(serde_json::from_str(s(&turn.results[0]["output"]))?)
        };
        let sent = replay("extensions", &result)?;
        assert_eq!(sent["structuredContent"], "[Same as text]");
        assert_eq!(sent["text"], json!(["Two notes.", data.to_string()]));
        // Only layout goes. Parsing would lose the order, digits or keys here.
        for (text, kept) in [
            (
                "{\"Paris\": 0.91,\n \"Berlin\": 0.72, \"Amsterdam\": 0.40}",
                r#"{"Paris":0.91,"Berlin":0.72,"Amsterdam":0.40}"#,
            ),
            (
                r#"[{"wei": 18446744073709551617}, {"a": 1, "a": 2}]"#,
                r#"[{"wei":18446744073709551617},{"a":1,"a":2}]"#,
            ),
            (
                r#"{"text": "a:  \"b  c\" \\", "name": "\u00e9  x"}"#,
                r#"{"text":"a:  \"b  c\" \\","name":"\u00e9  x"}"#,
            ),
        ] {
            let data: Value = serde_json::from_str(text)?;
            let sent = replay(
                "extensions",
                &json!({"structuredContent":data,"text":[text]}),
            )?;
            assert_eq!(sent["structuredContent"], "[Same as text]", "{text}");
            assert_eq!(sent["text"], json!([kept]));
        }
        // A marker would be longer than this copy.
        let small = json!({"structuredContent":{"b":1},"text":["{\"b\": 1}"]});
        assert_eq!(replay("extensions", &small)?, small);
        // Text that says anything else stays, and so do other tools' results.
        let mut other = result.clone();
        other["text"][1] = json!("{\"rows\":[]}");
        assert_eq!(replay("extensions", &other)?, other);
        assert_eq!(replay("workspace", &result)?, result);
        Ok(())
    }
}
