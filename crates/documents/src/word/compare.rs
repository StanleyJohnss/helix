//! Block differences between two versions, each with a change that undoes it.
use super::edit::has_section;
use super::markdown::{self, Block, Span, escape};
use super::model::Numbering;
use super::para::{Dialect, Kind, Para};
use super::{Doc, label_marker, paragraphs, rows, side};
use crate::package::{Node, Rel, Xml, diff_deadline, diff_ops};
use crate::{Change, Difference, Location, address::Part, address::Place};
use anyhow::Result;
use similar::{DiffOp, TextDiff};
use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

/// A paragraph or a cell as far as a text change can restore it.
struct Side {
    /// The text `edit` sees, without object markers.
    text: String,
    /// The text between one object marker and the next, in every paragraph.
    /// `UNMARKED` stands for an object without a marker.
    stretches: Vec<String>,
    markers: Vec<String>,
    /// How long each paragraph is, which tells a new paragraph from a line
    /// break.
    lengths: Vec<usize>,
    /// What pictures, notes and equations hold, which no text change brings
    /// back.
    objects: String,
    /// Where the links lead, and the text each covers.
    links: Vec<(String, String)>,
    /// The text inside each link or field.
    bounds: Vec<String>,
}

/// Where a page break or text box sits. XML 1.0 text can't hold it.
const UNMARKED: char = '\u{1}';

impl Side {
    /// This text with the objects named as `other`, the version being edited,
    /// names them. Only for versions with the same objects.
    fn typed(&self, other: &Side) -> String {
        let mut out = String::new();
        for (i, stretch) in self.stretches.iter().enumerate() {
            out.push_str(stretch);
            if i + 1 < self.stretches.len() {
                out.push_str(other.markers.get(i).map_or("", String::as_str));
            }
        }
        out.replace(UNMARKED, "")
    }

    fn restores(&self, new: &Side) -> bool {
        let targets = |s: &Side| s.links.iter().map(|l| l.0.clone()).collect::<Vec<_>>();
        self.stretches != new.stretches
            && self.objects == new.objects
            && targets(self) == targets(new)
    }

    /// Whether only making a text change can tell if it brings this back.
    fn unsure(&self, new: &Side) -> bool {
        let loose =
            |s: &Side| s.text.contains('\n') || s.stretches.iter().any(|t| t.contains(UNMARKED));
        loose(self) || loose(new) || self.links != new.links || self.bounds != new.bounds
    }
}

/// Row and column of a cell, or none for a paragraph.
type CellAt = Option<(usize, usize)>;

struct Cell {
    at: (usize, usize),
    side: Side,
    /// Without nested tables and text boxes, which have no address.
    simple: bool,
}

struct Entry {
    table: bool,
    side: Side,
    cells: Vec<Cell>,
    boxed: bool,
    /// What the text looks like, to notice formatting changes.
    format: String,
    /// Markdown that restores a removed block. `None` if it would lose an object.
    source: Option<String>,
}

/// Resolves what a document's objects and links point at.
struct Targets<'a, 'd> {
    doc: &'d Doc<'a>,
    rels: Vec<Rel>,
    parts: BTreeMap<String, u64>,
}

impl<'a, 'd> Targets<'a, 'd> {
    fn new(doc: &'d Doc<'a>) -> Result<Self> {
        Ok(Targets {
            doc,
            rels: doc.pkg.rels(&doc.part)?,
            parts: BTreeMap::new(),
        })
    }

    fn link(&self, node: &Node) -> String {
        match (node.attr("r:id"), node.attr("w:anchor")) {
            (Some(id), anchor) => {
                let target = self.rels.iter().find(|r| r.id == id);
                format!(
                    "{}#{}",
                    target.map_or("", |r| r.target.as_str()),
                    anchor.unwrap_or_default()
                )
            }
            (None, Some(anchor)) => format!("#{anchor}"),
            // A field instruction.
            _ => node.attr("w:instr").unwrap_or_default().to_owned(),
        }
    }

