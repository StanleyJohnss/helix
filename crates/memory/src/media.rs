//! Service-generated media parts for the stateless Responses input.
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

/// Use container signatures, including the major brand for ISO media. An
/// extension alone can't distinguish audio from video or validate a snapshot.
pub fn mime(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        b if b.starts_with(b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        b if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") => Some("image/gif"),
        b if b.starts_with(b"RIFF") => match b.get(8..12)? {
            b"WEBP" => Some("image/webp"),
            b"WAVE" => Some("audio/wav"),
            _ => None,
        },
        [b'I', b'D', b'3', 2..=4, ..] => Some("audio/mpeg"),
        // MPEG audio frame sync with a valid version, Layer III and sample rate.
        [0xff, 0xe2 | 0xe3 | 0xf2 | 0xf3 | 0xfa | 0xfb, rate, _, ..]
            if rate & 0x0c != 0x0c && rate & 0xf0 != 0xf0 =>
        {
            Some("audio/mpeg")
        }
        b if b.starts_with(b"OggS\0") => Some("audio/ogg"),
        [0x1a, 0x45, 0xdf, 0xa3, ..] => {
            // WebM shares its header with Matroska. Inspect the track codec
            // identifiers so a video with an audio track isn't sent as audio.
            let header = &bytes[..bytes.len().min(64 * 1024)];
            let has = |id: &[u8]| header.windows(id.len()).any(|w| w == id);
            (has(b"webm")
                && !has(b"V_VP8")
                && !has(b"V_VP9")
                && !has(b"V_AV1")
                && (has(b"A_OPUS") || has(b"A_VORBIS")))
            .then_some("audio/webm")
        }
        b if b.get(4..8) == Some(b"ftyp") => match b.get(8..12)? {
            b"M4A " | b"M4B " => Some("audio/mp4"),
            b"qt  " => Some("video/quicktime"),
            b"isom" | b"mp41" | b"mp42" | b"M4V " | b"avc1" | [b'i', b's', b'o', b'2'..=b'9'] => {
                Some("video/mp4")
            }
            _ => None,
        },
        _ => None,
    }
}

pub fn label(mime: &str) -> &'static str {
    match mime.split_once('/').map(|(kind, _)| kind) {
        Some("image") => "Image",
        Some("audio") => "Audio",
        Some("video") => "Video",
        _ => "Attachment",
    }
}

/// Check the full inline URL before a queued attachment enters the inbox.
pub fn check_audio(mime: &str, bytes: usize) -> Result<()> {
    let prefix = format!("data:{mime};base64,");
    ensure!(
        base64::encoded_len(bytes, true)
            .and_then(|size| size.checked_add(prefix.len()))
            .is_some_and(|size| size <= 50 * 1024 * 1024),
        "Inline audio exceeds 50 MiB after encoding. Attach a shorter clip."
    );
    Ok(())
}

pub fn part(mime: &str, bytes: &[u8], source: &str) -> Result<Value> {
    let (kind, field) = match label(mime) {
        "Video" => {
            return Ok(json!({
                "type":"input_video_reference","execution":"client","video_id":source
            }));
        }
        "Audio" => {
            check_audio(mime, bytes.len())?;
            ("input_audio", "audio_url")
        }
        "Image" => ("input_image", "image_url"),
        _ => bail!("Unsupported media type."),
    };
    let mut url = format!("data:{mime};base64,");
    url.reserve_exact(bytes.len().div_ceil(3) * 4);
    STANDARD.encode_string(bytes, &mut url);
    let mut part = json!({"type":kind});
    part[field] = Value::String(url);
    Ok(part)
}

pub(super) fn part_label(part: &Value, source: &str) -> Option<&'static str> {
    match part["type"].as_str()? {
        "input_image" if part["image_url"].as_str()?.starts_with("data:image/") => Some("Image"),
        "input_audio" if part["audio_url"].as_str()?.starts_with("data:audio/") => Some("Audio"),
        "input_video_reference" if part["execution"] == "client" && part["video_id"] == source => {
            Some("Video")
        }
        _ => None,
    }
}
