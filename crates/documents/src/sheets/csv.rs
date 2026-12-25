//! Delimited text. Editing splices the changed fields into the original, so the
//! encoding, delimiter, line endings and quoting of everything else stay.
use super::{
    book::{Book, COLS, Cell, ROWS, Sheet, Val},
    changes,
    structure::{self, Structural},
};
use crate::{Change, Kind};
use anyhow::{Result, bail, ensure};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1251, WINDOWS_1252};
use std::{collections::BTreeMap, ops::Range, path::Path, rc::Rc};

const FIELDS: usize = 5_000_000;

struct Decoded {
    text: String,
    encoding: &'static Encoding,
    bom: &'static [u8],
}

fn guess(bytes: &[u8]) -> &'static Encoding {
    // UTF-16 without a mark shows as zero bytes on one side of each pair.
    let sample = &bytes[..bytes.len().min(4096)];
    let zeros = |odd: usize| {
        sample
            .iter()
            .skip(odd)
            .step_by(2)
            .filter(|b| **b == 0)
            .count()
    };
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) {
        if zeros(1) > sample.len() / 8 && zeros(0) == 0 {
            return UTF_16LE;
        }
        if zeros(0) > sample.len() / 8 && zeros(1) == 0 {
            return UTF_16BE;
        }
    }
    if std::str::from_utf8(bytes).is_ok() {
        return UTF_8;
    }
    // Cyrillic words are runs of high bytes, Latin accents stand alone.
    let high = |b: &u8| *b >= 0xc0;
    let all = bytes.iter().filter(|b| high(b)).count();
    let paired = bytes
        .windows(2)
        .filter(|w| high(&w[0]) && high(&w[1]))
        .count();
    if paired * 2 > all {
        WINDOWS_1251
    } else {
        WINDOWS_1252
    }
}

fn decode(bytes: &[u8]) -> Decoded {
    let (encoding, bom): (_, &'static [u8]) = if bytes.starts_with(b"\xef\xbb\xbf") {
        (UTF_8, b"\xef\xbb\xbf")
    } else if bytes.starts_with(b"\xff\xfe") {
        (UTF_16LE, b"\xff\xfe")
    } else if bytes.starts_with(b"\xfe\xff") {
        (UTF_16BE, b"\xfe\xff")
    } else {
        (guess(bytes), b"")
    };
    let (text, _) = encoding.decode_without_bom_handling(&bytes[bom.len()..]);
    Decoded {
        text: text.into_owned(),
        encoding,
        bom,
    }
}

fn encode(text: &str, encoding: &'static Encoding, bom: &[u8]) -> Result<Vec<u8>> {
    let mut out = bom.to_vec();
    if encoding == UTF_16LE || encoding == UTF_16BE {
        for unit in text.encode_utf16() {
            out.extend(if encoding == UTF_16LE {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
    } else {
        let (bytes, _, unmappable) = encoding.encode(text);
        ensure!(
            !unmappable,
            "Some characters can't be written in the file's {} encoding.",
            encoding.name()
        );
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

struct Field {
    span: Range<usize>,
    value: Rc<str>,
    quoted: bool,
}

struct Record {
    fields: Vec<Field>,
    /// Where the line ending starts.
    end: usize,
}

fn parse(text: &str, delimiter: u8, records: usize) -> Result<Vec<Record>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let (mut at, mut total) = (0, 0);
    while at < bytes.len() && out.len() < records {
        let mut fields = Vec::new();
        loop {
            let start = at;
            let quoted = bytes.get(at) == Some(&b'"');
            let mut value = String::new();
            if quoted {
                at += 1;
                loop {
                    let next = text[at..].find('"').map_or(text.len(), |i| at + i);
                    value.push_str(&text[at..next]);
                    at = (next + 1).min(text.len());
                    if bytes.get(at) != Some(&b'"') || next == text.len() {
                        break;
                    }
                    value.push('"');
                    at += 1;
                }
            }
            let rest = at;
            while at < bytes.len() && !matches!(bytes[at], b'\r' | b'\n') && bytes[at] != delimiter
            {
                at += 1;
            }
            value.push_str(&text[rest..at]);
            fields.push(Field {
                span: start..at,
                value: value.into(),
                quoted,
            });
            total += 1;
            ensure!(total <= FIELDS, "The file has too many fields.");
            if bytes.get(at) != Some(&delimiter) {
                break;
            }
            at += 1;
        }
        let end = at;
        at += match &bytes[at..] {
            [b'\r', b'\n', ..] => 2,
            [b'\r' | b'\n', ..] => 1,
            _ => 0,
        };
        out.push(Record { fields, end });
    }
    Ok(out)
}

/// The text without its quoted values, which say nothing about the delimiter.
fn outside_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut start, mut quoted) = (true, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' && chars.next_if_eq(&'"').is_none() {
                quoted = false;
            }
            continue;
        }
        if c == '"' && start {
            quoted = true;
        } else {
            out.push(c);
        }
        start = matches!(c, ',' | ';' | '\t' | '|' | '\r' | '\n');
    }
    out
}