    /// The contents of everything an object points at.
    fn referred(&mut self, node: &Node, out: &mut String) {
        for (name, value) in &node.attrs {
            if !name.starts_with("r:") {
                continue;
            }
            let Some(rel) = self.rels.iter().find(|r| &r.id == value) else {
                continue;
            };
            if rel.external {
                out.push_str(&rel.target);
                continue;
            }
            let pkg = &self.doc.pkg;
            let hash = *self.parts.entry(rel.target.clone()).or_insert_with(|| {
                let mut hasher = DefaultHasher::new();
                pkg.read(&rel.target).ok().hash(&mut hasher);
                hasher.finish()
            });
            out.push_str(&format!("{hash:x}"));
        }
        for kid in &node.kids {
            self.referred(kid, out);
        }
    }

    fn side(&mut self, node: &Node) -> Side {
        let mut side = Side {
            text: String::new(),
            stretches: vec![String::new()],
            markers: Vec::new(),
            lengths: Vec::new(),
            objects: String::new(),
            links: Vec::new(),
            bounds: Vec::new(),
        };
        for (i, paragraph) in paragraphs(node).into_iter().enumerate() {
            if i > 0 {
                side.text.push('\n');
                if let Some(last) = side.stretches.last_mut() {
                    last.push('\n');
                }
            }
            let para = Para::read(paragraph, Dialect::Word);
            side.text.push_str(&para.text);
            side.lengths.push(para.text.len());
            let mut link = None;
            let mut bound = None;
            for atom in &para.atoms {
                let key = atom.bound.as_ref().map(|b| &b.key);
                if key.is_some() && key != bound {
                    side.bounds.push(String::new());
                }
                bound = key;
                if key.is_some()
                    && let Some(covered) = side.bounds.last_mut()
                {
                    covered.push_str(&para.text[atom.range.clone()]);
                }
                if let Some(node) = atom.link
                    && link != Some(node.span.start)
                {
                    link = Some(node.span.start);
                    side.links.push((self.link(node), String::new()));
                }
                if atom.link.is_some()
                    && let Some((_, covered)) = side.links.last_mut()
                {
                    covered.push_str(&para.text[atom.range.clone()]);
                }
                if atom.kind != Kind::Object {
                    if let Some(last) = side.stretches.last_mut() {
                        last.push_str(&para.text[atom.range.clone()]);
                    }
                    continue;
                }
                let marker = self.doc.marker(atom.node);
                if !marker.is_empty() {
                    side.markers.push(marker);
                    side.stretches.push(String::new());
                } else if let Some(last) = side.stretches.last_mut() {
                    last.push(UNMARKED);
                }
                // What a note says is compared as a place of its own.
                let content = atom.node.content();
                side.objects.push_str(&format!(
                    "{}{}{}{content}",
                    atom.node.tag,
                    label_marker(atom.node),
                    atom.node.attr("w:type").unwrap_or_default(),
                ));
                self.referred(atom.node, &mut side.objects);
                side.objects.push(';');
            }
        }
        side
    }
}

