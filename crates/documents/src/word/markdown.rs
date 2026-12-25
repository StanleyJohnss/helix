//! The Markdown subset that becomes Word paragraphs and slide text.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
    /// `text` is the alternative text.
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(usize, Vec<Span>),
    Paragraph(Vec<Span>),
    Item {
        ordered: bool,
        level: usize,
        start: usize,
        spans: Vec<Span>,
    },
    Quote(Vec<Span>),
    Code(Vec<String>),
    /// Rows of cells. The first row is the header.
    Table(Vec<Vec<Vec<Span>>>),
    Rule,
    PageBreak,
}

/// With `join`, consecutive lines form one paragraph as in a Markdown file.
/// Without it every line is its own paragraph.
pub fn parse(source: &str, join: bool) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    let mut quoted = false;
    let mut indents: Vec<usize> = Vec::new();
    let mut i = 0;
    fn flush(open: &mut Option<String>, quoted: bool, out: &mut Vec<Block>) {
        if let Some(text) = open.take() {
            out.push(if quoted {
                Block::Quote(inline(&text))
            } else {
                Block::Paragraph(inline(&text))
            });
        }
    }
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        i += 1;
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush(&mut open, quoted, &mut out);
            let fence = &trimmed[..3];
            let mut code = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                code.push(lines[i].to_owned());
                i += 1;
            }
            i += 1;
            out.push(Block::Code(code));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut open, quoted, &mut out);
            continue;
        }
        let item = item(line);
        if item.is_none() {
            indents.clear();
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if matches!(trimmed, "<!-- pagebreak -->" | "\\pagebreak" | "\\newpage") {
            flush(&mut open, quoted, &mut out);
            out.push(Block::PageBreak);
        } else if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush(&mut open, quoted, &mut out);
            let text = trimmed[hashes..].trim().trim_end_matches('#').trim_end();
            out.push(Block::Heading(hashes, inline(text)));
        } else if trimmed.len() >= 3
            && ["-", "*", "_"]
                .iter()
                .any(|c| trimmed.replace(' ', "").replace(c, "").is_empty())
        {
            flush(&mut open, quoted, &mut out);
            out.push(Block::Rule);
        } else if trimmed.starts_with('|') && lines.get(i).is_some_and(|l| separator(l)) {
            flush(&mut open, quoted, &mut out);
            let mut rows = vec![row(trimmed)];
            i += 1;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(row(lines[i].trim()));
                i += 1;
            }
            let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
            for r in &mut rows {
                r.resize(columns, Vec::new());
            }
            out.push(Block::Table(rows));
        } else if let Some((indent, ordered, start, text)) = item {
            flush(&mut open, quoted, &mut out);
            while indents.last().is_some_and(|l| *l > indent) {
                indents.pop();
            }
            if indents.last().is_none_or(|l| *l < indent) {
                indents.push(indent);
            }
            out.push(Block::Item {
                ordered,
                level: (indents.len() - 1).min(8),
                start,
                spans: inline(text),
            });
        } else {
            let quote = trimmed.strip_prefix('>').map(str::trim_start);
            if quoted != quote.is_some() {
                flush(&mut open, quoted, &mut out);
                quoted = quote.is_some();
            }
            let text = quote.unwrap_or(trimmed);
            match &mut open {
                Some(open) => {
                    open.push(' ');
                    open.push_str(text);
                }
                None => open = Some(text.to_owned()),
            }
            if !join {
                flush(&mut open, quoted, &mut out);
            } else if line.ends_with("  ") || text.ends_with('\\') {
                if let Some(open) = &mut open {
                    let kept = open.trim_end().trim_end_matches('\\').len();
                    open.truncate(kept);
                }
                flush(&mut open, quoted, &mut out);
            }
        }
    }
    flush(&mut open, quoted, &mut out);
    out
}

/// Indent, ordered, first number and content of a list line.
fn item(line: &str) -> Option<(usize, bool, usize, &str)> {
    let rest = line.trim_start();
    let indent = line[..line.len() - rest.len()]
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    if let Some(text) = ["- ", "* ", "+ ", "• "]
        .iter()
        .find_map(|m| rest.strip_prefix(m))
    {
        return Some((indent, false, 1, text.trim_start()));
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=4).contains(&digits) {
        return None;
    }
    let text = rest[digits..]
        .strip_prefix(". ")
        .or_else(|| rest[digits..].strip_prefix(") "))?;
    Some((
        indent,
        true,
        rest[..digits].parse().ok()?,
        text.trim_start(),
    ))
}

fn separator(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.chars().all(|c| "|-: ".contains(c))
}

fn row(line: &str) -> Vec<Vec<Span>> {
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut cells = vec![String::new()];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                if let Some(cell) = cells.last_mut() {
                    cell.push('|');
                }
            }
            '|' => cells.push(String::new()),
            c => {
                if let Some(cell) = cells.last_mut() {
                    cell.push(c);
                }
            }
        }
    }
    cells.iter().map(|c| inline(c.trim())).collect()
}

pub fn inline(source: &str) -> Vec<Span> {
    let mut out = Vec::new();
    spans(source, &Span::default(), &mut out, 0);
    out
}

