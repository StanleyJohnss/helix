//! Word documents. `p=N` counts the paragraphs and tables of the body, with
//! content controls and tracked insertions transparent.
use crate::package::{Node, Package, Rel, Xml, points};
use crate::{Change, Difference, Excerpt, Location, Match, Opened};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod compare;
mod edit;
pub(crate) mod markdown;
pub(crate) mod model;
pub(crate) mod para;
mod side;
mod write;

use crate::address::{Part, Place};
use model::{Builder, Numbering, Styles, Theme};
use para::{Dialect, Para};

pub struct Doc<'a> {
    pub pkg: Package<'a>,
    pub part: String,
    /// The main document relationships as loaded, before any edits.
    rels: Vec<Rel>,
    pub xml: Xml,
    pub styles: Styles,
    pub theme: Theme,
    /// Display numbers of footnotes and endnotes by (element, ID).
    notes: BTreeMap<(String, String), usize>,
}

impl<'a> Doc<'a> {
    pub fn load(bytes: &'a [u8]) -> Result<Self> {
        let pkg = Package::open(bytes)?;
        let part = pkg.main()?;
        let xml = pkg.xml(&part)?;
        ensure!(xml.root.tag == "w:document", "This isn't a Word document.");
        let rels = pkg.rels(&part)?;
        let styles = Styles::read(&pkg, target(&pkg, &rels, "styles"))?;
        let theme = Theme::read(&pkg, target(&pkg, &rels, "theme"));
        let mut references = Vec::new();
        collect_references(&xml.root, &mut references);
        let mut notes = BTreeMap::new();
        for reference in references {
            let n = notes.len() + 1;
            notes.entry(reference).or_insert(n);
        }
        Ok(Doc {
            pkg,
            part,
            rels,
            xml,
            styles,
            theme,
            notes,
        })
    }

    pub fn body(&self) -> Result<&Node> {
        self.xml
            .root
            .child("w:body")
            .context("The document has no body.")
    }

    pub fn blocks(&self) -> Result<Vec<&Node>> {
        Ok(cell_blocks(self.body()?))
    }

    fn related(&self, kind: &str) -> Option<&str> {
        target(&self.pkg, &self.rels, kind)
    }

    pub fn numbering(&self) -> Result<Numbering> {
        Numbering::read(&self.pkg, self.related("numbering"), &self.styles)
    }

    pub fn note_number(&self, node: &Node) -> Option<usize> {
        let key = (node.tag.clone(), node.attr("w:id")?.to_owned());
        self.notes.get(&key).copied()
    }

    /// How an object reads in text.
    pub fn marker(&self, node: &Node) -> String {
        match node.tag.as_str() {
            "w:footnoteReference" | "w:endnoteReference" => self
                .note_number(node)
                .map_or_else(String::new, |n| format!("[^{n}]")),
            _ => label_marker(node),
        }
    }

    /// What the viewer model shows for an object, which may come back in
    /// text typed there.
    pub fn viewed(&self, node: &Node) -> String {
        match node.tag.as_str() {
            "w:br" => String::new(),
            "w:footnoteReference" | "w:endnoteReference" => self
                .note_number(node)
                .map_or_else(String::new, |n| n.to_string()),
            "m:oMath" | "m:oMathPara" => node.content(),
            _ if node.find("w:txbxContent").is_some() => textbox_paragraphs(node)
                .iter()
                .map(|p| format!("\n{}", Para::read(p, Dialect::Word).text))
                .collect(),
            _ if node.find("a:blip").is_some() || node.find("v:imagedata").is_some() => {
                String::new()
            }
            _ => label_marker(node),
        }
    }

    /// A paragraph with its text boxes, as one line of text.
    pub fn text(&self, node: &Node) -> String {
        let marker = |n: &Node| self.marker(n);
        let mut out = Para::read(node, Dialect::Word).shown(&marker);
        for paragraph in textbox_paragraphs(node) {
            let text = Para::read(paragraph, Dialect::Word).text;
            out.push_str(&format!(" [text box: {text}]"));
        }
        out
    }