/// `xml` is the part that holds `node`.
fn format(targets: &Targets, xml: &Xml, node: &Node) -> String {
    let mut out = String::new();
    for paragraph in paragraphs(node) {
        if let Some(ppr) = paragraph.child("w:pPr") {
            for kid in &ppr.kids {
                if !matches!(kid.tag.as_str(), "" | "w:rPr" | "w:sectPr" | "w:pPrChange") {
                    out.push_str(xml.raw(kid));
                }
            }
        }
        // Splitting runs alone isn't a change.
        let mut last = ("", String::new());
        for atom in &Para::read(paragraph, Dialect::Word).atoms {
            let rpr = atom
                .run
                .and_then(|r| r.child("w:rPr"))
                .map_or("", |p| xml.raw(p));
            let mut link = atom.link.map_or_else(String::new, |l| targets.link(l));
            if atom.bound.is_some() {
                link.push_str(" inside");
            }
            if !atom.range.is_empty() && (rpr, &link) != (last.0, &last.1) {
                out.push_str(rpr);
                out.push_str(&link);
                out.push_str(&atom.range.start.to_string());
                last = (rpr, link);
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

fn source(doc: &Doc, rels: &[Rel], numbering: &mut Numbering, node: &Node) -> Option<String> {
    let keeps = |p: &Node| {
        !Para::read(p, Dialect::Word).has_objects()
            && p.find("w:fldChar").is_none()
            && p.find("w:fldSimple").is_none()
    };
    if !paragraphs(node).into_iter().all(keeps) {
        return None;
    }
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
    let mut expected = Vec::new();
    for (r, row) in grid.iter().enumerate() {
        let mut cells = Vec::new();
        let mut reads = Vec::new();
        for c in row {
            let mut all = Vec::new();
            for (i, p) in paragraphs(c.node).into_iter().enumerate() {
                if i > 0 {
                    all.push(("\n".to_owned(), Marks::default()));
                }
                all.extend(pieces(p)?);
            }
            cells.push(line("", &all)?);
            reads.push(characters(
                all.iter().map(|(t, m)| (t.as_str(), m.link.as_deref())),
            ));
        }
        expected.push(reads);
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if r == 0 {
            out.push_str(&format!("|{}\n", "---|".repeat(row.len())));
        }
    }
    // Uneven rows would come back padded with cells the table didn't have.
    let even = grid.windows(2).all(|w| w[0].len() == w[1].len());
    // A `|` in a link would split its cell, so the whole table is read back.
    let same = match markdown::parse(&out, false).as_slice() {
        [Block::Table(rows)] => rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|spans| {
                        characters(spans.iter().map(|s| (s.text.as_str(), s.link.as_deref())))
                    })
                    .collect::<Vec<_>>()
            })
            .eq(expected),
        _ => false,
    };
    (even && same).then_some(out)
}

fn characters<'t>(
    spans: impl Iterator<Item = (&'t str, Option<&'t str>)>,
) -> Vec<(char, Option<String>)> {
    spans
        .flat_map(|(text, link)| text.chars().map(move |c| (c, link.map(str::to_owned))))
        .collect()
}

