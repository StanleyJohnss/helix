//! Inference is for sorting, SQL affinity and profiles. The viewer gets the
//! source spelling, even for numbers and dates.
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use std::collections::{HashMap, HashSet};

pub fn unique(columns: &mut [String]) {
    let mut seen = HashSet::new();
    let mut duplicates = HashMap::new();
    for (i, column) in columns.iter_mut().enumerate() {
        if column.trim().is_empty() {
            *column = format!("Column {}", i + 1);
        }
        if !seen.insert(column.to_ascii_lowercase()) {
            let base = column.clone();
            let suffix = duplicates
                .entry(base.to_ascii_lowercase())
                .or_insert(2usize);
            while !seen.insert(format!("{base} {suffix}").to_ascii_lowercase()) {
                *suffix += 1;
            }
            *column = format!("{base} {suffix}");
            *suffix += 1;
        }
    }
}

pub fn infer(value: &str) -> &'static str {
    if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
        return "boolean";
    }
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits
        .as_bytes()
        .first()
        .is_none_or(|b| !b.is_ascii_digit())
    {
        return "text";
    }
    if value.as_bytes().get(4) == Some(&b'-') {
        if value.len() == 10 && date(value).is_some() {
            return "date";
        }
        if datetime(value).is_some() {
            return "datetime";
        }
    }
    if digits.as_bytes()[0] == b'0' && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
        return "text";
    }
    if value.parse::<i64>().is_ok() {
        "integer"
    } else if value.contains(['.', 'e', 'E']) && value.parse::<f64>().is_ok_and(f64::is_finite) {
        "number"
    } else {
        "text"
    }
}

pub fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

pub fn datetime(value: &str) -> Option<NaiveDateTime> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|t| t.naive_utc())
        .or_else(|| value.parse().ok())
        .or_else(|| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f").ok())
}

pub fn include(kind: &mut String, next: &str) {
    if kind == next || next.is_empty() {
        return;
    }
    let merged = match (kind.as_str(), next) {
        ("", t) => t,
        ("integer", "number") | ("number", "integer") => "number",
        ("date", "datetime") | ("datetime", "date") => "datetime",
        _ => "text",
    };
    kind.clear();
    kind.push_str(merged);
}

pub fn finish(types: &mut [String]) {
    for kind in types {
        if kind.is_empty() {
            *kind = "text".into();
        }
    }
}
