//! Text files stay on disk. Index record boundaries in one pass, then read
//! contiguous byte windows with positional I/O, even for quoted multiline CSV.
mod delimited;
mod structured;

use crate::{Row, Schema, check, index, types};
use anyhow::{Result, ensure};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1251, WINDOWS_1252};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Read, Write},
    os::unix::fs::FileExt,
    path::Path,
};
use tokio_util::sync::CancellationToken;

const CHUNK: usize = 256 << 10;
const SAMPLE_ROWS: usize = 256;

enum Parser {
    Delimited(u8),
    Structured {
        log: bool,
        names: HashMap<String, usize>,
    },
    Results,
}

pub struct Text {
    file: File,
    positions: index::Index,
    skip: usize,
    parser: Parser,
    encoding: &'static Encoding,
}

impl Text {
    pub fn open(
        path: &Path,
        format: &str,
        header: Option<bool>,
        preview: Option<usize>,
        cancel: &CancellationToken,
    ) -> Result<(Self, Schema)> {
        let (file, encoding, start, shortened) = source(path, preview.is_some(), cancel)?;
        let mut schema = Schema {
            table: "data".into(),
            tables: vec!["data".into()],
            ..Schema::default()
        };
        let mut positions = index::Builder::default();
        let end = file.metadata()?.len();
        let enough = |count| preview.is_some_and(|n| count > n.max(SAMPLE_ROWS));
        let (parser, stop) = if matches!(format, "csv" | "tsv") {
            let mut sample = vec![0; (end - start).min(64 << 10) as usize];
            file.read_exact_at(&mut sample, start)?;
            let delimiter = delimited::delimiter(&sample, format == "tsv");
            let mut record = delimited::Record::default();
            let mut beginning = start;
            let mut dirty = 0;
            let mut width = 0;
            let mut ragged = 0;
            let mut first = None;
            let mut add = |pos, columns| -> Result<bool> {
                width = width.max(columns);
                ragged += usize::from(*first.get_or_insert(columns) != columns);
                positions.push(pos)?;
                Ok(enough(positions.len()))
            };
            let mut replay_end = None;
            let mut stop = lines(&file, start, end, cancel, |pos, line| {
                if !record.quoted {
                    beginning = pos;
                }
                record.scan(line, delimiter);
                if record.dirty && beginning < pos {
                    // A "closing" quote in the middle of another row was not a
                    // closing quote. Replay the suspect region one line at a time.
                    dirty += 1;
                    let mut full = false;
                    let until = lines(&file, beginning, pos, cancel, |offset, raw| {
                        let columns = memchr::memchr_iter(delimiter, raw).count() + 1;
                        full = add(offset, columns)?;
                        Ok(full)
                    })?;
                    if full {
                        // The preview filled during replay. Using the outer
                        // offset would append skipped lines to its last row.
                        replay_end = Some(until);
                        return Ok(true);
                    }
                    beginning = pos;
                    record = delimited::Record::default();
                    record.scan(line, delimiter);
                }
                if record.quoted {
                    return Ok(false);
                }
                if record.dirty {
                    dirty += 1;
                    // The decoder treats a misplaced closing quote as literal.
                    // Count separators in that field too, or the last cell vanishes.
                    let line = encoding.decode_without_bom_handling(line).0;
                    delimited::fields(&line, delimiter, |i, _| record.fields = i + 1);
                }
                let done = add(beginning, record.fields)?;
                record = delimited::Record::default();
                Ok(done)
            })?;
            if let Some(until) = replay_end {
                stop = until;
            } else if record.quoted {
                dirty += 1;
                // An unmatched opening quote must not swallow the rest of a
                // large file or make the reader buffer it as a single cell.
                stop = lines(&file, beginning, end, cancel, |offset, raw| {
                    add(offset, memchr::memchr_iter(delimiter, raw).count() + 1)
                })?;
            }
            if dirty != 0 {
                schema.warnings.push(format!(
                    "Found {dirty} malformed quoted records. Check the original lines."
                ));
            }
            if ragged != 0 {
                schema.warnings.push(format!(
                    "{ragged} rows differ in width from the first row. Missing fields are null."
                ));
            }
            schema.columns.resize(width, String::new());
            (Parser::Delimited(delimiter), stop)
        } else {
            let mut invalid = 0;
            let mut names = HashMap::new();
            let log = format == "log";
            let stop = lines(&file, start, end, cancel, |pos, raw| {
                let line = encoding.decode_without_bom_handling(raw).0;
                let parsed = structured::fields(&line, log, |key, cell| {
                    let id = *names.entry(key.clone()).or_insert_with(|| {
                        schema.columns.push(key);
                        schema.types.push(String::new());
                        schema.columns.len() - 1
                    });
                    if let Some(value) = cell
                        && schema.types[id] != "text"
                    {
                        types::include(&mut schema.types[id], types::infer(&value));
                    }
                });
                invalid += usize::from(!parsed);
                positions.push(pos)?;
                Ok(enough(positions.len()))
            })?;
            if invalid != 0 {
                schema.warnings.push(format!(
                    "{invalid} lines are not valid JSON. See Unparsed line."
                ));
            }
            (Parser::Structured { log, names }, stop)
        };
        schema.partial = stop < end || shortened;
        schema.total = positions.len();
        positions.push(stop)?;
        let mut text = Self {
            file,
            positions: positions.finish()?,
            skip: 0,
            parser,
            encoding,
        };
        if let Parser::Delimited(delimiter) = text.parser {
            // A single very wide, malformed record must not cause a dense
            // sample of SAMPLE_ROWS × that width. Infer from actual fields.
            let mut has_header = false;
            schema.types.resize(schema.columns.len(), String::new());
            text.visit(0, schema.total.min(SAMPLE_ROWS), cancel, |id, line| {
                if id == 0 {
                    let mut first = Vec::new();
                    delimited::fields(line, delimiter, |_, cell| {
                        first.push(cell.map(|s| s.into_owned()));
                    });
                    has_header = header.unwrap_or_else(|| delimited::is_header(&first));
                    if has_header {
                        for (label, cell) in schema.columns.iter_mut().zip(first) {
                            *label = cell.as_deref().unwrap_or_default().trim().to_owned();
                        }
                        return Ok(());
                    }
                }
                delimited::fields(line, delimiter, |i, value| {
                    if let Some(value) = value
                        && let Some(kind) = schema.types.get_mut(i)
                        && kind != "text"
                    {
                        types::include(kind, types::infer(&value));
                    }
                });
                Ok(())
            })?;
            schema.header = Some(has_header);
            text.skip = usize::from(has_header);
            schema.total -= text.skip;
        }
        types::unique(&mut schema.columns);
        types::finish(&mut schema.types);
        Ok((text, schema))
    }

