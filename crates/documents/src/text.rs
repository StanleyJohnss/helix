//! Plain text, code and Markdown. Edits keep the encoding, byte order mark,
//! line endings and final newline of the file.
use crate::address::Place;
use crate::*;
use anyhow::{Context, ensure};
use serde_json::json;
use similar::{Algorithm, DiffOp};
use std::ops::Range;

const MODEL_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Coding {
    Utf8 { bom: bool },
    Utf16 { big: bool },
    Legacy(&'static encoding_rs::Encoding),
}

/// UTF-8, UTF-16 with a byte order mark, or a Windows code page when the bytes
/// clearly are text. `None` means binary.
fn detect(bytes: &[u8]) -> Option<(String, Coding)> {
    let big = bytes.starts_with(b"\xfe\xff");
    if big || bytes.starts_with(b"\xff\xfe") {
        let body = &bytes[2..];
        let (pairs, rest) = body.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        let read = if big {
            u16::from_be_bytes
        } else {
            u16::from_le_bytes
        };
        let units = pairs.iter().map(|p| read(*p));
        let text: String = char::decode_utf16(units).collect::<Result<_, _>>().ok()?;
        return (!text.contains('\0')).then_some((text, Coding::Utf16 { big }));
    }
    if bytes.contains(&0) {
        return None;
    }
    let (bom, body) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(body) => (true, body),
        None => (false, bytes),
    };
    if let Ok(text) = std::str::from_utf8(body) {
        return Some((text.to_owned(), Coding::Utf8 { bom }));
    }
    let control = |b: &u8| *b < 32 && !matches!(b, 9 | 10 | 12 | 13 | 27);
    if bom || bytes.iter().any(control) {
        return None;
    }
    // Cyrillic words are runs of high bytes. Western accents stand alone.
    let high = bytes.iter().filter(|b| **b >= 0x80).count();
    let paired = bytes
        .windows(2)
        .filter(|w| w[0] >= 0xc0 && w[1] >= 0xc0)
        .count();
    let letters = bytes.iter().filter(|b| b.is_ascii_alphabetic()).count();
    let coding = if paired * 2 > high {
        encoding_rs::WINDOWS_1251
    } else if high * 4 < letters {
        encoding_rs::WINDOWS_1252
    } else {
        return None;
    };
    let (text, errors) = coding.decode_without_bom_handling(bytes);
    (!errors).then(|| (text.into_owned(), Coding::Legacy(coding)))
}

pub fn decode(bytes: &[u8]) -> Option<String> {
    detect(bytes).map(|d| d.0)
}

/// Whether a delimited file is text. The sheet reader guesses encodings that
/// `detect` won't, so this accepts its guesses: UTF-16 without a mark, and a
/// Windows code page however few letters there are.
pub fn delimited(bytes: &[u8]) -> bool {
    if detect(bytes).is_some() {
        return true;
    }
    let control = |c: u32| c < 32 && !matches!(c, 9 | 10 | 12 | 13 | 27);
    let marked = [&b"\xef\xbb\xbf"[..], b"\xff\xfe", b"\xfe\xff"];
    if marked.iter().any(|mark| bytes.starts_with(mark)) {
        return false;
    }
    if !bytes.contains(&0) {
        return !bytes.iter().any(|b| control(u32::from(*b)));
    }
    // UTF-16 shows as zero bytes on one side of each pair.
    let (pairs, rest) = bytes.as_chunks::<2>();
    let sample = &pairs[..pairs.len().min(2048)];
    let zeros = |side: usize| sample.iter().filter(|p| p[side] == 0).count();
    let read = match (zeros(0), zeros(1)) {
        (0, high) if high > sample.len() / 4 => u16::from_le_bytes,
        (high, 0) if high > sample.len() / 4 => u16::from_be_bytes,
        _ => return false,
    };
    rest.is_empty()
        && char::decode_utf16(pairs.iter().map(|p| read(*p)))
            .all(|c| c.is_ok_and(|c| !control(u32::from(c))))
}

fn load(bytes: &[u8]) -> Result<(String, Coding)> {
    detect(bytes).context("This is a binary file.")
}