    pub fn cell_text(&self, cell: &Node) -> String {
        paragraphs(cell)
            .iter()
            .map(|p| Para::read(p, Dialect::Word).shown(&|n| self.marker(n)))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn label_marker(node: &Node) -> String {
    match node.tag.as_str() {
        "w:br" => String::new(),
        "m:oMath" | "m:oMathPara" => format!("[equation: {}]", node.content()),
        _ => {
            let alt = node
                .find("wp:docPr")
                .and_then(|p| p.attr("descr").or_else(|| p.attr("name")))
                .filter(|a| !a.is_empty());
            if node.find("w:txbxContent").is_some() {
                String::new()
            } else if node.find("c:chart").is_some() {
                "[chart]".into()
            } else if node.find("a:blip").is_some() || node.find("v:imagedata").is_some() {
                alt.map_or("[image]".into(), |a| format!("[image: {a}]"))
            } else {
                "[drawing]".into()
            }
        }
    }
}

fn target<'a>(pkg: &Package, rels: &'a [Rel], kind: &str) -> Option<&'a str> {
    rels.iter()
        .find(|r| r.kind == kind && !r.external && pkg.has(&r.target))
        .map(|r| r.target.as_str())
}

/// Writers need the current relationships after adding package parts.
fn related(pkg: &Package, part: &str, kind: &str) -> Result<Option<String>> {
    Ok(target(pkg, &pkg.rels(part)?, kind).map(str::to_owned))
}

fn collect_references(node: &Node, out: &mut Vec<(String, String)>) {
    for kid in &node.kids {
        match kid.tag.as_str() {
            "w:del" | "w:moveFrom" | "mc:Fallback" => {}
            "w:footnoteReference" | "w:endnoteReference" => {
                if let Some(id) = kid.attr("w:id") {
                    out.push((kid.tag.clone(), id.to_owned()));
                }
            }
            _ => collect_references(kid, out),
        }
    }
}

/// Elements that only wrap the content around them.
fn wrapper(tag: &str) -> bool {
    matches!(
        tag,
        "w:sdt" | "w:sdtContent" | "w:customXml" | "w:smartTag" | "w:ins" | "w:moveTo"
    )
}

fn flatten<'a>(node: &'a Node, wanted: &[&str], out: &mut Vec<&'a Node>) {
    for kid in &node.kids {
        if wanted.contains(&kid.tag.as_str()) {
            out.push(kid);
        } else if wrapper(&kid.tag) {
            flatten(kid, wanted, out);
        } else if kid.tag == "mc:AlternateContent"
            && let Some(choice) = kid.choice()
        {
            flatten(choice, wanted, out);
        }
    }
}

/// The paragraphs and tables of a body or cell.
pub fn cell_blocks(node: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    flatten(node, &["w:p", "w:tbl"], &mut out);
    out
}

pub struct Cell<'a> {
    pub node: &'a Node,
    pub column: usize,
    pub span: usize,
    /// `Some(true)` starts a vertical merge and `Some(false)` continues it.
    pub merge: Option<bool>,
}

pub fn rows(table: &Node) -> Vec<Vec<Cell<'_>>> {
    let mut lines = Vec::new();
    flatten(table, &["w:tr"], &mut lines);
    lines
        .into_iter()
        .filter(|row| row.path(&["w:trPr", "w:del"]).is_none())
        .map(|row| {
            let number = |n: Option<&Node>| n.and_then(|n| n.num("w:val"));
            let mut column = number(row.path(&["w:trPr", "w:gridBefore"]))
                .unwrap_or(0.0)
                .clamp(0.0, 1000.0) as usize;
            let mut cells = Vec::new();
            flatten(row, &["w:tc"], &mut cells);
            cells
                .into_iter()
                .map(|node| {
                    let span = number(node.path(&["w:tcPr", "w:gridSpan"]))
                        .unwrap_or(1.0)
                        .clamp(1.0, 1000.0) as usize;
                    let merge = node
                        .path(&["w:tcPr", "w:vMerge"])
                        .map(|m| m.attr("w:val") == Some("restart"));
                    let cell = Cell {
                        node,
                        column,
                        span,
                        merge,
                    };
                    column += span;
                    cell
                })
                .collect()
        })
        .collect()
}

