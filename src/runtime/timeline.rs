//! Record tool calls and results for the timeline, including calls from Code Mode.
use super::prepare_text;
use crate::{
    App, clip, s,
    store::{Run, event},
    tools,
};
use anyhow::Result;
use helix_memory::PreparedFile;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;

// Keep the original call for replay. Stop copying at the card budget, counting
// escaped strings, keys and JSON delimiters even in nested arguments.
fn card_details(value: &Value, input_tool: Option<&str>) -> Value {
    fn charge(left: &mut usize, bytes: usize) -> Option<()> {
        *left = left.saturating_sub(bytes);
        (*left > 0).then_some(())
    }

    fn copy(value: &Value, left: &mut usize, limit: usize, skip_status: bool) -> Option<Value> {
        match value {
            Value::Object(fields) => {
                charge(left, 3)?; // braces and a separator
                // Keep the operation even when an earlier array fills the card.
                let op = fields.get_key_value("op");
                let entries = fields.iter().filter(|(key, field)| {
                    !(*key == "op"
                        || skip_status && *key == "status"
                        || *key == "base64"
                        || key.ends_with("_base64")
                        || (matches!(key.as_str(), "image_url" | "audio_url" | "video_url")
                            && s(field).starts_with("data:")))
                });
                Some(Value::Object(
                    op.into_iter()
                        .chain(entries)
                        .map_while(|(key, field)| {
                            if key.len() > *left {
                                *left = 0;
                                return None;
                            }
                            charge(left, serde_json::to_string(key).ok()?.len() + 1)?;
                            Some((key.clone(), copy(field, left, limit, false)?))
                        })
                        .collect(),
                ))
            }
            Value::Array(items) => {
                charge(left, 3)?;
                Some(Value::Array(
                    items
                        .iter()
                        .map_while(|item| copy(item, left, limit, false))
                        .collect(),
                ))
            }
            Value::String(text) => {
                // Charge bytes as they appear inside a JSON string. Make room
                // for the closing quote and mark any omission inside the value.
                let mut bytes = 3; // quotes and a separator
                let mut end = 0;
                for c in text.chars() {
                    let escaped = match c {
                        '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0c}' => 2,
                        '\0'..='\u{1f}' => 6,
                        _ => c.len_utf8(),
                    };
                    if end + c.len_utf8() > limit || bytes + escaped + '…'.len_utf8() >= *left {
                        charge(left, bytes + '…'.len_utf8())?;
                        return Some(Value::String(format!("{}…", &text[..end])));
                    }
                    bytes += escaped;
                    end += c.len_utf8();
                }
                charge(left, bytes)?;
                Some(value.clone())
            }
            _ => {
                charge(left, value.to_string().len() + 1)?;
                Some(value.clone())
            }
        }
    }

    let input = input_tool.is_some();
    let skip_status = input_tool.is_some_and(|name| !tools::http_status_filter(name, value));
    // Reserve space for the omission marker in the outer object.
    let mut left = if input { 8192 } else { 16384 } - 16;
    let mut detail = copy(
        value,
        &mut left,
        if input { 2048 } else { 16384 },
        skip_status,
    )
    .unwrap_or_default();
    if left == 0 && detail.is_object() {
        detail["…"] = json!("…");
    }
    detail
}

// Model calls and Code Mode callbacks share the same timeline records.
fn command_text(parsed: &Value) -> Option<&str> {
    parsed["command"]
        .as_str()
        .or(parsed["script"].as_str())
        .or(parsed["patch"].as_str())
}

pub(crate) async fn prepare_command(
    app: &App,
    r: &Run,
    parsed: &Value,
) -> Result<Option<PreparedFile>> {
    match command_text(parsed) {
        Some(text) if text.len() > 16384 => Ok(Some(prepare_text(app, r, text.to_owned()).await?)),
        _ => Ok(None),
    }
}

pub(crate) fn tool_started(
    db: &Connection,
    r: &Run,
    root: &Path,
    id: &str,
    name: &str,
    parsed: &Value,
    prepared: Option<PreparedFile>,
) -> Result<()> {
    let command = command_text(parsed);
    let command_ref = prepared
        .map(|file| {
            file.finish(
                &r.history(db, root),
                &format!("command:{id}"),
                "Command",
                false,
            )
        })
        .transpose()?;
    let summary = command.map(|v| clip(v, 16384));
    let mut data = json!({"tool":name,"command":summary,"command_source":command_ref,"operation_id":id,
        "title":tools::status(parsed),"op":parsed["op"],"activity":activity(name,parsed),"status":"running",
        "surface":parsed["surface"].as_str().filter(|_| name == "screen"),
        "action":parsed["action"].as_str().filter(|_| matches!(name, "screen" | "gmail"))});
    if command.is_none() && parsed.is_object() {
        data["args"] = card_details(parsed, Some(name));
    }
    event(db, &r.id, "tool", tools::title(name, parsed), data)
}

