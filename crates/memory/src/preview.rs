//! Select complete lines as the command transcript is archived. Keep the
//! selection with the result so a later prompt cannot rewrite an older one.
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fmt::Write as _,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

use anyhow::Result;

use super::{FileSlot, PreparedFile, snapshot_file};

const EDGE: usize = 8;
pub(super) const PREVIEW_BYTES: usize = 8192;

impl FileSlot {
    /// Shorter output already fits comfortably in the ordinary preview.
    pub const MIN_COMMAND_BYTES: u64 = 2048;

    /// The ordinary preview remains available on the returned file. No
    /// selection means the caller should use it for the model as well.
    pub fn copy_command(self, path: &Path, prompt: &str) -> Result<(PreparedFile, Option<String>)> {
        let mut selected = None;
        let file = self.write(|writer| {
            let mut source = BufReader::new(snapshot_file(path)?);
            let mut out = BufWriter::with_capacity(64 * 1024, writer);
            selected = select(&mut source, &mut out, prompt)?;
            out.flush()?;
            Ok(())
        })?;
        Ok((file, selected))
    }
}

fn words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| word.len() >= 5)
}

const SIGNALS: &[&str] = &[
    "error",
    "warning",
    "failed",
    "fatal",
    "panic",
    "panicked",
    "exception",
    "traceback",
    "denied",
    "timeout",
    "exit_code",
];

fn select(
    source: &mut impl BufRead,
    out: &mut impl Write,
    prompt: &str,
) -> io::Result<Option<String>> {
    // Sample both ends so the command and the user's question each contribute.
    let mut terms: HashSet<_> = words(prompt)
        .take(16)
        .chain(words(prompt).rev().take(16))
        .collect();
    let mut after_match = false;
    let mut kept = BTreeMap::new();
    let mut recent = VecDeque::<(usize, String)>::new();
    let mut repeats = 0;
    let mut streak = 0;
    let mut changes = 0;
    let mut number = 0;
    let mut offset = 0;
    let mut middle_hit = None;
    let mut kept_bytes = 0;
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let n = source
            .take(PREVIEW_BYTES as u64)
            .read_until(b'\n', &mut bytes)?;
        if n == 0 {
            break;
        }
        out.write_all(&bytes)?;
        // A binary, non-UTF8 or oversized line gets the existing preview.
        // Continue archiving without buffering an unbounded line.
        let Some(line) = std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| n < PREVIEW_BYTES && !s.contains('\0'))
        else {
            io::copy(source, out)?;
            return Ok(None);
        };
        number += 1;
        let line = line.strip_suffix('\n').unwrap_or(line);
        let repeated = recent.back().is_some_and(|(_, last)| last == line);
        let mut hit = false;
        if repeated {
            repeats += 1;
            streak += 1;
        } else {
            // A single different line after a long run can be the whole result.
            if streak >= EDGE && changes < EDGE {
                changes += 1;
                hit = true;
            }
            streak = 0;
            // A successful wrapper may report multiple failed subprocesses.
            // Include each diagnostic, even when its keyword has appeared before.
            for word in words(line) {
                hit |= terms.remove(word)
                    || SIGNALS
                        .iter()
                        .any(|signal| word.eq_ignore_ascii_case(signal));
            }
            hit |= line.contains("Error:")
                || line.contains("Exception:")
                || line.contains(r#""ok":false"#)
                || line.contains(r#""ok": false"#);
        }
        if hit && number > EDGE {
            middle_hit.get_or_insert(number);
        }
        offset += n;
        if number <= EDGE || hit || after_match {
            if hit && let Some((n, prior)) = recent.back() {
                kept.entry(*n).or_insert_with(|| {
                    kept_bytes += prior.len() + 1;
                    prior.clone()
                });
            }
            kept_bytes += n;
            if kept_bytes >= PREVIEW_BYTES {
                io::copy(source, out)?;
                return Ok(None);
            }
            kept.insert(number, line.to_owned());
        }
        after_match = hit;
        let mut text = if recent.len() == EDGE
            && let Some((_, text)) = recent.pop_front()
        {
            text
        } else {
            String::new()
        };
        text.clear();
        text.push_str(line);
        recent.push_back((number, text));
    }

    // For results that already fit, shorten only repetitive or focused output.
    // For larger results, even the edges alone can replace an 8 KiB preview.
    if offset < FileSlot::MIN_COMMAND_BYTES as usize
        || (offset <= PREVIEW_BYTES
            && repeats * 3 < number
            && middle_hit.is_none_or(|line| number - line < EDGE))
    {
        return Ok(None);
    }
    kept.extend(recent);
    Ok(render(&kept, number).filter(|text| text.len() + 512 <= offset.min(PREVIEW_BYTES)))
}

fn render(kept: &BTreeMap<usize, String>, total: usize) -> Option<String> {
    let mut selected =
        String::from("[Selected lines. Use memory read with source_id for the original.]\n");
    let mut last = 0;
    let mut previous = None;
    for (&number, line) in kept {
        if previous == Some(line) && number < total {
            continue;
        }
        if number > last + 1 {
            writeln!(selected, "[lines {}-{} omitted]", last + 1, number - 1).ok()?;
        }
        writeln!(selected, "{number}: {line}").ok()?;
        if selected.len() >= PREVIEW_BYTES {
            return None;
        }
        last = number;
        previous = Some(line);
    }
    Some(selected)
}