fn push(out: &mut Vec<Span>, style: &Span, text: &mut String) {
    if !text.is_empty() {
        out.push(Span {
            text: std::mem::take(text),
            ..style.clone()
        });
    }
}

/// `&#32;` at the start: the character and length.
fn reference(source: &str) -> Option<(char, usize)> {
    let digits = source.strip_prefix("&#")?;
    let end = digits.bytes().take(8).position(|b| b == b';')?;
    let c = char::from_u32(digits[..end].parse().ok()?)?;
    (c == '#' || c.is_whitespace()).then_some((c, end + 3))
}

/// `[label](url)` at the start: label, url and length.
fn link(source: &str) -> Option<(&str, &str, usize)> {
    let mut depth = 0;
    let close = source.char_indices().find_map(|(i, c)| {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(i)
    })?;
    let rest = source[close + 1..].strip_prefix('(')?;
    let mut depth = 1;
    let end = rest.char_indices().find_map(|(i, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(i)
    })?;
    Some((&source[1..close], rest[..end].trim(), close + 2 + end + 1))
}

fn spans(source: &str, style: &Span, out: &mut Vec<Span>, depth: usize) {
    let mut text = String::new();
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if c == '\\'
            && let Some(next) = rest[1..].chars().next()
            && next.is_ascii_punctuation()
        {
            text.push(next);
            rest = &rest[1 + next.len_utf8()..];
            continue;
        }
        if c == '&'
            && let Some((found, length)) = reference(rest)
        {
            text.push(found);
            rest = &rest[length..];
            continue;
        }
        if c == '`'
            && let Some(end) = rest[1..].find('`')
        {
            push(out, style, &mut text);
            out.push(Span {
                text: rest[1..1 + end].to_owned(),
                code: true,
                ..style.clone()
            });
            rest = &rest[end + 2..];
            continue;
        }
        if c == '!'
            && rest[1..].starts_with('[')
            && let Some((alt, url, length)) = link(&rest[1..])
        {
            push(out, style, &mut text);
            out.push(Span {
                text: alt.to_owned(),
                image: Some(url.to_owned()),
                ..style.clone()
            });
            rest = &rest[1 + length..];
            continue;
        }
        if c == '['
            && depth < 8
            && let Some((label, url, length)) = link(rest)
        {
            push(out, style, &mut text);
            let inner = Span {
                link: Some(url.to_owned()),
                ..style.clone()
            };
            spans(label, &inner, out, depth + 1);
            rest = &rest[length..];
            continue;
        }
        let marker = ["**", "__", "~~", "*", "_"]
            .into_iter()
            .find(|m| rest.starts_with(m));
        if let Some(marker) = marker
            && depth < 8
        {
            let inner = &rest[marker.len()..];
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let underscore = marker.starts_with('_');
            let close = inner.match_indices(marker).map(|(i, _)| i).find(|&i| {
                i > 0
                        && !inner[..i].ends_with([' ', '\\'])
                        && !(underscore && word(inner[i + marker.len()..].chars().next()))
                        // `*a **b** c*` closes on the single star.
                        && !(marker.len() == 1
                            && (inner[i + 1..].starts_with(marker) || inner[..i].ends_with(marker)))
            });
            if let Some(close) = close
                && !inner.starts_with(' ')
                && !(underscore && word(text.chars().last()))
            {
                push(out, style, &mut text);
                let mut next = style.clone();
                match marker {
                    "**" | "__" => next.bold = true,
                    "~~" => next.strike = true,
                    _ => next.italic = true,
                }
                spans(&inner[..close], &next, out, depth + 1);
                rest = &inner[close + marker.len()..];
                continue;
            }
            text.push_str(marker);
            rest = inner;
            continue;
        }
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    push(out, style, &mut text);
}

/// Escapes text so that `parse` reads it back literally.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if "\\`*_[]~|&".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    let start = out.trim_start();
    let at = out.len() - start.len();
    if start.starts_with(['#', '>', '-', '+']) {
        out.insert(at, '\\');
    } else {
        let digits = start.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && start[digits..].starts_with(['.', ')']) {
            out.insert(at + digits, '\\');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_blocks_and_keeps_escaped_text_literal() {
        let blocks = parse(
            "# T\n- a\n  - b\n\n| x | y |\n|---|---|\n| 1 | **2** |",
            true,
        );
        assert!(matches!(blocks[0], Block::Heading(1, _)));
        assert!(matches!(blocks[2], Block::Item { level: 1, .. }));
        assert!(matches!(&blocks[3], Block::Table(r) if r.len() == 2 && r[1][1][0].bold));
        for literal in [
            "1. not a list",
            "# not a heading",
            "a*b*c [x](y) `z` snake_case",
        ] {
            let blocks = parse(&escape(literal), false);
            let Block::Paragraph(spans) = &blocks[0] else {
                panic!("{literal}: {blocks:?}")
            };
            assert_eq!(
                spans.iter().map(|s| s.text.as_str()).collect::<String>(),
                literal
            );
        }
    }
}
