//! Headers, footers, footnotes and endnotes: the text of a Word document that
//! lives outside its body. Headers and footers count from 1 in the order the
//! sections name them. A note has the number the body shows for it.
use super::para::{Dialect, Para};
use super::{Doc, cell_blocks, related, rows};
use crate::address::{Part, Place};
use crate::package::{Node, Xml};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

pub struct Side {
    pub part: Part,
    pub number: usize,
    /// The package part that holds it.
    pub name: String,
    /// For a note, its element and ID inside that part.
    note: Option<(&'static str, String)>,
}

/// A paragraph or a cell of one of these, with its place.
pub struct Unit<'x> {
    pub block: usize,
    pub cell: Option<(usize, usize)>,
    pub node: &'x Node,
}

impl Side {
    pub fn blocks<'x>(&self, xml: &'x Xml) -> Vec<&'x Node> {
        match &self.note {
            Some((tag, id)) => xml
                .root
                .all(tag)
                .find(|n| n.attr("w:id") == Some(id))
                .map_or_else(Vec::new, cell_blocks),
            None => cell_blocks(&xml.root),
        }
    }

    pub fn place(&self, block: usize, cell: Option<(usize, usize)>) -> Place {
        Place::Part(self.part, self.number, block, cell)
    }

    pub fn units<'x>(&self, xml: &'x Xml) -> Vec<Unit<'x>> {
        let mut out = Vec::new();
        for (n, node) in self.blocks(xml).into_iter().enumerate() {
            let block = n + 1;
            if node.tag == "w:p" {
                out.push(Unit {
                    block,
                    cell: None,
                    node,
                });
                continue;
            }
            for (r, row) in rows(node).into_iter().enumerate() {
                for c in row.into_iter().filter(|c| c.merge != Some(false)) {
                    out.push(Unit {
                        block,
                        cell: Some((r + 1, c.column + 1)),
                        node: c.node,
                    });
                }
            }
        }
        out
    }
}

/// Headers, then footers, then notes, each in number order.
pub fn all(doc: &Doc) -> Result<Vec<Side>> {
    let rels = doc.pkg.rels(&doc.part)?;
    let mut sections = Vec::new();
    doc.body()?.collect("w:sectPr", &mut sections);
    let mut out = Vec::new();
    for (part, tag) in [
        (Part::Header, "w:headerReference"),
        (Part::Footer, "w:footerReference"),
    ] {
        let mut names: Vec<&str> = Vec::new();
        for reference in sections.iter().flat_map(|s| s.all(tag)) {
            let target = reference
                .attr("r:id")
                .and_then(|id| rels.iter().find(|r| r.id == id && !r.external))
                .map(|r| r.target.as_str());
            if let Some(name) = target.filter(|n| doc.pkg.has(n) && !names.contains(n)) {
                names.push(name);
            }
        }
        out.extend(names.into_iter().enumerate().map(|(i, name)| Side {
            part,
            number: i + 1,
            name: name.to_owned(),
            note: None,
        }));
    }
    let mut notes = BTreeMap::new();
    for (tag, reference, kind) in [
        ("w:footnote", "w:footnoteReference", "footnotes"),
        ("w:endnote", "w:endnoteReference", "endnotes"),
    ] {
        let Some(name) = related(&doc.pkg, &doc.part, kind)? else {
            continue;
        };
        // A damaged part leaves the rest of the document usable.
        let Ok(xml) = doc.pkg.xml(&name) else {
            continue;
        };
        for note in xml.root.all(tag) {
            let Some(id) = note.attr("w:id") else {
                continue;
            };
            let key = (reference.to_owned(), id.to_owned());
            if let Some(&number) = doc.notes.get(&key) {
                notes.insert(
                    number,
                    Side {
                        part: Part::Note,
                        number,
                        name: name.clone(),
                        note: Some((tag, id.to_owned())),
                    },
                );
            }
        }
    }
    out.extend(notes.into_values());
    Ok(out)
}

/// The one named, or how many there are of its kind.
pub fn find(sides: &[Side], part: Part, number: usize) -> Result<&Side> {
    let count = sides.iter().filter(|s| s.part == part).count();
    sides
        .iter()
        .find(|s| s.part == part && s.number == number)
        .with_context(|| format!("The document has {count} {}s.", part.name()))
}

/// Each package part named, read once. Damaged ones are left out.
pub fn load(doc: &Doc, sides: &[Side]) -> BTreeMap<String, Xml> {
    let mut out = BTreeMap::new();
    for side in sides {
        if !out.contains_key(&side.name)
            && let Ok(xml) = doc.pkg.xml(&side.name)
        {
            out.insert(side.name.clone(), xml);
        }
    }
    out
}

impl Doc<'_> {
    pub fn unit_text(&self, node: &Node) -> String {
        match node.tag.as_str() {
            "w:p" => self.text(node),
            _ => self.cell_text(node),
        }
    }
}

/// A place outside the body whose words hold `find`, to point a refusal at.
pub fn holding(doc: &Doc, find: &str) -> Result<Option<Place>> {
    let sides = all(doc)?;
    let parts = load(doc, &sides);
    for side in &sides {
        let Some(xml) = parts.get(&side.name) else {
            continue;
        };
        for unit in side.units(xml) {
            let found = super::paragraphs(unit.node)
                .iter()
                .any(|p| Para::read(p, Dialect::Word).text.contains(find));
            if found {
                return Ok(Some(side.place(unit.block, unit.cell)));
            }
        }
    }
    Ok(None)
}