/// The cell covering a row and grid column, both counted from 1.
pub fn cell_at(table: &Node, row: usize, column: usize) -> Result<&Node> {
    ensure!(table.tag == "w:tbl", "That block isn't a table.");
    let rows = rows(table);
    let mut index = row - 1;
    loop {
        let cell = rows
            .get(index)
            .and_then(|r| {
                r.iter()
                    .find(|c| (c.column..c.column + c.span).contains(&(column - 1)))
            })
            .context("The table has no such cell.")?;
        match cell.merge {
            // A merged cell is addressed by any of its places.
            Some(false) if index > 0 => index -= 1,
            _ => return Ok(cell.node),
        }
    }
}

/// Every paragraph below a block, including those in cells and text boxes.
pub fn paragraphs(node: &Node) -> Vec<&Node> {
    fn walk<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
        if node.tag == "w:p" {
            out.push(node);
        }
        for kid in &node.kids {
            if !matches!(kid.tag.as_str(), "w:del" | "w:moveFrom" | "mc:Fallback") {
                walk(kid, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(node, &mut out);
    out
}

pub fn textbox_paragraphs(node: &Node) -> Vec<&Node> {
    let mut all = paragraphs(node);
    if node.tag == "w:p" {
        all.remove(0);
    }
    if node.tag == "w:p" || node.find("w:txbxContent").is_some() {
        all
    } else {
        Vec::new()
    }
}

pub fn open(bytes: &[u8]) -> Result<Opened> {
    let doc = Doc::load(bytes)?;
    let body = doc.body()?;
    let mut builder = Builder::new(&doc, doc.numbering()?);
    let mut blocks = Vec::new();
    for (n, node) in doc.blocks()?.into_iter().enumerate() {
        builder.block(node, Some(n + 1), &mut blocks);
    }

    let section = body.child("w:sectPr");
    let size = |tag: &str, key: &str, default: f64| {
        section
            .and_then(|s| s.child(tag))
            .and_then(|n| n.num(key))
            .map_or(default, |v| points(v * 635.0))
    };
    let page = json!({
        "w": size("w:pgSz", "w:w", 612.0),
        "h": size("w:pgSz", "w:h", 792.0),
        "top": size("w:pgMar", "w:top", 72.0),
        "right": size("w:pgMar", "w:right", 72.0),
        "bottom": size("w:pgMar", "w:bottom", 72.0),
        "left": size("w:pgMar", "w:left", 72.0),
    });
    let mut model = json!({"kind": "docx", "page": page, "blocks": blocks});

    let sides = side::all(&doc)?;
    let mut sections = Vec::new();
    body.collect("w:sectPr", &mut sections);
    if sections.len() > 1 {
        builder
            .approximate
            .insert("Sections share the last page setup.".into());
    }
    if sections.iter().any(|s| {
        s.child("w:cols")
            .and_then(|c| c.num("w:num"))
            .unwrap_or(1.0)
            > 1.0
    }) {
        builder
            .approximate
            .insert("Columns are shown as one.".into());
    }
    for (key, reference) in [
        ("header", "w:headerReference"),
        ("footer", "w:footerReference"),
    ] {
        let id = sections.iter().rev().find_map(|s| {
            s.all(reference)
                .find(|r| r.attr("w:type") == Some("default"))
                .and_then(|r| r.attr("r:id"))
        });
        let part = id
            .and_then(|id| doc.rels.iter().find(|r| r.id == id))
            .map(|r| r.target.as_str());
        let Some(part) = part.filter(|p| doc.pkg.has(p)) else {
            continue;
        };
        let xml = doc.pkg.xml(part)?;
        builder.rels = doc.pkg.rels(part)?.into();
        let mut out = Vec::new();
        for (n, node) in cell_blocks(&xml.root).into_iter().enumerate() {
            builder.block(node, Some(n + 1), &mut out);
        }
        model[key] = out.into();
        // Which header this is, for places such as `header=2&p=1`.
        if let Some(side) = sides.iter().find(|s| s.name == part) {
            model[format!("{key}Part")] = side.number.into();
        }
    }

    let mut notes: Vec<(usize, Value)> = Vec::new();
    for (element, kind) in [("w:footnote", "footnotes"), ("w:endnote", "endnotes")] {
        let Some(part) = doc.related(kind) else {
            continue;
        };
        let xml = doc.pkg.xml(part)?;
        builder.rels = doc.pkg.rels(part)?.into();
        for note in xml.root.all(element) {
            let key = note
                .attr("w:id")
                .map(|id| (format!("{element}Reference"), id.to_owned()));
            let Some(&n) = key.and_then(|k| doc.notes.get(&k)) else {
                continue;
            };
            let mut out = Vec::new();
            for node in cell_blocks(note) {
                builder.paragraph(node, None, &mut out);
            }
            let mut runs: Vec<Value> = Vec::new();
            for block in out {
                if !runs.is_empty() {
                    runs.push(json!({"t": "\n"}));
                }
                runs.extend(block["runs"].as_array().cloned().unwrap_or_default());
            }
            notes.push((n, json!({"n": n, "runs": runs})));
        }
    }
    if !notes.is_empty() {
        notes.sort_by_key(|n| n.0);
        model["notes"] = notes.into_iter().map(|n| n.1).collect();
    }
    if !builder.approximate.is_empty() {
        model["approximate"] = builder.approximate.iter().cloned().collect();
    }
    Ok(Opened {
        model,
        media: builder.media,
    })
}

/// First and last block, and a cell as (row, column).
pub type Range = (usize, usize, Option<(usize, usize)>);

pub fn place(at: &Location, total: usize) -> Result<Range> {
    let Place::Block(from, to, cell) = at.place else {
        bail!("Word places look like p=12, p=12-15, p=12&cell=2,3, header=1&p=1 or note=3.");
    };
    ensure!(from <= total, "The document has {total} blocks.");
    Ok((from, to.min(total), cell))
}

pub fn read(bytes: &[u8], at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    let doc = Doc::load(bytes)?;
    if let Some(Place::Part(part, number, block, cell)) = at.map(|at| &at.place) {
        return read_side(&doc, *part, *number, *block, *cell, limit);
    }
    let blocks = doc.blocks()?;
    let total = blocks.len();
    let (from, to, only) = match at {
        Some(at) if at.place != Place::Whole => place(at, total)?,
        _ => (1, total, None),
    };
    let mut numbering = doc.numbering()?;
    let mut text = String::new();
    let mut next = None;
    for (n, node) in blocks.iter().enumerate() {
        let n = n + 1;
        // Markers depend on every paragraph before this one.
        let unit = if node.tag == "w:p" {
            let (props, _, heading) = doc.styles.paragraph(node, &doc.theme);
            let marker = props
                .num
                .as_deref()
                .and_then(|id| numbering.next(id, props.level.unwrap_or(0)));
            let prefix = match (heading, marker) {
                (Some(level), _) => format!("{} ", "#".repeat(level.min(6))),
                (None, Some((marker, _))) => format!(
                    "{}{} ",
                    "  ".repeat(props.level.unwrap_or(0)),
                    if marker == "•" { "-" } else { &marker }
                ),
                _ => String::new(),
            };
            format!("[p={n}] {prefix}{}\n", doc.text(node))
        } else {
            let grid = rows(node);
            for paragraph in paragraphs(node) {
                let (props, ..) = doc.styles.paragraph(paragraph, &doc.theme);
                if let Some(id) = props.num.as_deref() {
                    numbering.next(id, props.level.unwrap_or(0));
                }
            }
            let columns = grid
                .iter()
                .map(|r| r.last().map_or(0, |c| c.column + c.span))
                .max()
                .unwrap_or(0);
            let mut unit = match only {
                Some(_) => String::new(),
                None => format!("[p={n}] Table {}x{columns}\n", grid.len()),
            };
            for (r, row) in grid.iter().enumerate() {
                for cell in row.iter().filter(|c| c.merge != Some(false)) {
                    let here = (r + 1, cell.column + 1);
                    if let Some(wanted) = only
                        && !std::ptr::eq(cell_at(node, wanted.0, wanted.1)?, cell.node)
                    {
                        continue;
                    }
                    let content = doc.cell_text(cell.node);
                    unit.push_str(&format!("[p={n}&cell={},{}] {content}\n", here.0, here.1));
                }
            }
            unit
        };
        if n < from || n > to {
            continue;
        }
        if text.len() + unit.len() > limit {
            if text.is_empty() {
                let mut end = limit.min(unit.len());
                while !unit.is_char_boundary(end) {
                    end -= 1;
                }
                text.push_str(&unit[..end]);
                text.push_str(if node.tag == "w:tbl" {
                    "\n[cut: read the other cells as p=N&cell=row,column]\n"
                } else {
                    "\n[cut]\n"
                });
                next = (n < to).then(|| format!("p={}", n + 1));
            } else {
                next = Some(format!("p={n}"));
            }
            break;
        }
        text.push_str(&unit);
    }
    Ok(Excerpt { text, next, total })
}

/// One header, footer or note, or a paragraph or cell of it.
fn read_side(
    doc: &Doc,
    part: Part,
    number: usize,
    block: usize,
    cell: Option<(usize, usize)>,
    limit: usize,
) -> Result<Excerpt> {
    let sides = side::all(doc)?;
    let side = side::find(&sides, part, number)?;
    let xml = doc.pkg.xml(&side.name)?;
    let blocks = side.blocks(&xml);
    let total = blocks.len();
    ensure!(block <= total, "That {} has {total} blocks.", part.name());
    // A merged cell is read by any of its places, as in the body.
    let only = match cell {
        Some((row, column)) => {
            let table = block.checked_sub(1).and_then(|b| blocks.get(b));
            let table = table.context("Say which table, such as p=1.")?;
            Some(cell_at(table, row, column)?)
        }
        None => None,
    };
    let mut text = String::new();
    for unit in side.units(&xml) {
        if block > 0 && unit.block != block || only.is_some_and(|c| !std::ptr::eq(c, unit.node)) {
            continue;
        }
        let at = Location::from(side.place(unit.block, unit.cell));
        let line = format!("[{at}] {}\n", doc.unit_text(unit.node).trim());
        if text.len() + line.len() > limit {
            let mut end = (limit - text.len()).min(line.len());
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(&line[..end]);
            text.push_str("\n[cut]\n");
            break;
        }
        text.push_str(&line);
    }
    Ok(Excerpt {
        text,
        next: None,
        total,
    })
}

/// The text around the first case-insensitive match.
pub(crate) fn snippet(text: &str, query: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find(&query.to_lowercase())?;
    let chars: Vec<char> = text.chars().collect();
    let at = lower[..at].chars().count().min(chars.len());
    let start = at.saturating_sub(60);
    let end = (at + query.chars().count() + 100).min(chars.len());
    Some(chars[start..end].iter().collect())
}

pub fn search(bytes: &[u8], query: &str, limit: usize) -> Result<Vec<Match>> {
    ensure!(!query.is_empty(), "Search for some text.");
    let doc = Doc::load(bytes)?;
    let mut out = Vec::new();
    for (n, node) in doc.blocks()?.into_iter().enumerate() {
        let mut units = Vec::new();
        if node.tag == "w:p" {
            units.push((Place::Block(n + 1, n + 1, None), doc.text(node)));
        } else {
            for (r, row) in rows(node).iter().enumerate() {
                for cell in row.iter().filter(|c| c.merge != Some(false)) {
                    let place = Place::Block(n + 1, n + 1, Some((r + 1, cell.column + 1)));
                    units.push((place, doc.cell_text(cell.node)));
                }
            }
        }
        for (place, text) in units {
            if out.len() >= limit {
                return Ok(out);
            }
            if let Some(text) = snippet(&text, query) {
                out.push(Match {
                    at: Location::from(place).to_string(),
                    text,
                });
            }
        }
    }
    let sides = side::all(&doc)?;
    let parts = side::load(&doc, &sides);
    for side in &sides {
        let Some(xml) = parts.get(&side.name) else {
            continue;
        };
        for unit in side.units(xml) {
            if out.len() >= limit {
                return Ok(out);
            }
            if let Some(text) = snippet(doc.unit_text(unit.node).trim(), query) {
                out.push(Match {
                    at: Location::from(side.place(unit.block, unit.cell)).to_string(),
                    text,
                });
            }
        }
    }
    Ok(out)
}

pub fn edit(bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    edit::apply(bytes, changes)
}

pub fn compare(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    compare::differences(before, after)
}

pub fn create(content: &Value, images: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    write::create(content, images)
}