fn encode(text: &str, coding: Coding) -> Result<Vec<u8>> {
    Ok(match coding {
        Coding::Utf8 { bom } => {
            let mut out = if bom {
                b"\xef\xbb\xbf".to_vec()
            } else {
                Vec::new()
            };
            out.extend_from_slice(text.as_bytes());
            out
        }
        Coding::Utf16 { big } => {
            let order = |u: u16| {
                if big {
                    u.to_be_bytes()
                } else {
                    u.to_le_bytes()
                }
            };
            std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(order)
                .collect()
        }
        Coding::Legacy(encoding) => {
            let (bytes, _, unmappable) = encoding.encode(text);
            ensure!(
                !unmappable,
                "The file's {} encoding can't hold some of these characters.",
                encoding.name()
            );
            bytes.into_owned()
        }
    })
}

/// Where each line's content and terminator end. A final newline doesn't
/// start another line.
struct Line {
    start: usize,
    end: usize,
    next: usize,
}

fn lines(text: &str) -> Vec<Line> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let width = match bytes[i] {
            b'\n' => 1,
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => 2,
            b'\r' => 1,
            _ => {
                i += 1;
                continue;
            }
        };
        out.push(Line {
            start,
            end: i,
            next: i + width,
        });
        i += width;
        start = i;
    }
    if start < bytes.len() {
        out.push(Line {
            start,
            end: bytes.len(),
            next: bytes.len(),
        });
    }
    out
}

fn language(path: &Path, text: &str) -> &'static str {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let extension = name.rsplit_once('.').map_or("", |e| e.1);
    let by_name = match name.as_str() {
        "dockerfile" => "dockerfile",
        "makefile" => "makefile",
        _ => match extension {
            "rs" => "rust",
            "swift" => "swift",
            "py" | "pyw" => "python",
            "js" | "mjs" | "cjs" | "jsx" => "javascript",
            "ts" | "tsx" | "mts" => "typescript",
            "json" | "jsonl" | "ipynb" => "json",
            "md" | "markdown" | "mdx" => "markdown",
            "html" | "htm" | "xhtml" => "html",
            "xml" | "svg" | "plist" => "xml",
            "css" => "css",
            "scss" | "sass" | "less" => "scss",
            "sh" | "bash" | "zsh" | "fish" | "command" => "shell",
            "c" | "h" => "c",
            "cpp" | "cc" | "cxx" | "hpp" | "hh" => "cpp",
            "m" | "mm" => "objectivec",
            "java" => "java",
            "kt" | "kts" => "kotlin",
            "go" => "go",
            "rb" => "ruby",
            "php" => "php",
            "cs" => "csharp",
            "sql" => "sql",
            "yaml" | "yml" => "yaml",
            "toml" => "toml",
            "ini" | "cfg" | "conf" | "env" => "ini",
            "lua" => "lua",
            "r" => "r",
            "dart" => "dart",
            "scala" => "scala",
            "diff" | "patch" => "diff",
            "tex" => "latex",
            _ => "",
        },
    };
    if !by_name.is_empty() {
        return by_name;
    }
    let first = text.lines().next().unwrap_or_default();
    if let Some(shebang) = first.strip_prefix("#!") {
        for (word, language) in [
            ("python", "python"),
            ("node", "javascript"),
            ("ruby", "ruby"),
            ("perl", "perl"),
            ("swift", "swift"),
            ("sh", "shell"),
        ] {
            if shebang.contains(word) {
                return language;
            }
        }
    }
    "plaintext"
}