fn delimiter(path: &Path, text: &str) -> u8 {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
    {
        return b'\t';
    }
    let mut end = text.len().min(64 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let sample = outside_quotes(&text[..end]);
    let mut best = (0, b',');
    for candidate in *b",;\t|" {
        let Ok(records) = parse(&sample, candidate, 50) else {
            continue;
        };
        let counts: Vec<usize> = records.iter().map(|r| r.fields.len() - 1).collect();
        // How many lines agree on the most common non-zero count.
        let mut agree: BTreeMap<usize, usize> = BTreeMap::new();
        for n in counts.into_iter().filter(|n| *n > 0) {
            *agree.entry(n).or_default() += 1;
        }
        let score = agree
            .iter()
            .map(|(n, lines)| lines * 1000 + n.min(&999))
            .max()
            .unwrap_or(0);
        if score > best.0 {
            best = (score, candidate);
        }
    }
    best.1
}

/// Only text that would read back the same counts as a number.
fn numeric(value: &str) -> Option<f64> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let leading_zero = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
    let significant = digits
        .bytes()
        .take_while(|b| *b != b'e')
        .filter(u8::is_ascii_digit);
    if !digits.starts_with(|c: char| c.is_ascii_digit()) || leading_zero || significant.count() > 15
    {
        return None;
    }
    value.parse().ok().filter(|n: &f64| n.is_finite())
}

pub fn load(path: &Path, bytes: &[u8]) -> Result<Book> {
    let decoded = decode(bytes);
    let delimiter = delimiter(path, &decoded.text);
    let records = parse(&decoded.text, delimiter, ROWS as usize + 1)?;
    ensure!(
        records.len() <= ROWS as usize,
        "The file has more rows than a sheet holds."
    );
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Sheet1".into());
    let mut sheet = Sheet {
        name,
        rows: records.len() as u32,
        ..Sheet::default()
    };
    for (r, record) in records.into_iter().enumerate() {
        ensure!(
            record.fields.len() <= COLS as usize,
            "The file has more columns than a sheet holds."
        );
        for (c, field) in record.fields.into_iter().enumerate() {
            if field.value.is_empty() {
                continue;
            }
            let (r, c) = (r as u32 + 1, c as u32 + 1);
            sheet.cols = sheet.cols.max(c);
            let val = numeric(&field.value).map_or_else(|| Val::Str(field.value.clone()), Val::Num);
            let cell = Cell {
                val,
                raw: Some(field.value),
                ..Cell::default()
            };
            sheet.cells.insert((r, c), cell);
        }
    }
    Ok(Book {
        sheets: vec![sheet],
        csv: true,
        ..Book::default()
    })
}

