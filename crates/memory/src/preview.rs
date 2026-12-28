//! Select complete lines as the command transcript is archived. Keep the
//! selection with the result so a later prompt cannot rewrite an older one.
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet, VecDeque},
    fmt::Write as _,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

use anyhow::Result;

use super::{FileSlot, PreparedFile, snapshot_file};

pub(super) const PREVIEW_BYTES: usize = 8192;

impl FileSlot {
    /// Smaller transcripts keep the ordinary preview even for repeated lines.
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

/// Numbered blocks stay small enough to keep several independent results.
/// Each end gets at least one block before competing for the middle.
const BLOCK: usize = 1024;
const HEADER: &str = "[Selected lines. Use memory read with source_id for the original.]\n";

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    #[default]
    Plain,
    Match,
    Code,
    MatchedCode,
    Change,
    Diagnostic,
    Edge,
}

#[derive(Default)]
struct Section {
    first: usize,
    last: usize,
    text: String,
    rank: Rank,
    hunk: bool,
    heading: bool,
    blank: bool,
}

impl Section {
    fn starts_new(&self, line: &str, gap: bool, code: bool, diagnostic: bool) -> bool {
        if self.text.is_empty() {
            return false;
        }
        if gap || self.text.len() + line.len() > BLOCK {
            return true;
        }
        // A context line can itself look like a declaration or an error.
        if self.hunk {
            return !line.starts_with([' ', '+', '-', '\\']);
        }
        self.blank
            || code
            // A heading often carries the ticket, file or test suite that
            // identifies the following measurements. Rank them together.
            || diagnostic && !self.heading && self.rank != Rank::Diagnostic && !line.starts_with(char::is_whitespace)
    }

    // Reserve a gap marker even when this block could eventually be adjacent.
    fn cost(&self) -> usize {
        self.text.len() + 40
    }
}

#[derive(Default)]
struct Selection {
    head_bytes: usize,
    tail: VecDeque<Section>,
    tail_bytes: usize,
    ranked: BTreeMap<(Rank, Reverse<usize>), Section>,
    bytes: usize,
    discarded: bool,
}

impl Selection {
    fn push(&mut self, mut section: Section) {
        if self.head_bytes < BLOCK {
            self.head_bytes += section.text.len();
            section.rank = Rank::Edge;
            self.keep(section);
            return;
        }
        self.tail_bytes += section.text.len();
        self.tail.push_back(section);
        while let Some(first) = self.tail.front()
            && self.tail_bytes - first.text.len() >= BLOCK
            && let Some(block) = self.tail.pop_front()
        {
            self.tail_bytes -= block.text.len();
            self.keep(block);
        }
    }

    // Evict the lowest rank first. For tied blocks the first wins because
    // the moving tail already preserves the newest output.
    fn keep(&mut self, section: Section) {
        self.bytes += section.cost();
        self.ranked
            .insert((section.rank, Reverse(section.first)), section);
        while self.bytes + HEADER.len() > PREVIEW_BYTES
            && let Some((_, removed)) = self.ranked.pop_first()
        {
            self.bytes -= removed.cost();
            self.discarded = true;
        }
    }

    fn render(mut self, original: usize, lines: usize) -> Option<String> {
        while let Some(mut section) = self.tail.pop_front() {
            section.rank = Rank::Edge;
            self.keep(section);
        }
        // A fitting transcript may lose duplicates only. Never drop a unique
        // line just to pay for line numbers or to highlight a prompt match.
        if original <= PREVIEW_BYTES && self.discarded {
            return None;
        }
        // Without a useful middle block, keep the full ordinary head and tail.
        if self.discarded
            && self
                .ranked
                .values()
                .all(|block| matches!(block.rank, Rank::Plain | Rank::Edge))
        {
            return None;
        }
        let mut blocks: Vec<_> = self.ranked.into_values().collect();
        blocks.sort_unstable_by_key(|block| block.first);
        if blocks.first()?.first != 1 || blocks.last()?.last != lines {
            return None;
        }
        let mut text = String::from(HEADER);
        let mut last = 0;
        for block in blocks {
            if block.first > last + 1 {
                writeln!(text, "[lines {}-{} omitted]", last + 1, block.first - 1).ok()?;
            }
            text.push_str(&block.text);
            last = block.last;
        }
        (text.len() <= PREVIEW_BYTES && (original > PREVIEW_BYTES || text.len() + 512 <= original))
            .then_some(text)
    }
}

