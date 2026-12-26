//! Inspect delimiters while indexing without allocating strings for each cell.
//! Decode quoted fields only for requested rows.
use crate::types;
use memchr::memchr;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

#[derive(Default)]
pub(super) struct Record {
    pub fields: usize,
    pub quoted: bool,
    pub dirty: bool,
}

impl Record {
    /// A physical line may continue a field from an earlier one.
    pub fn scan(&mut self, line: &[u8], delimiter: u8) {
        if !self.quoted {
            self.fields = 1;
        }
        if !self.quoted && !line.contains(&b'"') {
            self.fields += memchr::memchr_iter(delimiter, line).count();
            return;
        }
        let mut pos = 0;
        while pos < line.len() {
            if self.quoted || line[pos] == b'"' {
                if !self.quoted {
                    self.quoted = true;
                    pos += 1;
                }
                loop {
                    let Some(end) = memchr(b'"', &line[pos..]) else {
                        return;
                    };
                    pos += end + 1;
                    if line.get(pos) == Some(&b'"') {
                        pos += 1;
                    } else {
                        self.quoted = false;
                        self.dirty |= pos < line.len() && line[pos] != delimiter;
                        break;
                    }
                }
            }
            let Some(next) = memchr(delimiter, &line[pos..]) else {
                return;
            };
            pos += next + 1;
            self.fields += 1;
        }
    }
}

pub(super) fn delimiter(sample: &[u8], tsv: bool) -> u8 {
    let candidates = if tsv { *b"\t,;|" } else { *b",\t;|" };
    let mut winner = (0usize, 0usize, candidates[0]);
    for c in candidates {
        let mut record = Record::default();
        let mut counts = HashMap::new();
        for line in sample
            .split(|b| matches!(b, b'\r' | b'\n'))
            .filter(|s| !s.is_empty())
            .take(64)
        {
            record.scan(line, c);
            if !record.quoted {
                if !record.dirty && record.fields > 1 {
                    let count = counts.entry(record.fields).or_insert(0);
                    *count += 1;
                    if (*count, record.fields) > (winner.0, winner.1) {
                        winner = (*count, record.fields, c);
                    }
                }
                record = Record::default();
            }
        }
    }
    winner.2
}

/// The first row must look like labels, without a duplicate or numeric data.
/// Ambiguous all-text files can override this choice in the viewer.
pub(super) fn is_header(first: &[Option<String>]) -> bool {
    let mut seen = HashSet::new();
    first.iter().flatten().all(|value| {
        let value = value.trim();
        types::infer(value) == "text"
            && value.chars().any(char::is_alphabetic)
            && !value.contains(['\r', '\n'])
            && seen.insert(value.to_ascii_lowercase())
    }) && !seen.is_empty()
}

pub(super) fn fields<'a>(
    line: &'a str,
    delimiter: u8,
    mut emit: impl FnMut(usize, Option<Cow<'a, str>>),
) {
    let bytes = line.as_bytes();
    let mut start = 0;
    let mut col = 0;
    loop {
        let mut pos = start;
        let mut quoted = false;
        let mut escaped = false;
        if bytes.get(start) == Some(&b'"') {
            pos += 1;
            while let Some(end) = memchr(b'"', &bytes[pos..]) {
                pos += end + 1;
                if bytes.get(pos) == Some(&b'"') {
                    pos += 1;
                    escaped = true;
                } else {
                    quoted = pos == bytes.len() || bytes[pos] == delimiter;
                    break;
                }
            }
        }
        if !quoted {
            pos = memchr(delimiter, &bytes[start..]).map_or(bytes.len(), |n| start + n);
        }
        let value = if quoted {
            let value = &line[start + 1..pos - 1];
            Some(if escaped {
                Cow::Owned(value.replace("\"\"", "\""))
            } else {
                Cow::Borrowed(value)
            })
        } else {
            (start != pos).then_some(Cow::Borrowed(&line[start..pos]))
        };
        emit(col, value);
        col += 1;
        if pos == bytes.len() {
            break;
        }
        start = pos + 1;
    }
}