fn entries(doc: &Doc) -> Result<Vec<Entry>> {
    let mut numbering = doc.numbering()?;
    let mut targets = Targets::new(doc)?;
    doc.blocks()?
        .into_iter()
        .map(|node| {
            let table = node.tag == "w:tbl";
            let mut cells = Vec::new();
            if table {
                for (r, row) in rows(node).iter().enumerate() {
                    for c in row.iter().filter(|c| c.merge != Some(false)) {
                        cells.push(Cell {
                            at: (r + 1, c.column + 1),
                            side: targets.side(c.node),
                            simple: c.node.find("w:tbl").is_none()
                                && c.node.find("w:txbxContent").is_none(),
                        });
                    }
                }
            }
            Ok(Entry {
                table,
                side: targets.side(node),
                cells,
                boxed: node.find("w:txbxContent").is_some(),
                format: format(&targets, &doc.xml, node),
                source: source(doc, &targets.rels, &mut numbering, node),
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
            .diff_words(&old[i].side.text, &new[j].side.text)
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

/// An undo to try out: its difference, the text it should bring back, and where.
struct Trial<'e> {
    difference: usize,
    old: &'e Side,
    block: usize,
    cell: CellAt,
}

/// Drops each undo that would not put unmarked objects, links and paragraph
/// breaks back where they were. All are made on one copy, since loading the
/// document for each would be slow.
fn try_out(after: &[u8], trials: &[Trial], out: &mut [Difference]) {
    let kept = |trials: &[Trial], out: &[Difference]| -> Result<Vec<bool>> {
        let changes: Vec<Change> = trials
            .iter()
            .filter_map(|t| out[t.difference].revert.clone())
            .collect();
        let copy = super::edit::apply(after, &changes)?;
        let doc = Doc::load(&copy)?;
        let mut targets = Targets::new(&doc)?;
        let blocks = doc.blocks()?;
        Ok(trials
            .iter()
            .map(|t| {
                let node = blocks.get(t.block).copied().and_then(|b| match t.cell {
                    Some((row, column)) => super::cell_at(b, row, column).ok(),
                    None => Some(b),
                });
                node.is_some_and(|node| {
                    let back = targets.side(node);
                    back.stretches == t.old.stretches
                        && back.lengths == t.old.lengths
                        && back.links == t.old.links
                        && back.bounds == t.old.bounds
                })
            })
            .collect())
    };
    if trials.is_empty() {
        return;
    }
    // If one of them is refused, a few can still be tried alone.
    let kept = kept(trials, out).unwrap_or_else(|_| {
        (0..trials.len())
            .map(|i| i < 20 && matches!(kept(&trials[i..=i], out).as_deref(), Ok([true])))
            .collect()
    });
    for (trial, kept) in trials.iter().zip(kept) {
        if !kept {
            out[trial.difference].revert = None;
        }
    }
}

fn changed<'e>(
    old: &'e Entry,
    new: &Entry,
    n: usize,
    trials: &mut Vec<Trial<'e>>,
    out: &mut Vec<Difference>,
) {
    let mut push = |cell: CellAt, label: String, old: &'e Side, new: &Side, restores: bool| {
        let at = at(n, cell);
        if restores && old.unsure(new) {
            trials.push(Trial {
                difference: out.len(),
                old,
                block: n,
                cell,
            });
        }
        out.push(Difference {
            revert: restores.then(|| text_change(at.clone(), &old.typed(new))),
            at,
            change: "changed",
            before: Some(old.text.clone()),
            after: Some(new.text.clone()),
            label,
        });
    };
    if old.table && new.table {
        let same_shape = old.cells.len() == new.cells.len()
            && old.cells.iter().zip(&new.cells).all(|(a, b)| a.at == b.at);
        if !same_shape {
            let label = format!("Table {}", n + 1);
            push(None, label, &old.side, &new.side, false);
            return;
        }
        for (before, after) in old.cells.iter().zip(&new.cells) {
            let (a, b) = (&before.side, &after.side);
            if a.stretches != b.stretches || a.objects != b.objects || a.links != b.links {
                let (row, column) = before.at;
                let label = format!("Table {} · R{row}C{column}", n + 1);
                let restores = after.simple && a.restores(b);
                push(Some(before.at), label, a, b, restores);
            }
        }
        return;
    }
    let label = format!("Paragraph {}", n + 1);
    let restores = !new.boxed && old.side.restores(&new.side);
    push(None, label, &old.side, &new.side, restores);
}

/// A paragraph or cell of a header, footer or note.
struct Line {
    place: Place,
    side: Side,
    /// The only paragraph at its place, which a text change can restore.
    single: bool,
    key: String,
    format: String,
}

fn lines(doc: &Doc, sides: &[side::Side], part: Part) -> Vec<Line> {
    let selected = sides.iter().filter(|s| s.part == part);
    let parts = side::load(doc, selected.clone());
    let mut targets = Targets {
        doc,
        rels: Vec::new(),
        parts: BTreeMap::new(),
    };
    let mut out = Vec::new();
    let mut loaded = "";
    for found in selected {
        let Some(xml) = parts.get(&found.name) else {
            continue;
        };
        // Notes share a part. Damaged relationships only cost its links and
        // pictures, so the words are still compared.
        if loaded != found.name {
            targets.rels = doc.pkg.rels(&found.name).unwrap_or_default();
            loaded = &found.name;
        }
        for unit in found.units(xml) {
            let side = targets.side(unit.node);
            // Empty paragraphs are layout.
            if side.text.trim().is_empty() && side.objects.is_empty() {
                continue;
            }
            let key = format!("{}:{}", side.stretches.join("\u{0}"), side.objects);
            out.push(Line {
                place: found.place(unit.block, unit.cell),
                single: side.lengths.len() == 1,
                side,
                key,
                format: format(&targets, xml, unit.node),
            });
        }
    }
    out
}

/// What differs in headers, footers and notes. Each kind is one run of lines,
/// so a note added early doesn't make every later one look changed.
fn outside_the_body(old: &Doc, new: &Doc) -> Result<Vec<Difference>> {
    // Index notes once per document. Load their XML only for the notes pass.
    let old_sides = side::all(old)?;
    let new_sides = side::all(new)?;
    let mut out = Vec::new();
    for part in [Part::Header, Part::Footer, Part::Note] {
        let before = lines(old, &old_sides, part);
        let after = lines(new, &new_sides, part);
        let keys = |l: &[Line]| l.iter().map(|l| l.key.clone()).collect::<Vec<_>>();
        let mut name = part.name().to_owned();
        name[..1].make_ascii_uppercase();
        let difference = |change, was: Option<&Line>, is: Option<&Line>, near: usize| {
            // Something removed points at what is there now, or at the body
            // if nothing of its kind is left.
            let place = is
                .or_else(|| after.get(near.min(after.len().saturating_sub(1))))
                .map_or(Place::Block(1, 1, None), |l| l.place.clone());
            let number = match is.or(was).map(|l| &l.place) {
                Some(Place::Part(_, n, ..)) => *n,
                _ => 1,
            };
            let revert = was.zip(is).and_then(|(was, is)| {
                let safe = was.single
                    && is.single
                    && was.side.restores(&is.side)
                    && !was.side.unsure(&is.side);
                safe.then(|| {
                    text_change(
                        Location::from(is.place.clone()).to_string(),
                        &was.side.typed(&is.side),
                    )
                })
            });
            Difference {
                at: Location::from(place).to_string(),
                change,
                before: was.map(|l| l.side.text.trim().to_owned()),
                after: is.map(|l| l.side.text.trim().to_owned()),
                label: format!("{name} {number}"),
                revert,
            }
        };
        for op in diff_ops(similar::Algorithm::Myers, &keys(&before), &keys(&after)) {
            let (a, b) = (op.old_range(), op.new_range());
            if matches!(op, DiffOp::Equal { .. }) {
                for (i, n) in a.zip(b) {
                    if before[i].format != after[n].format {
                        let mut found = difference("changed", Some(&before[i]), Some(&after[n]), 0);
                        found.label.push_str(" · formatting");
                        found.revert = None;
                        out.push(found);
                    }
                }
                continue;
            }
            let paired = a.len().min(b.len());
            for i in 0..paired {
                let (was, is) = (&before[a.start + i], &after[b.start + i]);
                out.push(difference("changed", Some(was), Some(is), 0));
            }
            for was in &before[a.start + paired..a.end] {
                out.push(difference("removed", Some(was), None, b.end));
            }
            for is in &after[b.start + paired..b.end] {
                out.push(difference("added", None, Some(is), 0));
            }
        }
    }
    Ok(out)
}

pub fn differences(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    let old_doc = Doc::load(before)?;
    let new_doc = Doc::load(after)?;
    let old = entries(&old_doc)?;
    let new = entries(&new_doc)?;
    let blocks = new_doc.blocks()?;
    let keys = |e: &[Entry]| {
        e.iter()
            .map(|e| {
                let side = &e.side;
                let text = side.stretches.join("\u{0}");
                // Which cell holds what, since a table's text runs together.
                let cells: String = e
                    .cells
                    .iter()
                    .map(|c| format!("{:?}{:?}", c.at, c.side.stretches))
                    .collect();
                format!("{}:{}:{text}:{cells}", u8::from(e.table), side.objects)
            })
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    let mut trials = Vec::new();
    for op in diff_ops(similar::Algorithm::Myers, &keys(&old), &keys(&new)) {
        let (a, b) = (op.old_range(), op.new_range());
        if matches!(op, DiffOp::Equal { .. }) {
            for (i, n) in a.zip(b) {
                if old[i].format != new[n].format {
                    out.push(Difference {
                        at: at(n, None),
                        change: "changed",
                        before: Some(old[i].side.text.clone()),
                        after: Some(new[n].side.text.clone()),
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
            changed(&old[a.start + i], &new[n], n, &mut trials, &mut out);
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
                before: Some(entry.side.text.clone()),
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
                after: Some(new[n].side.text.clone()),
                label: format!("Paragraph {}", n + 1),
                // Deleting it would leave an empty paragraph with the section break.
                revert: (!has_section(blocks[n])).then(|| Change {
                    at: Some(at(n, None)),
                    delete: true,
                    ..Change::default()
                }),
            });
        }
    }
    try_out(after, &trials, &mut out);
    out.extend(outside_the_body(&old_doc, &new_doc)?);
    Ok(out)
}