fn starts_code(line: &str) -> bool {
    let text = line.trim_start();
    [
        "@@ ",
        "diff --git ",
        "fn ",
        "pub ",
        "struct ",
        "enum ",
        "impl ",
        "class ",
        "def ",
        "func ",
        "function ",
        "async ",
        "export ",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
}

fn select(
    source: &mut impl BufRead,
    out: &mut impl Write,
    prompt: &str,
) -> io::Result<Option<String>> {
    // Sample both ends so the command and the user's question each contribute.
    let terms: HashSet<_> = words(prompt)
        .take(16)
        .chain(words(prompt).rev().take(16))
        .collect();
    let mut selection = Selection::default();
    let mut section = Section::default();
    let mut previous = String::new();
    let mut streak = 0;
    let mut number = 0;
    let mut offset = 0;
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
        // Binary, invalid UTF-8 and oversized lines retain the ordinary preview.
        let Some(line) = std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| n < PREVIEW_BYTES && !s.contains('\0'))
        else {
            io::copy(source, out)?;
            return Ok(None);
        };
        offset += n;
        number += 1;
        let line = line.strip_suffix('\n').unwrap_or(line);
        if number > 1 && line == previous {
            streak += 1;
            if streak >= 8 {
                continue;
            }
        } else {
            streak = 1;
            previous.clear();
            previous.push_str(line);
        }

        let heading = line.trim_start().starts_with("=== ") || line.trim_start().starts_with("## ");
        let code = starts_code(line);
        let diagnostic = words(line)
            .any(|word| SIGNALS.iter().any(|s| word.eq_ignore_ascii_case(s)))
            || line.contains("Error:")
            || line.contains("Exception:")
            || line.contains(r#""ok":false"#)
            || line.contains(r#""ok": false"#);
        let gap = number > section.last + 1;
        if section.starts_new(line, gap, code || heading, diagnostic) {
            selection.push(std::mem::take(&mut section));
        }
        if section.text.is_empty() {
            section.first = number;
            section.hunk = line.starts_with("@@ ");
            section.heading = heading;
            if code || heading {
                section.rank = Rank::Code;
            }
        }
        if words(line).any(|word| terms.contains(word)) {
            section.rank = if section.rank == Rank::Code {
                Rank::MatchedCode
            } else {
                section.rank.max(Rank::Match)
            };
        }
        if gap {
            section.rank = section.rank.max(Rank::Change);
        }
        if diagnostic && !section.hunk {
            section.rank = Rank::Diagnostic;
        }
        section.blank = line.trim().is_empty();
        section.last = number;
        writeln!(section.text, "{number}: {line}").map_err(io::Error::other)?;
    }
    if offset < FileSlot::MIN_COMMAND_BYTES as usize {
        return Ok(None);
    }
    if number > section.last {
        selection.push(section);
        section = Section {
            first: number,
            last: number,
            text: format!("{number}: {previous}\n"),
            rank: Rank::Edge,
            ..Section::default()
        };
    }
    selection.push(section);
    Ok(selection.render(offset, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(text: &str) -> Option<String> {
        let mut archive = Vec::new();
        let selected = select(&mut text.as_bytes(), &mut archive, "inspect retryQueue").unwrap();
        assert_eq!(archive, text.as_bytes());
        selected
    }

    #[test]
    fn a_match_never_cuts_a_fitting_source_listing() {
        let mut text: String = (0..100)
            .map(|n| format!("let number{n} = {};\n", n + 1))
            .collect();
        text.push_str("fn retryQueue() {}\n");
        text.push_str(&text.replace("number", "second"));
        assert!(preview(&text).is_none());
        text.push_str(&" ".repeat(PREVIEW_BYTES - text.len()));
        assert!(preview(&text).is_none());
    }

    #[test]
    fn shortening_a_fitting_log_only_removes_long_duplicate_runs() {
        let text = format!(
            "{}unique checkpoint\n{}",
            "starting job\n".repeat(180),
            "still waiting\n".repeat(180)
        );
        let selected = preview(&text).unwrap();
        assert!(selected.contains("181: unique checkpoint"));
        assert!(selected.contains("361: still waiting"));
        assert!(selected.len() + 512 <= text.len());
    }

    #[test]
    fn a_report_heading_stays_with_its_diagnostic_when_the_prompt_changes() {
        let noise: String = (0..250)
            .map(|n| {
                format!(
                    "probe {n} route=/health/{} sample_ms={n} replicated=true\n",
                    n % 37
                )
            })
            .collect();
        let report = format!(
            "{noise}=== Current candidate RC-045 ===\nAcceptance tests failed: 1\np95_ms: 181\n{noise}"
        );
        let selected = preview(&report).unwrap();
        for expected in ["RC-045", "Acceptance tests failed: 1", "p95_ms: 181"] {
            assert!(selected.contains(expected), "lost {expected}");
        }
    }

    #[test]
    fn noisy_matches_leave_room_for_later_hunks_and_diagnostics() {
        let noise: String = (0..400)
            .map(|n| format!("processed retryQueue item {n}\n"))
            .collect();
        let text = format!(
            "begin
{noise}fn retryQueue() {{
    let count = 1;
    dispatch(count);
}}

{noise}@@ -20,2 +20,2 @@ retryQueue
 fn handler() {{
-old
+new
 unchanged

{noise}error[E0425]: missing variable
  --> src/lib.rs:12:4
   |
12 |     send(ticket);
   |          ^^^^^^ not found

{noise}test billing ... FAILED
thread 'billing' panicked at check.rs:9
assertion failed
  left: 10
 right: 20

{noise}end
"
        );
        let selected = preview(&text).unwrap();
        assert!(selected.len() <= PREVIEW_BYTES);
        for expected in [
            "1: begin",
            "fn retryQueue",
            "dispatch(count)",
            "@@ -20",
            "-old",
            "+new",
            " unchanged",
            "error[E0425]",
            "^^^^^^ not found",
            "test billing ... FAILED",
            "right: 20",
            ": end\n",
        ] {
            assert!(selected.contains(expected), "omitted {expected}");
        }
    }
}