fn floor(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn open(path: &Path, bytes: &[u8]) -> Result<Opened> {
    let (text, _) = load(bytes)?;
    let count = lines(&text).len();
    let language = language(path, &text);
    let truncated = text.len() > MODEL_LIMIT;
    let shown = if truncated {
        let end = floor(&text, MODEL_LIMIT);
        &text[..text[..end].rfind('\n').map_or(end, |n| n + 1)]
    } else {
        &text
    };
    let shown = shown.replace("\r\n", "\n").replace('\r', "\n");
    let mut model = json!({"kind": "text", "language": language, "text": shown, "lines": count});
    if language == "markdown" {
        model["markdown"] = true.into();
    }
    if language == "html" {
        model["html"] = true.into();
    }
    if truncated {
        model["truncated"] = true.into();
    }
    Ok(Opened {
        model,
        media: BTreeMap::new(),
    })
}

fn span(at: &Location, total: usize) -> Result<(usize, usize)> {
    let Place::Line(from, to) = at.place else {
        anyhow::bail!("Text places look like line=10 or line=10-20.");
    };
    ensure!(from <= total.max(1), "The file has {total} lines.");
    Ok((from, to.min(total.max(1))))
}

pub fn read(bytes: &[u8], at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    let (text, _) = load(bytes)?;
    let lines = lines(&text);
    let total = lines.len();
    let (from, to) = match at {
        Some(at) if at.place != Place::Whole => span(at, total)?,
        _ => (1, total),
    };
    let mut out = String::new();
    let mut next = None;
    for (i, line) in lines.iter().enumerate().take(to).skip(from - 1) {
        let unit = format!("[line={}] {}\n", i + 1, &text[line.start..line.end]);
        if out.len() + unit.len() > limit {
            if out.is_empty() {
                let shown = floor(&unit, limit);
                out.push_str(&unit[..shown]);
                out.push_str(&format!(
                    "\n[… {} more bytes of this line are not shown. Search the file for them.]\n",
                    unit.len() - shown - 1
                ));
                next = (i + 1 < to).then(|| format!("line={}", i + 2));
            } else {
                next = Some(format!("line={}", i + 1));
            }
            break;
        }
        out.push_str(&unit);
    }
    Ok(Excerpt {
        text: out,
        next,
        total,
    })
}

pub fn search(bytes: &[u8], query: &str, limit: usize) -> Result<Vec<Match>> {
    ensure!(!query.is_empty(), "Search for some text.");
    let (text, _) = load(bytes)?;
    Ok(lines(&text)
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            Some(Match {
                at: Location::from(Place::Line(i + 1, i + 1)).to_string(),
                text: crate::word::snippet(&text[line.start..line.end], query)?,
            })
        })
        .take(limit)
        .collect())
}

/// Text with every line ending as `\n`, and where each byte of it was. An
/// empty map means nothing moved.
fn normalize(text: &str) -> (String, Vec<usize>) {
    if !text.contains('\r') {
        return (text.to_owned(), Vec::new());
    }
    let mut out = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\r' && chars.peek().is_some_and(|n| n.1 == '\n') {
            continue;
        }
        // The position of a `\r\n` starts at its `\r`.
        let start = if c == '\n' && i > 0 && text.as_bytes()[i - 1] == b'\r' {
            i - 1
        } else {
            i
        };
        out.push(if c == '\r' { '\n' } else { c });
        map.extend((0..c.len_utf8()).map(|k| start + k));
    }
    map.push(text.len());
    (out, map)
}

