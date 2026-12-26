//! Flatten nested objects without confusing a literal dot with a path.
//! Keep arrays as JSON and retain malformed records alongside valid ones.
use serde_json::Value;

fn flatten(path: String, value: Value, emit: &mut impl FnMut(String, Option<String>)) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, v) in map {
                let key = key.replace('\\', "\\\\").replace('.', "\\.");
                let key = if key.is_empty() { "\\0" } else { &key };
                let name = if path.is_empty() {
                    key.to_owned()
                } else {
                    format!("{path}.{key}")
                };
                flatten(name, v, emit);
            }
        }
        value => {
            let key = if path.is_empty() {
                "value".into()
            } else {
                path
            };
            let cell = match value {
                Value::Null => None,
                Value::String(s) => Some(s),
                other => Some(other.to_string()),
            };
            emit(key, cell);
        }
    }
}

pub(super) fn fields(line: &str, log: bool, mut emit: impl FnMut(String, Option<String>)) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() && !log {
        return true;
    }
    if (!log || trimmed.starts_with('{'))
        && let Ok(value) = serde_json::from_str(trimmed)
    {
        flatten(String::new(), value, &mut emit);
        return true;
    }
    if !log {
        emit("Unparsed line".into(), Some(line.to_owned()));
        return false;
    }
    // Individual attributes are searchable, with the original log line intact.
    emit("Line".into(), Some(line.to_owned()));
    let mut rest = trimmed;
    let mut parts = trimmed.split_whitespace();
    if let Some(first) = parts.next()
        && first.as_bytes().get(4) == Some(&b'-')
        && first.as_bytes().get(7) == Some(&b'-')
    {
        let mut stamp = first.trim_matches(['[', ']']).to_owned();
        if stamp.len() == 10
            && let Some(time) = parts.next().filter(|s| s.contains(':'))
        {
            stamp.push(' ');
            stamp.push_str(time);
        }
        emit("Time".into(), Some(stamp));
    }
    for word in trimmed.split_whitespace().take(4) {
        let level = word.trim_matches(['[', ']', ':']);
        if [
            "TRACE", "DEBUG", "INFO", "WARN", "WARNING", "ERROR", "FATAL", "CRITICAL",
        ]
        .iter()
        .any(|s| level.eq_ignore_ascii_case(s))
        {
            emit("Level".into(), Some(level.to_ascii_uppercase()));
            break;
        }
    }
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq]
            .split_whitespace()
            .next_back()
            .unwrap_or_default();
        rest = &rest[eq + 1..];
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || "_.-".contains(c))
        {
            continue;
        }
        let (value, tail) = if let Some(quoted) = rest.strip_prefix('"') {
            let mut escaped = false;
            let end = quoted
                .char_indices()
                .find_map(|(i, c)| {
                    if c == '"' && !escaped {
                        return Some(i);
                    }
                    escaped = c == '\\' && !escaped;
                    None
                })
                .unwrap_or(quoted.len());
            (&quoted[..end], quoted.get(end + 1..).unwrap_or(""))
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        emit(format!("Fields.{key}"), Some(value.to_owned()));
        rest = tail;
    }
    true
}