/// `sniffed` quotes every character the delimiter is guessed from, so that
/// the value can't change how the file is read.
pub fn field(value: &str, delimiter: u8, quote: bool, sniffed: bool) -> String {
    let needed = value.contains(['"', '\r', '\n', delimiter as char])
        || (sniffed && value.contains([',', ';', '\t', '|']))
        || value.starts_with(' ')
        || value.ends_with(' ');
    if quote || needed {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// The ending of the first record. A line break inside quotes is only text.
fn newline(text: &str, records: &[Record]) -> &'static str {
    match records.first().map(|r| &text[r.end..]) {
        Some(rest) if rest.starts_with("\r\n") => "\r\n",
        Some(rest) if rest.starts_with('\r') => "\r",
        _ => "\n",
    }
}

/// Inserts and deletes whole records or fields. Text that stays is not touched.
pub fn restructure(path: &Path, bytes: &[u8], list: &[Structural]) -> Result<Vec<u8>> {
    let book = load(path, bytes)?;
    let plan = structure::plan(&book, list)?;
    let Some(moves) = plan.get(&0) else {
        return Ok(bytes.to_vec());
    };
    let Decoded {
        text,
        encoding,
        bom,
    } = decode(bytes);
    if encode(&text, encoding, bom)? != bytes {
        bail!("This file has bytes its encoding can't represent, so Helix won't rewrite it.");
    }
    let delimiter = delimiter(path, &text);
    let records = parse(&text, delimiter, ROWS as usize)?;
    let newline = newline(&text, &records);
    let width = records.iter().map(|r| r.fields.len()).max().unwrap_or(0);
    let separator = (delimiter as char).to_string();
    let blank =
        separator.repeat(moves.width(width.max(1) as u32).saturating_sub(1).min(COLS) as usize);
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for (i, record) in records.iter().enumerate() {
        let next = records
            .get(i + 1)
            .and_then(|r| r.fields.first())
            .map_or(text.len(), |f| f.span.start);
        let row = i as u32 + 1;
        for _ in 0..moves.inserted_rows(row) {
            out.push_str(&blank);
            out.push_str(newline);
        }
        if moves.row(row) {
            match moves.fields(record.fields.len() as u32) {
                None => out.push_str(&text[start..record.end]),
                Some(fields) => {
                    for (n, field) in fields.into_iter().enumerate() {
                        if n > 0 {
                            out.push_str(&separator);
                        }
                        if let Some(old) = field {
                            out.push_str(&text[record.fields[old].span.clone()]);
                        }
                    }
                }
            }
            out.push_str(&text[record.end..next]);
        }
        ensure!(
            out.len() <= text.len() + 64 * 1024 * 1024,
            "That insert would make the file too large."
        );
        start = next;
    }
    let meant = values(&book)
        .into_iter()
        .filter_map(|((r, c), value)| Some((moves.cell(r, c)?, value)))
        .collect();
    verified(path, &out, delimiter, encoding, bom, meant)
}

/// The values of a delimited file by place.
fn values(book: &Book) -> BTreeMap<(u32, u32), Rc<str>> {
    let cells = book.sheets[0].cells.iter();
    cells
        .filter_map(|(&at, cell)| Some((at, cell.raw.clone()?)))
        .collect()
}

/// Reads the new text back. A new delimiter or encoding guess would show
/// other values than the ones meant: then the fields that could cause it are
/// quoted, and the write is refused if that does not settle it.
fn verified(
    path: &Path,
    text: &str,
    delimiter: u8,
    encoding: &'static Encoding,
    bom: &[u8],
    meant: BTreeMap<(u32, u32), Rc<str>>,
) -> Result<Vec<u8>> {
    let reads = |out: &[u8]| -> Result<bool> {
        let readable = out.is_empty() || crate::kind(path, out) == Kind::Csv;
        Ok(readable && values(&load(path, out)?) == meant)
    };
    let out = encode(text, encoding, bom)?;
    if reads(&out)? {
        return Ok(out);
    }
    let out = encode(&quoted(text, delimiter)?, encoding, bom)?;
    ensure!(
        reads(&out)?,
        "That would change how the rest of the file is read, so Helix didn't write it."
    );
    Ok(out)
}

/// The text with every field quoted that holds a possible delimiter.
fn quoted(text: &str, delimiter: u8) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for record in parse(text, delimiter, ROWS as usize)? {
        for old in record.fields {
            if !old.quoted && old.value.contains([',', ';', '\t', '|']) {
                out.push_str(&text[copied..old.span.start]);
                out.push_str(&field(&old.value, delimiter, true, true));
                copied = old.span.end;
            }
        }
    }
    out.push_str(&text[copied..]);
    Ok(out)
}