pub fn edit(bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    let (text, coding) = load(bytes)?;
    let lines = lines(&text);
    let total = lines.len();
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    let eol = if crlf > lf && crlf >= cr {
        "\r\n"
    } else if cr > lf {
        "\r"
    } else {
        "\n"
    };
    // A trailing newline in new text doesn't add an empty line.
    let block = |s: &str| {
        let s = s.replace("\r\n", "\n");
        s.strip_suffix('\n').unwrap_or(&s).replace('\n', eol)
    };
    let (flat, map) = normalize(&text);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for change in changes {
        if let Some(find) = change.find.as_deref() {
            let replacement = change
                .replace
                .as_deref()
                .context("`find` needs `replace`.")?;
            let find = find.replace("\r\n", "\n");
            ensure!(!find.is_empty(), "`find` can't be empty.");
            let found: Vec<usize> = flat.match_indices(&find).map(|(i, _)| i).collect();
            ensure!(!found.is_empty(), "Not found: {find}");
            ensure!(
                change.all || found.len() == 1,
                "`{find}` appears {} times. Use `all` or a longer quote.",
                found.len()
            );
            let replacement = replacement.replace("\r\n", "\n").replace('\n', eol);
            edits.extend(found.into_iter().map(|i| {
                let original = |k: usize| map.get(k).copied().unwrap_or(k);
                (original(i)..original(i + find.len()), replacement.clone())
            }));
            continue;
        }
        let at = change
            .at
            .as_deref()
            .context("A change needs `at` or `find`.")?;
        let (from, to) = span(&Location::parse(at)?, total)?;
        let bounds = lines.get(from - 1).zip(lines.get(to - 1));
        if change.delete {
            let (first, last) = bounds.context("The file is empty.")?;
            let mut range = first.start..last.next;
            // Without a final newline, the one before goes instead.
            if last.end == last.next && from > 1 {
                range.start = lines[from - 2].end;
            }
            edits.push((range, String::new()));
            continue;
        }
        let new = change
            .text
            .as_deref()
            .context("A change needs `text`, `insert` or `delete`.")?;
        match (change.insert.as_deref(), bounds) {
            (None, Some((first, last))) => edits.push((first.start..last.end, block(new))),
            (None, None) => edits.push((0..0, block(new))),
            (Some("before"), Some((first, _))) => {
                edits.push((first.start..first.start, block(new) + eol))
            }
            (Some("after"), Some((_, last))) => {
                let inserted = if last.end == last.next {
                    format!("{eol}{}", block(new))
                } else {
                    block(new) + eol
                };
                edits.push((last.next..last.next, inserted));
            }
            (Some("before" | "after"), None) => edits.push((0..0, block(new) + eol)),
            _ => anyhow::bail!("`insert` is \"after\" or \"before\"."),
        }
    }
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let out = crate::package::splice(&text, edits)?;
    encode(&out, coding)
}

pub fn compare(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    let (old, _) = load(before)?;
    let (new, _) = load(after)?;
    let contents = |t: &str| -> Vec<String> {
        lines(t)
            .iter()
            .map(|l| t[l.start..l.end].to_owned())
            .collect()
    };
    let (a, b) = (contents(&old), contents(&new));
    let total = b.len();
    let place = |from: usize, to: usize| Location::from(Place::Line(from, to)).to_string();
    let label = |from: usize, to: usize| {
        if from == to {
            format!("Line {from}")
        } else {
            format!("Lines {from}-{to}")
        }
    };
    // A trailing empty line needs one more newline to survive `edit`.
    let restore = |lines: &[String]| {
        let mut text = lines.join("\n");
        if text.ends_with('\n') {
            text.push('\n');
        }
        text
    };
    let mut out = Vec::new();
    for op in similar::capture_diff_slices_deadline(
        Algorithm::Patience,
        &a,
        &b,
        Some(crate::package::diff_deadline()),
    ) {
        let (x, y) = (op.old_range(), op.new_range());
        let (from, to) = (y.start + 1, y.end.max(y.start + 1));
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Replace { .. } => out.push(Difference {
                at: place(from, to),
                change: "changed",
                before: Some(a[x.clone()].join("\n")),
                after: Some(b[y.clone()].join("\n")),
                label: label(from, to),
                revert: Some(Change {
                    at: Some(place(from, to)),
                    text: Some(restore(&a[x])),
                    ..Change::default()
                }),
            }),
            DiffOp::Insert { .. } => out.push(Difference {
                at: place(from, to),
                change: "added",
                before: None,
                after: Some(b[y].join("\n")),
                label: label(from, to),
                revert: Some(Change {
                    at: Some(place(from, to)),
                    delete: true,
                    ..Change::default()
                }),
            }),
            DiffOp::Delete { .. } => {
                let (line, side) = if y.start < total {
                    (y.start + 1, "before")
                } else {
                    (total.max(1), "after")
                };
                out.push(Difference {
                    at: place(line, line),
                    change: "removed",
                    before: Some(a[x.clone()].join("\n")),
                    after: None,
                    label: format!("Removed before line {}", y.start + 1),
                    revert: Some(Change {
                        at: Some(place(line, line)),
                        insert: Some(side.into()),
                        text: Some(restore(&a[x])),
                        ..Change::default()
                    }),
                });
            }
        }
    }
    Ok(out)
}

pub fn create(content: &Value) -> Result<Vec<u8>> {
    content
        .as_str()
        .or_else(|| content["text"].as_str())
        .or_else(|| content["markdown"].as_str())
        .map(|t| t.as_bytes().to_vec())
        .context("A text file is created from a string.")
}
