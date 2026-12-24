//! Block differences between two versions, each with a change that undoes it.
use super::markdown::escape;
use super::model::Numbering;
use super::para::{Dialect, Para};
use super::{Doc, cell_at, paragraphs, rows};
use crate::package::{Node, diff_deadline};
use crate::{Change, Difference, Location, address::Place};
use anyhow::Result;
use similar::{Algorithm, DiffOp, TextDiff};

struct Entry {
    table: bool,
    /// Text of a paragraph, or of each cell with its row and column.
    text: String,
    cells: Vec<((usize, usize), String)>,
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

fn source(doc: &Doc, numbering: &mut Numbering, node: &Node) -> Option<String> {
    let keeps = |p: &Node| !Para::read(p, Dialect::Word).has_objects();
    if !paragraphs(node).into_iter().all(keeps) {
        return None;
    }
    let inline = |p: &Node| {
        let (_, base, heading) = doc.styles.paragraph(p, &doc.theme);
        let mut out = String::new();
        let para = Para::read(p, Dialect::Word);
        for atom in &para.atoms {
            let text = &para.text[atom.range.clone()];
            let trimmed = text.trim();
            if trimmed.is_empty() {
                out.push_str(text);
                continue;
            }
            let mut props = base.clone();
            if let Some(rpr) = atom.run.and_then(|r| r.child("w:rPr")) {
                doc.styles.character(&mut props, rpr, &doc.theme);
            }
            let run = props.run(trimmed);
            let mark = match (run.contains_key("b"), run.contains_key("i")) {
                // A heading is bold without being marked so.
                (true, false) if heading.is_none() => "**",
                (true, true) if heading.is_none() => "***",
                (_, true) => "*",
                _ => "",
            };
            let start = text.len() - text.trim_start().len();
            out.push_str(&text[..start]);
            out.push_str(mark);
            out.push_str(&escape(trimmed));
            out.push_str(mark);
            out.push_str(&text[start + trimmed.len()..]);
        }
        out.replace('\n', " ")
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
        return Some(prefix + &inline(node));
    }
    let grid = rows(node);
    if grid
        .iter()
        .flatten()
        .any(|c| c.span > 1 || c.merge.is_some())
    {
        return None;
    }
    let mut out = String::new();
    for (r, row) in grid.iter().enumerate() {
        let cells: Vec<String> = row
            .iter()
            .map(|c| {
                paragraphs(c.node)
                    .into_iter()
                    .map(inline)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if r == 0 {
            out.push_str(&format!("|{}\n", "---|".repeat(row.len())));
        }
    }
    Some(out)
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
                    .map(|(at, cell)| (at, plain(cell)))
                    .collect()
            } else {
                Vec::new()
            };
            Ok(Entry {
                table,
                text: plain(node),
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
        if same_shape {
            for ((cell, before), (_, after)) in old.cells.iter().zip(&new.cells) {
                if before != after {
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
                        revert: simple.then(|| text_change(location.clone(), before)),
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
        revert: (!boxed).then(|| text_change(at(n, None), &old.text)),
    });
}

pub fn differences(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    let old_doc = Doc::load(before)?;
    let new_doc = Doc::load(after)?;
    let old = entries(&old_doc)?;
    let new = entries(&new_doc)?;
    let keys = |e: &[Entry]| {
        e.iter()
            .map(|e| format!("{}:{}", u8::from(e.table), e.text))
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for op in similar::capture_diff_slices_deadline(
        Algorithm::Myers,
        &keys(&old),
        &keys(&new),
        Some(diff_deadline()),
    ) {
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