pub fn edit(path: &Path, bytes: &[u8], list: &[Change]) -> Result<Vec<u8>> {
    let book = load(path, bytes)?;
    let targets = changes::targets(&book, list)?;
    if targets.is_empty() {
        return Ok(bytes.to_vec());
    }
    let Decoded {
        text,
        encoding,
        bom,
    } = decode(bytes);
    if encode(&text, encoding, bom)? != bytes {
        bail!("This file has bytes its encoding can't represent, so Helix won't rewrite it.");
    }
    let delimiter = delimiter(path, &text);
    let records = parse(&text, delimiter, ROWS as usize)?;
    let newline = newline(&text, &records);
    let filled = || {
        records
            .iter()
            .flat_map(|r| &r.fields)
            .filter(|f| !f.value.is_empty())
    };
    let quote_new = filled().next().is_some() && filled().all(|f| f.quoted);
    let sniffed = !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));
    let mut rows: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
    let mut meant = values(&book);
    let mut extent = 0u64;
    for ((_, r, c), input) in &targets {
        let value = changes::as_text(input);
        match value.is_empty() {
            true => meant.remove(&(*r, *c)),
            false => meant.insert((*r, *c), value.as_str().into()),
        };
        let (r, c) = (*r as usize - 1, *c as usize - 1);
        // Padding up to a far cell would add one delimiter per position.
        let existing = records.get(r).map_or(0, |x| x.fields.len());
        if value.is_empty() && c >= existing {
            continue;
        }
        extent += c.saturating_sub(existing) as u64;
        rows.entry(r).or_default().insert(c, value);
    }
    extent += rows
        .keys()
        .next_back()
        .map_or(0, |r| r.saturating_sub(records.len()) as u64);
    ensure!(
        extent <= 1_000_000,
        "That cell is too far past the end of the file."
    );
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (&r, cells) in rows.range(..records.len()) {
        let record = &records[r];
        for (&c, value) in cells.range(..record.fields.len()) {
            let old = &record.fields[c];
            out.push_str(&text[copied..old.span.start]);
            out.push_str(&field(value, delimiter, old.quoted, sniffed));
            copied = old.span.end;
        }
        if let Some((&last, _)) = cells.range(record.fields.len()..).next_back() {
            out.push_str(&text[copied..record.end]);
            copied = record.end;
            for c in record.fields.len()..=last {
                out.push(delimiter as char);
                if let Some(value) = cells.get(&c) {
                    out.push_str(&field(value, delimiter, quote_new, sniffed));
                }
            }
        }
    }
    out.push_str(&text[copied..]);
    if let Some((&last, _)) = rows.range(records.len()..).next_back() {
        let ended = text.is_empty() || text.ends_with(['\r', '\n']);
        if !ended {
            out.push_str(newline);
        }
        for r in records.len()..=last {
            if let Some(cells) = rows.get(&r) {
                let width = cells.keys().next_back().copied().unwrap_or(0);
                for c in 0..=width {
                    if c > 0 {
                        out.push(delimiter as char);
                    }
                    if let Some(value) = cells.get(&c) {
                        out.push_str(&field(value, delimiter, quote_new, sniffed));
                    }
                }
            }
            if ended || r < last {
                out.push_str(newline);
            }
        }
    }
    verified(path, &out, delimiter, encoding, bom, meant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(at: &str, value: serde_json::Value) -> Change {
        serde_json::from_value(json!({"at": at, "value": value})).unwrap()
    }

    fn text_of(book: &Book, r: u32, c: u32) -> String {
        book.display(&book.sheets[0].cells[&(r, c)])
    }

    #[test]
    fn encodings_and_delimiters_are_found_and_kept() {
        let source = "Имя;Сумма\r\nАнна;\"1,5\"\r\nБорис;007\r\n";
        let utf16 = |bom: &[u8]| encode(source, UTF_16LE, bom).unwrap();
        let cp1251 = WINDOWS_1251.encode(source).0.into_owned();
        let bom = [b"\xef\xbb\xbf", source.as_bytes()].concat();
        for bytes in [
            source.as_bytes().to_vec(),
            bom,
            utf16(b"\xff\xfe"),
            encode(source, UTF_16BE, b"\xfe\xff").unwrap(),
            cp1251,
        ] {
            let path = Path::new("/tmp/Траты.csv");
            let book = load(path, &bytes).unwrap();
            assert_eq!(book.sheets[0].name, "Траты");
            assert_eq!((book.sheets[0].rows, book.sheets[0].cols), (3, 2));
            assert_eq!(text_of(&book, 2, 2), "1,5");
            assert_eq!(text_of(&book, 3, 2), "007");
            assert!(matches!(book.sheets[0].cells[&(3, 2)].val, Val::Str(_)));
            let out = edit(path, &bytes, &[change("cells=B2", json!("2,5"))]).unwrap();
            let decoded = decode(&out);
            assert_eq!(decoded.encoding, decode(&bytes).encoding);
            assert_eq!(decoded.text, source.replace("1,5", "2,5"));
        }
        let latin = WINDOWS_1252
            .encode("name,city\nRené,Orléans\n")
            .0
            .into_owned();
        assert_eq!(
            text_of(&load(Path::new("a.csv"), &latin).unwrap(), 2, 1),
            "René"
        );
        assert!(
            edit(
                Path::new("a.csv"),
                &latin,
                &[change("cells=A2", json!("Ян"))]
            )
            .is_err()
        );
    }

    #[test]
    fn untouched_fields_keep_their_bytes() {
        let path = Path::new("a.csv");
        let source = b"a,\"b\",c\n\"x\ny\",2\n1,\"he said \"\"hi\"\"\",3";
        let out = edit(
            path,
            source,
            &[
                change("cells=B1", json!("B, b")),
                change("cells=D2", json!(true)),
                change("cells=B5", json!("=A1")),
            ],
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "a,\"B, b\",c\n\"x\ny\",2,,TRUE\n1,\"he said \"\"hi\"\"\",3\n\n,=A1"
        );
        for (text, expected) in [
            ("a\tb\n1\t2\n", b'\t'),
            ("a|b|c\n1|2|3\n", b'|'),
            ("a;b\n1,5;2\n", b';'),
            ("name,note\nx,\"a;b;c\"\n", b','),
        ] {
            assert_eq!(delimiter(path, text), expected, "{text}");
        }
        assert_eq!(
            edit(path, b"", &[change("cells=B1", json!(1))]).unwrap(),
            b",1\n"
        );
    }
}