    pub fn weight(&self) -> usize {
        let names = match &self.parser {
            Parser::Structured { names, .. } => {
                names.capacity() * 64 + names.keys().map(String::capacity).sum::<usize>()
            }
            _ => 0,
        };
        self.positions.weight() + names
    }

    /// Limit input per scan batch independently of column count. One long
    /// record can still be read without making all its neighbors resident.
    pub fn batch(&self, start: usize, count: usize) -> Result<usize> {
        let start = self.skip + start;
        let count = count.min(self.positions.len().saturating_sub(start + 1));
        let offsets = self.positions.slice(start, count + 1)?;
        Ok(offsets[1..]
            .partition_point(|&end| end - offsets[0] <= 4 << 20)
            .max(1))
    }

    fn visit(
        &self,
        start: usize,
        count: usize,
        cancel: &CancellationToken,
        mut visit: impl FnMut(usize, &str) -> Result<()>,
    ) -> Result<()> {
        let offsets = self.positions.slice(self.skip + start, count + 1)?;
        let mut bytes = Vec::new();
        let mut after = 0;
        for (id, pair) in offsets.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            if b > after {
                check(cancel)?;
                after = (a.saturating_add(4 << 20)).min(offsets[count]).max(b);
                bytes.resize((after - a) as usize, 0);
                self.file.read_exact_at(&mut bytes, a)?;
            }
            let from = bytes.len() - (after - a) as usize;
            let to = bytes.len() - (after - b) as usize;
            let line = self
                .encoding
                .decode_without_bom_handling(&bytes[from..to])
                .0;
            visit(id, line.trim_end_matches(['\r', '\n']))?;
        }
        Ok(())
    }

    pub fn page(
        &self,
        start: usize,
        count: usize,
        width: usize,
        columns: Option<&[usize]>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        let mut rows = Vec::with_capacity(count);
        let mut size = 0usize;
        self.visit(start, count, cancel, |_, line| {
            let row = self.parse(line, width, columns)?;
            size += row.iter().flatten().map(String::len).sum::<usize>();
            ensure!(size <= crate::WINDOW_BYTES, crate::LARGE_PAGE);
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    pub fn take(
        &self,
        positions: &[usize],
        width: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        let mut rows = Vec::with_capacity(positions.len());
        let mut size = 0usize;
        let mut from = 0;
        while from < positions.len() {
            let mut end = from + 1;
            while end < positions.len() && positions[end] == positions[end - 1] + 1 {
                end += 1;
            }
            let group = self.page(positions[from], end - from, width, None, cancel)?;
            size += group
                .iter()
                .flatten()
                .flatten()
                .map(String::len)
                .sum::<usize>();
            ensure!(size <= crate::WINDOW_BYTES, crate::LARGE_PAGE);
            rows.extend(group);
            from = end;
        }
        Ok(rows)
    }

    fn parse(&self, line: &str, width: usize, columns: Option<&[usize]>) -> Result<Row> {
        let mut row = vec![None; columns.map_or(width, <[usize]>::len)];
        let target = |id| match columns {
            Some(ids) => ids.iter().position(|&v| v == id),
            None => (id < width).then_some(id),
        };
        match &self.parser {
            Parser::Delimited(delimiter) => {
                delimited::fields(line, *delimiter, |id, value| {
                    if let Some(i) = target(id) {
                        row[i] = value.map(|s| s.into_owned());
                    }
                });
            }
            Parser::Structured { log, names } => {
                structured::fields(line, *log, |name, value| {
                    if let Some(i) = names.get(&name).and_then(|&id| target(id)) {
                        row[i] = value;
                    }
                });
            }
            Parser::Results => {
                let mut cells: Row = serde_json::from_str(line)?;
                ensure!(
                    cells.len() == width,
                    "A query row changed while it was being read."
                );
                if let Some(ids) = columns {
                    for (cell, &id) in row.iter_mut().zip(ids) {
                        *cell = cells[id].take();
                    }
                } else {
                    return Ok(cells);
                }
            }
        }
        Ok(row)
    }
}

/// SQL results outlive the short read transaction, without retaining the
/// database, its read lock or unbounded rows in memory.
pub struct Results {
    out: BufWriter<File>,
    positions: index::Builder,
    bytes: u64,
}

impl Results {
    pub fn new() -> Result<Self> {
        Ok(Self {
            out: BufWriter::with_capacity(CHUNK, tempfile::tempfile()?),
            positions: index::Builder::default(),
            bytes: 0,
        })
    }

    pub fn push(&mut self, row: &Row) -> Result<()> {
        self.positions.push(self.bytes)?;
        let bytes = serde_json::to_vec(row)?;
        self.out.write_all(&bytes)?;
        self.bytes += bytes.len() as u64;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Text> {
        self.positions.push(self.bytes)?;
        Ok(Text {
            file: self.out.into_inner()?,
            positions: self.positions.finish()?,
            skip: 0,
            parser: Parser::Results,
            encoding: UTF_8,
        })
    }
}

/// Provide a record to the indexer without copying lines that fit in a chunk.
fn lines(
    file: &File,
    start: u64,
    end: u64,
    cancel: &CancellationToken,
    mut visit: impl FnMut(u64, &[u8]) -> Result<bool>,
) -> Result<u64> {
    let mut bytes = vec![0; (end - start).min(CHUNK as u64) as usize];
    let mut tail = Vec::new();
    let mut at = start;
    let mut after_cr = false;
    while at < end {
        check(cancel)?;
        let n = (end - at).min(CHUNK as u64) as usize;
        file.read_exact_at(&mut bytes[..n], at)?;
        let mut from = 0;
        for to in memchr::memchr2_iter(b'\r', b'\n', &bytes[..n]) {
            // Empty records still occupy a physical line. Treat a CRLF pair
            // as one separator even when it straddles two input chunks.
            let paired = after_cr && bytes[to] == b'\n' && to == from && tail.is_empty();
            after_cr = bytes[to] == b'\r';
            if !paired {
                let offset = at + from as u64 - tail.len() as u64;
                let stop = if tail.is_empty() {
                    visit(offset, &bytes[from..to])?
                } else {
                    tail.extend_from_slice(&bytes[from..to]);
                    let stop = visit(offset, &tail)?;
                    tail.clear();
                    stop
                };
                if stop {
                    return Ok(at + to as u64 + 1);
                }
            }
            from = to + 1;
        }
        tail.extend_from_slice(&bytes[from..n]);
        at += n as u64;
    }
    if !tail.is_empty() {
        visit(end - tail.len() as u64, &tail)?;
    }
    Ok(end)
}

/// Match the editor's Cyrillic/Western legacy encoding heuristic. Only UTF-16
/// needs transcoding before indexing because its separators span two bytes.
fn source(
    path: &Path,
    preview: bool,
    cancel: &CancellationToken,
) -> Result<(File, &'static Encoding, u64, bool)> {
    let mut file = File::open(path)?;
    let mut sample = vec![0; file.metadata()?.len().min(64 << 10) as usize];
    file.read_exact_at(&mut sample, 0)?;
    let zeroes = |offset| {
        sample
            .iter()
            .skip(offset)
            .step_by(2)
            .filter(|&&b| b == 0)
            .count()
    };
    let encoding = if let Some((encoding, length)) = Encoding::for_bom(&sample) {
        if encoding == UTF_8 {
            return Ok((file, UTF_8, length as u64, false));
        }
        encoding
    } else if zeroes(1) > sample.len() / 8 && zeroes(0) == 0 {
        UTF_16LE
    } else if zeroes(0) > sample.len() / 8 && zeroes(1) == 0 {
        UTF_16BE
    } else if !std::str::from_utf8(&sample).is_err_and(|e| e.error_len().is_some()) {
        return Ok((file, UTF_8, 0, false));
    } else {
        let high = sample.iter().filter(|&&b| b >= 0xc0).count();
        let pairs = sample
            .windows(2)
            .filter(|p| p[0] >= 0xc0 && p[1] >= 0xc0)
            .count();
        let enc = if pairs * 2 > high {
            WINDOWS_1251
        } else {
            WINDOWS_1252
        };
        return Ok((file, enc, 0, false));
    };
    let mut converted = tempfile::tempfile()?;
    let mut input = vec![0; CHUNK];
    let mut output = vec![0; CHUNK * 2];
    let mut decoder = encoding.new_decoder_with_bom_removal();
    loop {
        check(cancel)?;
        let n = file.read(&mut input)?;
        let (_, read, written, _) = decoder.decode_to_utf8(&input[..n], &mut output, n == 0);
        ensure!(read == n, "Could not decode this UTF-16 file.");
        converted.write_all(&output[..written])?;
        if n == 0 {
            return Ok((converted, UTF_8, 0, false));
        }
        if preview
            && written > 0
            && let Some(newline) = memchr::memrchr(b'\n', &output[..written])
        {
            converted.set_len(converted.metadata()?.len() - (written - newline - 1) as u64)?;
            return Ok((converted, UTF_8, 0, true));
        }
    }
}
