//! Native app-server `turn/start` inputs, never tool results or text data URLs.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Blocking preparation for named local files. Images and audio are sent
/// whole. For short videos use start=0, end=None (through EOF), fps=2.
/// Longer videos may need an explicit interval or lower sampling rate to fit
/// the decoder and model limits. Never shorten a request to make it fit.
pub fn media_parts(
    video_helper: &Path,
    path: &Path,
    start: f64,
    end: Option<f64>,
    fps: f64,
) -> Result<Vec<Value>> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (kind, format) = match extension.to_ascii_lowercase().as_str() {
        "mp4" | "mov" | "m4v" => return video_parts(video_helper, path, start, end, fps),
        "png" => ("image", "png"),
        "jpg" | "jpeg" => ("image", "jpeg"),
        "webp" => ("image", "webp"),
        "gif" => ("image", "gif"),
        "wav" => ("audio", "wav"),
        "mp3" => ("audio", "mpeg"),
        "m4a" => ("audio", "mp4"),
        "ogg" => ("audio", "ogg"),
        _ => bail!("Expected a PNG, JPEG, WebP, GIF, WAV, MP3, M4A, OGG, MP4, MOV or M4V file."),
    };
    ensure!(
        start == 0.0 && end.is_none(),
        "Time ranges apply only to video."
    );
    let bytes = fs::read(path).with_context(|| format!("Could not read {}", path.display()))?;
    ensure!(!bytes.is_empty(), "The media file is empty.");
    let mut url = format!("data:{kind}/{format};base64,");
    if kind == "audio" {
        ensure!(
            url.len() + bytes.len().div_ceil(3) * 4 <= 50 * 1024 * 1024,
            "Inline audio exceeds 50 MiB after encoding. Attach a shorter clip."
        );
    }
    STANDARD.encode_string(bytes, &mut url);
    Ok(vec![part(kind, Value::String(url))])
}

fn part(kind: &str, url: Value) -> Value {
    let mut item = json!({"type":kind});
    item["url"] = url;
    item
}

fn video_parts(
    helper: &Path,
    path: &Path,
    start: f64,
    end: Option<f64>,
    fps: f64,
) -> Result<Vec<Value>> {
    ensure!(
        fps.is_finite() && fps > 0.0,
        "Expected a positive frame rate."
    );
    let metadata = decode(helper, path, json!({"type":"video_metadata_call"}))?;
    let duration = metadata["duration_seconds"]
        .as_f64()
        .context("Missing video duration.")?;
    let has_audio = metadata["has_audio"]
        .as_bool()
        .context("Missing audio track information.")?;
    // helix-video itself clamps the right edge. Reject out-of-range requests
    // here so the caller knows which portion of the source was actually read.
    let end = end.unwrap_or(duration);
    ensure!(
        start >= 0.0 && start < end && end <= duration,
        "Choose a time range within the {duration} second video."
    );
    let clip = decode(
        helper,
        path,
        json!({
            "type":"video_read_call", "start_seconds":start, "end_seconds":end,
            "modalities":["frames","audio"], "frames":{"fps":fps}
        }),
    )?;
    clip_parts(clip, start, end, has_audio)
}

fn clip_parts(mut clip: Value, start: f64, end: f64, has_audio: bool) -> Result<Vec<Value>> {
    ensure!(
        has_audio == clip["audio"].is_object(),
        "Decoded audio does not match the video metadata."
    );
    let frames = clip
        .get_mut("frames")
        .and_then(Value::as_array_mut)
        .filter(|v| !v.is_empty())
        .context("Missing video frames.")?;
    // The decoder may seek to a nearby frame or skip duplicate samples.
    // Keep the real times in one ordered legend even if text parts coalesce.
    let mut times = Vec::with_capacity(frames.len());
    let mut parts = Vec::with_capacity(frames.len() + 2);
    parts.push(json!({"type":"text","text_elements":[]}));
    for frame in frames {
        let time = frame["timestamp_seconds"]
            .as_f64()
            .context("Missing frame timestamp.")?;
        times.push(time.to_string());
        ensure!(
            frame["image_url"]
                .as_str()
                .is_some_and(|url| url.starts_with("data:image/jpeg;base64,")),
            "Missing frame image."
        );
        parts.push(part("image", frame["image_url"].take()));
    }
    let sound = if has_audio {
        let audio = &mut clip["audio"];
        let offset = audio["start_seconds"]
            .as_f64()
            .context("Missing soundtrack timestamp.")?;
        ensure!(
            audio["audio_url"]
                .as_str()
                .is_some_and(|url| url.starts_with("data:audio/wav;base64,")),
            "Missing video soundtrack."
        );
        parts.push(part("audio", audio["audio_url"].take()));
        format!("Audio starts at {offset} s.")
    } else {
        "No audio track.".to_owned()
    };
    parts[0]["text"] = Value::String(format!(
        "Video [{start}, {end}) s. Frame times in order (s): {}. {sound}",
        times.join(", ")
    ));
    Ok(parts)
}

fn decode(helper: &Path, path: &Path, request: Value) -> Result<Value> {
    let mut child = Command::new(helper)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Could not start {}", helper.display()))?;
    let sent = child
        .stdin
        .take()
        .context("Missing decoder input.")?
        .write_all(request.to_string().as_bytes());
    let output = child.wait_with_output()?;
    sent.context("Could not send request to helix-video.")?;
    ensure!(
        output.status.success(),
        "helix-video failed: {}",
        output.status
    );
    let result: Value =
        serde_json::from_slice(&output.stdout).context("Invalid helix-video response.")?;
    if let Some(message) = result.as_str() {
        bail!("{message}");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_keeps_media_out_of_text_and_uses_actual_sample_times() -> Result<()> {
        let image = "data:image/jpeg;base64,QQ==";
        let audio = "data:audio/wav;base64,Qg==";
        let decoded = json!({
            "frames":[{"timestamp_seconds":1.28, "image_url":image}],
            "audio":{"start_seconds":1.25, "audio_url":audio}
        });
        let parts = clip_parts(decoded, 1.25, 1.5, true)?;
        assert_eq!(
            parts,
            [
                json!({"type":"text", "text_elements":[],
                "text":"Video [1.25, 1.5) s. Frame times in order (s): 1.28. Audio starts at 1.25 s."}),
                json!({"type":"image", "url":image}),
                json!({"type":"audio", "url":audio}),
            ]
        );
        Ok(())
    }
}
