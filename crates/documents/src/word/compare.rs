//! Block differences between two versions, each with a change that undoes it.
use super::markdown::{self, Block, Span, escape};
use super::model::Numbering;
use super::para::{Dialect, Kind, Para};
use super::{Doc, cell_at, label_marker, paragraphs, rows};
use crate::package::{Node, diff_deadline, diff_ops};
use crate::{Change, Difference, Location, address::Place};
use anyhow::Result;
use similar::{DiffOp, TextDiff};

struct Entry {
    table: bool,
    /// Text of a paragraph, or of each cell with its row and column.
    text: String,
    /// The text with object markers, which puts typed text on the right side
    /// of each object.
    shown: String,
    /// Pictures, notes and breaks, which no text change can bring back.
    objects: String,
    cells: Vec<((usize, usize), String)>,
    /// `shown` for each of the cells.
    shown_cells: Vec<String>,
    /// What the text looks like, to notice formatting changes.
    format: String,
    /// Markdown that restores a removed block. `None` if it would lose an object.
    source: Option<String>,
}

/// The text that `edit` sees, without object markers.
fn plain(node: &Node) -> String {
    paragraphs(node)
        .iter()
        .map(|p| Para::read(p, Dialect::Word).text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn shown(doc: &Doc, node: &Node) -> String {
    paragraphs(node)
        .iter()
        .map(|p| Para::read(p, Dialect::Word).shown(&|n| doc.marker(n)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn objects(node: &Node) -> String {
    let mut out = String::new();
    for paragraph in paragraphs(node) {
        for atom in &Para::read(paragraph, Dialect::Word).atoms {
            if atom.kind == Kind::Object {
                out.push_str(&format!(
                    "{}{}{}{};",
                    atom.node.tag,
                    label_marker(atom.node),
                    atom.node.attr("w:id").unwrap_or_default(),
                    atom.node.attr("w:type").unwrap_or_default(),
                ));
            }
        }
    }
    out
}

fn format(doc: &Doc, node: &Node) -> String {
    let mut out = String::new();
    for paragraph in paragraphs(node) {
        if let Some(ppr) = paragraph.child("w:pPr") {
            for kid in &ppr.kids {
                if !matches!(kid.tag.as_str(), "" | "w:rPr" | "w:sectPr" | "w:pPrChange") {
                    out.push_str(doc.xml.raw(kid));
                }
            }
        }
        // Splitting runs alone isn't a change.
        let mut last = "";
        for atom in &Para::read(paragraph, Dialect::Word).atoms {
            let rpr = atom
                .run
                .and_then(|r| r.child("w:rPr"))
                .map_or("", |p| doc.xml.raw(p));
            if !atom.range.is_empty() && rpr != last {
                out.push_str(rpr);
                out.push_str(&atom.range.start.to_string());
                last = rpr;
            }
        }
        out.push('\n');
    }
    out
}

/// What a piece of restored text has to keep: bold, italic and link.
#[derive(Clone, Default, PartialEq)]
struct Marks {
    bold: bool,
    italic: bool,
    link: Option<String>,
}

fn marked(text: &str, marks: &Marks) -> String {
    let trimmed = text.trim();
    let mark = match (marks.bold, marks.italic) {
        _ if trimmed.is_empty() => "",
        (true, true) => "**_",
        (true, false) => "**",
        (false, true) => "*",
        _ => "",
    };
    let start = text.len() - text.trim_start().len();
    let close: String = mark.chars().rev().collect();
    let spaces = |s: &str| {
        s.chars()
            .map(|c| format!("&#{};", u32::from(c)))
            .collect::<String>()
    };
    // Inside a link the label carries its spaces as they are.
    format!(
        "{}{mark}{}{close}{}",
        spaces(&text[..start]),
        escape(trimmed).replace('\n', "&#10;").replace('\t', "&#9;"),
        spaces(&text[start + trimmed.len()..]),
    )
}

/// One line of Markdown that reads back as this text with these links, or
/// nothing. Bold and italic are dropped if they can't be written.
fn line(prefix: &str, pieces: &[(String, Marks)]) -> Option<String> {
    let written = |styled: bool| {
        let mut merged: Vec<(String, Marks)> = Vec::new();
        for (text, marks) in pieces {
            let marks = Marks {
                bold: styled && marks.bold,
                italic: styled && marks.italic,
                link: marks.link.clone(),
            };
            match merged.last_mut() {
                Some(last) if last.1 == marks => last.0.push_str(text),
                _ => merged.push((text.clone(), marks)),
            }
        }
        let mut out = prefix.to_owned();
        let mut open: Option<&String> = None;
        for (text, marks) in &merged {
            if open != marks.link.as_ref() {
                if let Some(url) = open {
                    out.push_str(&format!("]({url})"));
                }
                open = marks.link.as_ref();
                if open.is_some() {
                    out.push('[');
                }
            }
            out.push_str(&marked(text, marks));
        }
        if let Some(url) = open {
            out.push_str(&format!("]({url})"));
        }
        // A heading drops trailing hashes.
        if prefix.starts_with('#') && out.ends_with('#') {
            out.pop();
            if out.ends_with('\\') {
                out.pop();
            }
            out.push_str("&#35;");
        }
        out
    };
    let expected: Vec<(char, Option<&str>)> = pieces
        .iter()
        .flat_map(|(text, marks)| text.chars().map(|c| (c, marks.link.as_deref())))
        .collect();
    let reads_back = |source: &str| {
        let blocks = markdown::parse(source, false);
        let spans: &[Span] = match blocks.as_slice() {
            [] => &[],
            [Block::Heading(_, spans)] if prefix.starts_with('#') => spans,
            [Block::Item { spans, .. }] if !prefix.is_empty() && !prefix.starts_with('#') => spans,
            [Block::Paragraph(spans)] if prefix.is_empty() => spans,
            _ => return false,
        };
        spans.iter().all(|s| s.image.is_none())
            && spans
                .iter()
                .flat_map(|s| s.text.chars().map(|c| (c, s.link.as_deref())))
                .eq(expected.iter().copied())
    };
    [written(true), written(false)]
        .into_iter()
        .find(|source| reads_back(source))
}

fn source(doc: &Doc, numbering: &mut Numbering, node: &Node) -> Option<String> {
    let keeps = |p: &Node| {
        !Para::read(p, Dialect::Word).has_objects()
            && p.find("w:fldChar").is_none()
            && p.find("w:fldSimple").is_none()
    };
    if !paragraphs(node).into_iter().all(keeps) {
        return None;
    }
    let rels = doc.pkg.rels(&doc.part).ok()?;
    let pieces = |p: &Node| -> Option<Vec<(String, Marks)>> {
        let (_, base, heading) = doc.styles.paragraph(p, &doc.theme);
        let para = Para::read(p, Dialect::Word);
        let mut out = Vec::new();
        for atom in &para.atoms {
            let text = &para.text[atom.range.clone()];
            if text.is_empty() {
                continue;
            }
            let mut props = base.clone();
            if let Some(rpr) = atom.run.and_then(|r| r.child("w:rPr")) {
                doc.styles.character(&mut props, rpr, &doc.theme);
            }
            let run = props.run(text);
            let link = match atom.link {
                Some(link) => Some(match (link.attr("r:id"), link.attr("w:anchor")) {
                    (Some(id), None) => rels.iter().find(|r| r.id == id)?.target.clone(),
                    (None, Some(anchor)) => format!("#{anchor}"),
                    _ => return None,
                }),
                None => None,
            };
            let marks = Marks {
                // A heading is bold without being marked so.
                bold: run.contains_key("b") && heading.is_none(),
                italic: run.contains_key("i"),
                link,
            };
            out.push((text.to_owned(), marks));
        }
        Some(out)
    };
    if node.tag == "w:p" {
        let (props, _, heading) = doc.styles.paragraph(node, &doc.theme);
        let depth = props.level.unwrap_or(0);
        let ordered = props
            .num
            .as_deref()
            .and_then(|n| numbering.ordered(n, depth));
        let prefix = match (heading, ordered) {
            (Some(level), _) => format!("{} ", "#".repeat(level.min(6))),
            (None, Some(true)) => format!("{}1. ", "  ".repeat(depth)),
            (None, Some(false)) => format!("{}- ", "  ".repeat(depth)),
            _ => String::new(),
        };
        return line(&prefix, &pieces(node)?);
    }
    let grid = rows(node);
    if grid
        .iter()
        .flatten()
        .any(|c| c.span > 1 || c.merge.is_some() || c.node.find("w:tbl").is_some())
    {
        return None;
    }
    let mut out = String::new();
    for (r, row) in grid.iter().enumerate() {
        let cells = row
            .iter()
            .map(|c| {
                let mut all = Vec::new();
                for (i, p) in paragraphs(c.node).into_iter().enumerate() {
                    if i > 0 {
                        all.push(("\n".to_owned(), Marks::default()));
                    }
                    all.extend(pieces(p)?);
                }
                line("", &all)
            })
            .collect::<Option<Vec<_>>>()?;
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if r == 0 {
            out.push_str(&format!("|{}\n", "---|".repeat(row.len())));
        }
    }
    // Uneven rows would come back padded with cells the table didn't have.
    let even = grid.windows(2).all(|w| w[0].len() == w[1].len());
    even.then_some(out)
}

fn entries(doc: &Doc) -> Result<Vec<Entry>> {
    let mut numbering = doc.numbering()?;
    doc.blocks()?
        .into_iter()
        .map(|node| {
            let table = node.tag == "w:tbl";
            let cells = if table {
                rows(node)
                    .iter()
                    .enumerate()
                    .flat_map(|(r, row)| {
                        row.iter()
                            .filter(|c| c.merge != Some(false))
                            .map(move |c| ((r + 1, c.column + 1), c.node))
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let shown_cells = cells.iter().map(|(_, cell)| shown(doc, cell)).collect();
            let cells = cells
                .into_iter()
                .map(|(at, cell)| (at, plain(cell)))
                .collect();
            Ok(Entry {
                table,
                text: plain(node),
                shown: shown(doc, node),
                shown_cells,
                objects: objects(node),
                cells,
                format: format(doc, node),
                source: source(doc, &mut numbering, node),
            })
        })
        .collect()
}

/// Pairs blocks of a replaced stretch that are versions of each other,
/// keeping their order.
fn pair(old: &[Entry], new: &[Entry]) -> Vec<(usize, usize)> {
    if old.len() == new.len() || old.len() * new.len() > 10_000 {
        return (0..old.len().min(new.len()))
            .filter(|&i| old[i].table == new[i].table)
            .map(|i| (i, i))
            .collect();
    }
    // One deadline for all pairs, or many long blocks add up.
    let deadline = diff_deadline();
    let score = |i: usize, j: usize| {
        if old[i].table != new[j].table {
            return 0.0;
        }
        let ratio = TextDiff::configure()
            .deadline(deadline)
            .diff_words(&old[i].text, &new[j].text)
            .ratio();
        if ratio > 0.3 { ratio } else { 0.0 }
    };
    let mut best = vec![vec![0.0f32; new.len() + 1]; old.len() + 1];
    let mut scores = vec![vec![0.0f32; new.len()]; old.len()];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            scores[i][j] = score(i, j);
            let mut value = best[i + 1][j].max(best[i][j + 1]);
            if scores[i][j] > 0.0 {
                value = value.max(scores[i][j] + best[i + 1][j + 1]);
            }
            best[i][j] = value;
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        if scores[i][j] > 0.0 && best[i][j] == scores[i][j] + best[i + 1][j + 1] {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if best[i][j] == best[i + 1][j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn at(n: usize, cell: Option<(usize, usize)>) -> String {
    Location::from(Place::Block(n + 1, n + 1, cell)).to_string()
}

fn text_change(at: String, text: &str) -> Change {
    Change {
        at: Some(at),
        text: Some(text.to_owned()),
        ..Change::default()
    }
}

fn changed(old: &Entry, new: &Entry, n: usize, new_doc: &Doc, out: &mut Vec<Difference>) {
    if old.table && new.table {
        let same_shape = old.cells.len() == new.cells.len()
            && old.cells.iter().zip(&new.cells).all(|(a, b)| a.0 == b.0);
        if same_shape && old.shown_cells == new.shown_cells && old.objects != new.objects {
            out.push(Difference {
                at: at(n, None),
                change: "changed",
                before: Some(old.text.clone()),
                after: Some(new.text.clone()),
                label: format!("Table {} · objects", n + 1),
                revert: None,
            });
        } else if same_shape {
            let shown = old.shown_cells.iter().zip(&new.shown_cells);
            for (((cell, before), (_, after)), (typed, now)) in
                old.cells.iter().zip(&new.cells).zip(shown)
            {
                if typed != now {
                    let location = at(n, Some(*cell));
                    // Cells with nested tables can't be addressed line by line.
                    let simple = new_doc
                        .blocks()
                        .ok()
                        .and_then(|b| cell_at(b.get(n)?, cell.0, cell.1).ok())
                        .is_some_and(|c| {
                            c.find("w:tbl").is_none() && c.find("w:txbxContent").is_none()
                        });
                    out.push(Difference {
                        revert: simple.then(|| {
                            let same = old.objects == new.objects;
                            text_change(location.clone(), if same { typed } else { before })
                        }),
                        at: location,
                        change: "changed",
                        before: Some(before.clone()),
                        after: Some(after.clone()),
                        label: format!("Table {} · R{}C{}", n + 1, cell.0, cell.1),
                    });
                }
            }
        } else {
            out.push(Difference {
                at: at(n, None),
                change: "changed",
                before: Some(old.text.clone()),
                after: Some(new.text.clone()),
                label: format!("Table {}", n + 1),
                revert: None,
            });
        }
        return;
    }
    let typed = if old.objects == new.objects {
        &old.shown
    } else {
        &old.text
    };
    let boxed = new_doc
        .blocks()
        .ok()
        .and_then(|b| Some(b.get(n)?.find("w:txbxContent").is_some()))
        .unwrap_or(true);
    out.push(Difference {
        at: at(n, None),
        change: "changed",
        before: Some(old.text.clone()),
        after: Some(new.text.clone()),
        label: format!("Paragraph {}", n + 1),
        revert: (!boxed && old.shown != new.shown).then(|| text_change(at(n, None), typed)),
    });
}

pub fn differences(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    let old_doc = Doc::load(before)?;
    let new_doc = Doc::load(after)?;
    let old = entries(&old_doc)?;
    let new = entries(&new_doc)?;
    let keys = |e: &[Entry]| {
        e.iter()
            .map(|e| format!("{}:{}:{}", u8::from(e.table), e.objects, e.shown))
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for op in diff_ops(similar::Algorithm::Myers, &keys(&old), &keys(&new)) {
        let (a, b) = (op.old_range(), op.new_range());
        if matches!(op, DiffOp::Equal { .. }) {
            for (i, n) in a.zip(b) {
                if old[i].format != new[n].format {
                    out.push(Difference {
                        at: at(n, None),
                        change: "changed",
                        before: Some(old[i].text.clone()),
                        after: Some(new[n].text.clone()),
                        label: format!("Paragraph {} · formatting", n + 1),
                        revert: None,
                    });
                }
            }
            continue;
        }
        let pairs = pair(&old[a.clone()], &new[b.clone()]);
        for &(i, j) in &pairs {
            let n = b.start + j;
            changed(&old[a.start + i], &new[n], n, &new_doc, &mut out);
        }
        for i in 0..a.len() {
            if pairs.iter().any(|p| p.0 == i) {
                continue;
            }
            // Where it was: after the new counterpart of what preceded it.
            let position = pairs
                .iter()
                .rev()
                .find(|p| p.0 < i)
                .map_or(b.start, |p| b.start + p.1 + 1);
            let (anchor, side) = if position < new.len() {
                (position, "before")
            } else {
                (new.len().saturating_sub(1), "after")
            };
            let entry = &old[a.start + i];
            out.push(Difference {
                at: at(anchor.min(new.len().saturating_sub(1)), None),
                change: "removed",
                before: Some(entry.text.clone()),
                after: None,
                label: format!("Removed before paragraph {}", position + 1),
                revert: entry
                    .source
                    .as_ref()
                    .filter(|_| !new.is_empty())
                    .map(|source| Change {
                        at: Some(at(anchor, None)),
                        insert: Some(side.into()),
                        text: Some(source.clone()),
                        ..Change::default()
                    }),
            });
        }
        for j in 0..b.len() {
            if pairs.iter().any(|p| p.1 == j) {
                continue;
            }
            let n = b.start + j;
            out.push(Difference {
                at: at(n, None),
                change: "added",
                before: None,
                after: Some(new[n].text.clone()),
                label: format!("Paragraph {}", n + 1),
                revert: Some(Change {
                    at: Some(at(n, None)),
                    delete: true,
                    ..Change::default()
                }),
            });
        }
    }
    Ok(out)
}
