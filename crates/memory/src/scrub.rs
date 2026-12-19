//! Strip obvious secrets before publication or model replay. This is a second
//! line of defense. Credentials must stay out of tool processes to begin with.

use std::{
    io::{Cursor, Read, Write},
    sync::LazyLock,
};

use anyhow::{Result, ensure};
use regex::bytes::Regex;
use serde_json::Value;

static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix-u)
      (?:
        (?:\bauthorization["']?[\x20\t]{0,16}[:=][\x20\t]{0,16}["']?
           (?:(?:bearer|basic)[\x20\t]{1,16})?|
           \b[a-z0-9_]{0,64}(?:api[_-]?key|password|secret|token)
           ["']?[\x20\t]{0,16}[:=][\x20\t]{0,16}["']?)
        (?P<value>[^\s"',;\}]{5,})
      )|
      \bbearer[\x20\t]{1,16}(?P<bearer>[a-z0-9._~+/-]{20,}={0,2})|
      \b(?:sk-[a-z0-9_-]{20,}|ya29\.[a-z0-9._-]{12,}|gh[pousr]_[a-z0-9]{20,}|
          github_pat_[a-z0-9_]{20,}|xox[baprs]-[a-z0-9-]{12,}|
          eyJ[a-z0-9_-]{12,}(?:\.[a-z0-9_-]+){0,2})|
      (?P<pem>-----BEGIN\ [A-Z0-9\ ]{0,32}PRIVATE\ KEY-----)
    "#,
    )
    .expect("valid credential patterns")
});
static PEM_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-----END [A-Z0-9 ]{0,32}PRIVATE KEY-----").unwrap());

/// Hold back the longest possible partial prefix between chunks.
const OVERLAP: usize = 512;
const REDACTED: &[u8] = b"[redacted]";

pub(super) fn copy(mut from: impl Read, mut to: impl Write) -> Result<bool> {
    let mut buf = Vec::new();
    let mut chunk = [0; 64 * 1024];
    let mut changed = false;
    let mut pem = false;
    loop {
        let count = from.read(&mut chunk)?;
        buf.extend_from_slice(&chunk[..count]);
        let end = if count == 0 {
            buf.len()
        } else {
            buf.len().saturating_sub(OVERLAP)
        };
        let mut offset = 0;
        while offset < end {
            if pem {
                let Some(marker) = PEM_END.find_at(&buf, offset) else {
                    offset = end;
                    break;
                };
                offset = marker.end();
                pem = false;
                continue;
            }
            let Some(caps) = SECRET.captures_at(&buf, offset) else {
                to.write_all(&buf[offset..end])?;
                offset = end;
                break;
            };
            let found = caps.get(0).unwrap();
            if found.start() >= end {
                to.write_all(&buf[offset..end])?;
                offset = end;
                break;
            }
            if found.end() == buf.len() && count != 0 {
                to.write_all(&buf[offset..found.start()])?;
                offset = found.start();
                break;
            }
            let secret = caps
                .name("value")
                .or_else(|| caps.name("bearer"))
                .unwrap_or(found);
            to.write_all(&buf[offset..secret.start()])?;
            to.write_all(REDACTED)?;
            changed = true;
            pem = caps.name("pem").is_some();
            offset = found.end();
        }
        buf.drain(..offset);
        if count == 0 {
            break;
        }
        ensure!(
            buf.len() < 1024 * 1024,
            "An oversized credential could not be redacted safely."
        );
    }
    Ok(changed)
}

pub fn redact(text: &str) -> String {
    let mut bytes = Vec::new();
    match copy(Cursor::new(text), &mut bytes) {
        Ok(_) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => "[redacted]".into(),
    }
}

pub(super) fn item(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(item),
        Value::Object(object) => {
            for (k, v) in object {
                match k.to_ascii_lowercase().as_str() {
                    // Opaque protocol fields must round-trip exactly.
                    "encrypted_content" | "id" | "call_id" => {}
                    "password" | "api_key" | "client_secret" | "access_token" | "id_token"
                    | "refresh_token" | "authorization" | "cookie" => {
                        *v = Value::String("[redacted]".into());
                    }
                    _ => item(v),
                }
            }
        }
        Value::String(s) if s.len() >= 8 && !s.starts_with("data:image/") => *s = redact(s),
        _ => {}
    }
}
