//! Stateless client-side reads. The provider only sees an archive ID, then
//! the requested frames and soundtrack. The original video stays on this Mac.
use crate::*;
use std::process::Stdio;
use tokio::{io::AsyncWriteExt, process::Command};

pub const READ: &str = "video_read_call";
pub const METADATA: &str = "video_metadata_call";

#[derive(Default)]
pub struct Attachments {
    audio: Vec<String>,
    video: Vec<String>,
}

impl Attachments {
    pub fn from_input(input: &[Value]) -> Self {
        let mut found = Self::default();
        for item in input.iter().filter(|item| item["role"] == "user") {
            let Some(parts) = item["content"].as_array() else {
                continue;
            };
            for pair in parts.windows(2) {
                let part = &pair[1];
                match s(&part["type"]) {
                    "input_video_reference" => found.video.push(s(&part["video_id"]).to_owned()),
                    "input_audio" => {
                        if let Some((_, id)) = s(&pair[0]["text"]).rsplit_once(", source ") {
                            found.audio.push(id.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
        found
    }

    pub fn has_video(&self) -> bool {
        !self.video.is_empty()
    }

    // An unsupported input would otherwise break every future message in
    // the chat. Revise only its replay selection, preserving the original.
    pub fn refused(
        self,
        db: &Connection,
        r: &Run,
        memory: &helix_memory::Memory<'_>,
        turn: &str,
        kind: &str,
    ) -> Result<bool> {
        let mut hide = Vec::new();
        if kind != "video" {
            hide.extend(self.audio);
        }
        if kind != "audio" {
            hide.extend(self.video);
        }
        if hide.is_empty() {
            return Ok(false);
        }
        r.check(db)?;
        memory.command(json!({"op":"edit","hide":hide}))?;
        let notice = match kind {
            "audio" => {
                "ChatGPT rejected native audio input. The recording remains in the local archive."
            }
            "video" => {
                "ChatGPT rejected native video input. Helix can still show individual frames without audio."
            }
            _ => {
                "ChatGPT rejected native media input. Helix can still show individual video frames without audio."
            }
        };
        event(
            db,
            &r.id,
            "status",
            notice,
            json!({"phase":"media_rejected","sources":hide}),
        )?;
        memory.signal(&format!("media_rejected:{turn}"), &json!({
            "event":"media_rejected", "sources":hide, "message":notice,
            "guidance":"Tell the owner what was unavailable. Do not claim to have heard audio. For video, use memory {op:'video',id} for metadata, then add start_seconds, end_seconds and fps for silent frames. Do not restore refused inputs unless asked to retry."
        }))?;
        Ok(true)
    }
}

pub async fn read(app: &App, r: &Run, call: &Value, cancel: &CancellationToken) -> Result<Value> {
    let id = required(call, "video_id")?;
    let plan = {
        let db = app.db.lock();
        r.check(&db)?;
        r.history(&db, &app.root).prepare_video(id)?
    };
    let token = cancel.child_token();
    let _guard = token.clone().drop_guard();
    let path =
        tokio::task::spawn_blocking(move || plan.video_path(|| token.is_cancelled())).await??;
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("Cancelled"),
        result = decode(&path, call) => result.context("Helix could not decode the archived video.")?,
    };
    r.check(&app.db.lock())?;
    if let Some(message) = result.as_str() {
        bail!("{message}");
    }
    ensure!(result.is_object(), "Missing video result.");
    Ok(result)
}

async fn decode(path: &Path, call: &Value) -> Result<Value> {
    let mut child = Command::new(std::env::current_exe()?.with_file_name("helix-video"))
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    child
        .stdin
        .take()
        .context("Missing decoder input")?
        .write_all(&serde_json::to_vec(call)?)
        .await?;
    let output = child.wait_with_output().await?;
    ensure!(output.status.success(), "Video decoder failed");
    Ok(serde_json::from_slice(&output.stdout)?)
}

// Recovery records store the same error envelopes as other tools. The native
// protocol instead requires a completed call with a short diagnostic string.
pub fn output(name: &str, call: &str, result: Value) -> Value {
    let mut item = json!({"type":format!("{name}_output"),"execution":"client","call_id":call});
    if name == READ {
        item["status"] = json!("completed");
    }
    item["output"] = match result["error"].as_str() {
        Some(message) => json!(clip(message, 1900)),
        None => result,
    };
    item
}

pub async fn frames(app: &App, r: &Run, args: &Value, cancel: &CancellationToken) -> Result<Value> {
    let id = required(args, "id")?;
    let call = if args["start_seconds"].is_null() && args["end_seconds"].is_null() {
        json!({"type":METADATA,"video_id":id})
    } else {
        json!({"type":READ,"video_id":id,"start_seconds":args["start_seconds"],
               "end_seconds":args["end_seconds"],"modalities":["frames"],
               "frames":{"fps":args["fps"].as_f64().unwrap_or(1.0)}})
    };
    read(app, r, &call, cancel).await
}

pub fn frame_parts(frames: &mut [Value]) -> Value {
    let mut parts = Vec::with_capacity(frames.len() * 2);
    for frame in frames {
        parts.push(json!({"type":"input_text","text":format!("Frame at {} seconds", frame["timestamp_seconds"])}));
        let mut image = json!({"type":"input_image"});
        image["image_url"] = frame["image_url"].take();
        parts.push(image);
    }
    Value::Array(parts)
}

#[cfg(test)]
#[tokio::test]
async fn refused_media_keeps_the_chat_usable_and_the_other_modality_intact() -> Result<()> {
    let (_tmp, app, r) = crate::tests::setup().await?;
    let audio = r.cwd.join("a.wav");
    let video = r.cwd.join("v.mp4");
    std::fs::write(&audio, b"RIFF....WAVE")?;
    std::fs::write(&video, b"....ftypisom")?;
    // Neither documents nor a selection may hide the media from the replacement.
    let (scan, report) = (r.cwd.join("scan.pdf"), r.cwd.join("report.docx"));
    std::fs::write(&scan, b"%PDF-1.4")?;
    let words = json!("many words ".repeat(400));
    let body = helix_documents::create(&report, &words, &|_| bail!("No images"))?;
    std::fs::write(&report, body)?;
    let list = json!([scan, report, audio, video]);
    let mut files = uploads::capture(&app.root, &r.cwd, uploads::load(&list))?;
    app.transaction(|db| {
        uploads::record(
            &r,
            db,
            &app.root,
            "media",
            "Keep this message.",
            &mut files,
            &[json!({"path":"/tmp/notes.md","quote":"A selected line."})],
        )?;
        let request = inference::request(&r, db, &app)?;
        let input = request["input"].as_array().unwrap();
        let attached = Attachments::from_input(input);
        let id = attached.video[0].clone();
        assert!(
            request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["type"] == "video_read")
        );
        assert!(attached.refused(db, &r, &r.context(db, &app.root)?, "one", "video")?);
        let reduced = inference::request(&r, db, &app)?;
        assert!(
            !reduced["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["type"] == "video_read")
        );
        let next = Attachments::from_input(reduced["input"].as_array().unwrap());
        assert!(!next.has_video() && next.audio.len() == 1);
        assert!(!next.refused(db, &r, &r.context(db, &app.root)?, "two", "video")?);
        assert!(reduced["input"].to_string().contains("Keep this message."));
        r.history(db, &app.root).prepare_video(&id)?;
        Ok(())
    })
}