pub(crate) fn tool_finished(
    db: &Connection,
    r: &Run,
    id: &str,
    (name, parsed): (&str, &Value),
    data: &Value,
    elapsed_ms: i64,
    cancelled: bool,
) -> Result<()> {
    let failed = data.get("error").is_some();
    // Only recognized topics are used to title documentation cards.
    let topic = (name == "help").then(|| match s(&parsed["name"]) {
        topic @ ("workspace" | "memory" | "gmail" | "schedule" | "artifact" | "screen"
        | "extensions" | "config" | "agent" | "wait" | "jobs" | "ask" | "research"
        | "document") => topic.to_owned(),
        _ => "tools".to_owned(),
    });
    let label = if failed {
        "Tool error"
    } else if data["ok"] == false {
        "Command failed"
    } else {
        "Result"
    };
    let outcome = if cancelled || data["stop_reason"] == "cancelled" {
        "cancelled"
    } else if failed || data["ok"] == false {
        "failed"
    } else if data["status"] == "queued" {
        "running"
    } else {
        "success"
    };
    let preview = if (topic.is_some() || name == "extensions") && !failed {
        let detail = card_details(data, None);
        let pretty = serde_json::to_string_pretty(&detail)?;
        Some(if pretty.len() <= 16384 {
            pretty
        } else {
            detail.to_string()
        })
    } else if let Some(text) = data["preview"].as_str().or(data["error"].as_str()) {
        Some(clip(text, 16384))
    } else if outcome == "success" {
        Some(card_details(data, None).to_string())
    } else {
        None
    };
    let mut receipt = json!({
        "tool":name, "status":outcome, "error":data["error"],
        "duration_ms":elapsed_ms,
        "source_id":data["source_id"], "job":data["job"], "operation_id":id,
        "output":preview, "exit_code":data["exit_code"]
    });
    if let Some(topic) = topic {
        receipt["topic"] = json!(topic);
    }
    // The interface offers to open the file at this place.
    if name == "document" {
        for key in ["path", "at", "url"] {
            if data[key].is_string() {
                receipt[key] = data[key].clone();
            }
        }
    }
    event(db, &r.id, "result", label, receipt)
}

// Presentation only. Use the first recognizable program in a pipeline or
// chain, ignoring separators in quoted arguments and escaped characters.
fn shell_activity(command: &str) -> &'static str {
    let mut quote = None;
    let mut escaped = false;
    let parts = command.split(|ch| {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() {
            if matches!(ch, '\'' | '"' | '`') {
                quote = Some(ch);
            } else {
                return matches!(ch, '|' | ';' | '&' | '\n' | '\r');
            }
        }
        false
    });
    let mut fallback = None;
    for part in parts {
        let mut words = part.split_ascii_whitespace();
        let Some(path) = words.find(|word| !word.contains('=')) else {
            continue;
        };
        let program = path.rsplit('/').next().unwrap_or_default();
        let kind = match program {
            "cd" => continue,
            "git" => return "git",
            "cargo" => return "cargo",
            "rg" | "grep" | "egrep" | "fgrep" | "find" | "fd" => return "search",
            // Only describe a single, simple file read as such.
            "cat" | "head" | "tail"
                if fallback.is_none()
                    && !part.contains(['<', '>', '`', '$', '(', ')'])
                    && words.any(|w| !w.starts_with('-')) =>
            {
                "read"
            }
            _ => "command",
        };
        fallback = Some(kind);
        // A heredoc can contain arbitrary data that looks like commands.
        if part.contains("<<") {
            break;
        }
    }
    fallback.unwrap_or("command")
}

fn activity(tool: &str, args: &Value) -> &'static str {
    if tool != "workspace" {
        return "";
    }
    match s(&args["op"]) {
        "image" => "image",
        "patch" => "edit",
        "wait_file" => "wait",
        "code" => "code",
        "bash" => shell_activity(s(&args["command"])),
        _ => "command",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::one;

    #[test]
    fn activity_labels_compound_commands_by_the_work_they_do() {
        for (command, expected) in [
            ("cd 'a && b' && /usr/bin/git diff | head", "git"),
            ("cd src; cargo fmt && cargo test", "cargo"),
            ("cd src && cat main.rs", "read"),
            ("rg 'a|b' src | sort", "search"),
            ("cat log | grep error", "search"),
            ("pwd\nfind . -name '*.rs'", "search"),
            ("echo 'ok; git status' | head", "command"),
            ("cat <<EOF\ngit status\nEOF", "command"),
        ] {
            let args = json!({"op":"bash","command":command});
            assert_eq!(activity("workspace", &args), expected, "{command}");
        }
        assert_eq!(activity("workspace", &json!({"op":"code"})), "code");
    }

    async fn tool_card(name: &str, args: Value, result: Value) -> Result<(Value, Value)> {
        let (_tmp, app, r) = crate::tests::setup().await?;
        let command = prepare_command(&app, &r, &args).await?;
        let db = app.db.lock();
        tool_started(&db, &r, &app.root, "call", name, &args, command)?;
        tool_finished(&db, &r, "call", (name, &args), &result, 6, false)?;
        let read = |kind: &str| {
            one(
                &db,
                "SELECT data FROM events WHERE run=? AND kind=?",
                [r.id.as_str(), kind],
            )
        };
        Ok((read("tool")?, read("result")?))
    }

    #[tokio::test]
    async fn tool_card_shows_config_changes_and_applied_limits() -> Result<()> {
        let args = json!({"op":"set","context_window":400000,"status":"Changing Helix limits"});
        let limits = json!({"context_window":400000,"max_subagents":4});
        let (start, finish) = tool_card("config", args, limits.clone()).await?;
        assert_eq!(start["args"], json!({"op":"set","context_window":400000}));
        assert_eq!(finish["output"], limits.to_string());
        Ok(())
    }

    #[tokio::test]
    async fn network_card_keeps_the_http_filter_out_of_the_progress_title() -> Result<()> {
        let args = json!({"surface":"browser","action":"network","tab":"site","status":404});
        let (start, _) = tool_card("screen", args, json!({"ok":true,"requests":[]})).await?;
        assert_eq!(start["args"]["status"], 404);
        assert!(start["title"].is_null());
        Ok(())
    }

    #[tokio::test]
    async fn tool_card_keeps_one_copy_of_a_command_and_its_preview() -> Result<()> {
        let args = json!({"op":"bash","command":"echo done"});
        let (start, finish) = tool_card("workspace", args, json!({"preview":"done"})).await?;
        assert_eq!(start["command"], "echo done");
        assert!(start.get("args").is_none());
        assert_eq!(finish["output"], "done");
        Ok(())
    }

    #[tokio::test]
    async fn tool_card_bounds_details_and_skips_encoded_media() -> Result<()> {
        let args = json!({"attachments":[{"data_base64":"AQ==","filename":"a.txt"}],
            "body":"🦀".repeat(5000), "items":vec!["a".repeat(1000); 30], "op":"send"});
        let result = json!({"image_base64":"Ag==","source_id":"image","text":"Ж\\\"\n".repeat(5000),
            "frames":[{"video_url":"data:video/mp4;base64,AQ==","timestamp_seconds":0}]});
        let (start, finish) = tool_card("gmail", args, result).await?;
        let args = &start["args"];
        assert_eq!(args["attachments"][0], json!({"filename":"a.txt"}));
        assert!(s(&args["body"]).ends_with('…'));
        assert_eq!(args["op"], "send");
        assert!(args.to_string().len() <= 8192);
        let output = s(&finish["output"]);
        assert!(!output.contains("image_base64") && output.contains("source_id"));
        assert!(!output.contains("video_url") && output.contains("timestamp_seconds"));
        assert!(output.len() <= 16384);
        let preview: Value = serde_json::from_str(output)?;
        assert!(s(&preview["text"]).ends_with('…'));
        Ok(())
    }

    #[test]
    fn browser_actions_read_differently_in_the_timeline() {
        let titles: std::collections::HashSet<_> = ["open", "click", "type", "read", "snapshot"]
            .map(|action| tools::title("screen", &json!({"surface":"browser","action":action})))
            .into();
        assert_eq!(titles.len(), 5);
    }
}
