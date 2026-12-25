//! PowerPoint files. `slide=N` follows the order in `presentation.xml` and
//! `shape=ID` is the shape ID in the slide.
use crate::address::Place;
use crate::package::{Node, Package, Rel, Xml};
use crate::word::para::{Dialect, Para};
use crate::{Change, Difference, Excerpt, Location, Match, Opened};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeSet;

mod create;
mod edit;
mod model;

pub struct SlideRef {
    pub part: String,
    /// `p:sldId/@id`, which stays with a slide when slides move.
    pub id: String,
    pub rid: String,
}

pub struct Deck<'a> {
    pub pkg: Package<'a>,
    pub part: String,
    pub xml: Xml,
    pub slides: Vec<SlideRef>,
}

impl<'a> Deck<'a> {
    pub fn load(bytes: &'a [u8]) -> Result<Self> {
        let pkg = Package::open(bytes)?;
        let part = pkg.main()?;
        let xml = pkg.xml(&part)?;
        ensure!(
            xml.root.tag == "p:presentation",
            "This isn't a PowerPoint presentation."
        );
        let rels = pkg.rels(&part)?;
        let mut seen = BTreeSet::new();
        let slides = xml
            .root
            .child("p:sldIdLst")
            .map(|list| {
                list.all("p:sldId")
                    .filter_map(|s| {
                        let id = s.attr("id")?;
                        let rid = s.attr("r:id")?;
                        let rel = rels.iter().find(|r| r.id == rid)?;
                        // A damaged list can name one slide thousands of times.
                        seen.insert((id, rid)).then(|| SlideRef {
                            part: rel.target.clone(),
                            id: id.to_owned(),
                            rid: rid.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Deck {
            pkg,
            part,
            xml,
            slides,
        })
    }

    /// The part a slide links with the given relationship type.
    pub fn linked(&self, part: &str, kind: &str) -> Result<Option<String>> {
        Ok(linked(&self.pkg.rels(part)?, kind).filter(|p| self.pkg.has(p)))
    }

    pub fn notes(&self, slide: &str) -> Result<Option<(String, Xml)>> {
        let Some(part) = self.linked(slide, "notesSlide")? else {
            return Ok(None);
        };
        let xml = self.pkg.xml(&part)?;
        Ok(Some((part, xml)))
    }
}

pub fn linked(rels: &[Rel], kind: &str) -> Option<String> {
    rels.iter()
        .find(|r| r.kind == kind && !r.external)
        .map(|r| r.target.clone())
}

/// Maps a box in the coordinates of a group to the slide, in EMU and degrees.
#[derive(Clone, Copy)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub rot: f64,
}

#[derive(Clone, Copy)]
pub struct Group {
    off: (f64, f64),
    ext: (f64, f64),
    child_off: (f64, f64),
    scale: (f64, f64),
    rot: f64,
}

impl Group {
    pub fn apply(&self, f: Frame) -> Frame {
        let w = f.w * self.scale.0;
        let h = f.h * self.scale.1;
        let mut cx = self.off.0 + (f.x - self.child_off.0) * self.scale.0 + w / 2.0;
        let mut cy = self.off.1 + (f.y - self.child_off.1) * self.scale.1 + h / 2.0;
        if self.rot != 0.0 {
            let (sin, cos) = self.rot.to_radians().sin_cos();
            let center = (self.off.0 + self.ext.0 / 2.0, self.off.1 + self.ext.1 / 2.0);
            let (dx, dy) = (cx - center.0, cy - center.1);
            cx = center.0 + dx * cos - dy * sin;
            cy = center.1 + dx * sin + dy * cos;
        }
        Frame {
            x: cx - w / 2.0,
            y: cy - h / 2.0,
            w,
            h,
            rot: (f.rot + self.rot) % 360.0,
        }
    }
}

pub fn transform(xfrm: &Node) -> Option<Frame> {
    let pair = |tag: &str, a: &str, b: &str| {
        let node = xfrm.child(tag)?;
        Some((node.num(a)?, node.num(b)?))
    };
    let (x, y) = pair("a:off", "x", "y")?;
    let (w, h) = pair("a:ext", "cx", "cy")?;
    Some(Frame {
        x,
        y,
        w,
        h,
        rot: xfrm.num("rot").unwrap_or(0.0) / 60_000.0,
    })
}

/// The `a:xfrm` or `p:xfrm` of a shape.
pub fn own_frame(node: &Node) -> Option<Frame> {
    node.path(&["p:spPr", "a:xfrm"])
        .or_else(|| node.child("p:xfrm"))
        .and_then(transform)
}

pub struct Item<'a> {
    pub node: &'a Node,
    /// What to cut to remove the shape.
    pub outer: &'a Node,
    pub groups: Vec<Group>,
}

impl Item<'_> {
    pub fn place(&self, frame: Frame) -> Frame {
        self.groups.iter().rev().fold(frame, |f, g| g.apply(f))
    }
}

/// The shapes of a tree in drawing order, with groups flattened.
pub fn shapes(tree: &Node) -> Vec<Item<'_>> {
    fn walk<'a>(
        node: &'a Node,
        outer: Option<&'a Node>,
        groups: &[Group],
        out: &mut Vec<Item<'a>>,
    ) {
        for kid in &node.kids {
            match kid.tag.as_str() {
                "p:sp" | "p:pic" | "p:graphicFrame" | "p:cxnSp" => out.push(Item {
                    node: kid,
                    outer: outer.unwrap_or(kid),
                    groups: groups.to_vec(),
                }),
                "p:grpSp" => {
                    let mut groups = groups.to_vec();
                    if let Some(xfrm) = kid.path(&["p:grpSpPr", "a:xfrm"])
                        && let Some(frame) = transform(xfrm)
                    {
                        let child = |tag: &str, key: &str, default: f64| {
                            xfrm.child(tag).and_then(|n| n.num(key)).unwrap_or(default)
                        };
                        let child_w = child("a:chExt", "cx", frame.w);
                        let child_h = child("a:chExt", "cy", frame.h);
                        let ratio = |a: f64, b: f64| if b == 0.0 { 1.0 } else { a / b };
                        groups.push(Group {
                            off: (frame.x, frame.y),
                            ext: (frame.w, frame.h),
                            child_off: (
                                child("a:chOff", "x", frame.x),
                                child("a:chOff", "y", frame.y),
                            ),
                            scale: (ratio(frame.w, child_w), ratio(frame.h, child_h)),
                            rot: frame.rot,
                        });
                    }
                    walk(kid, None, &groups, out);
                }
                "mc:AlternateContent" => {
                    if let Some(choice) = kid.choice() {
                        walk(choice, outer.or(Some(kid)), groups, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(tree, None, &[], &mut out);
    out
}

/// Shapes with the ID that addresses them. A file may repeat an ID, and then
/// the later shapes get the ID plus a multiple of `REPEAT`.
pub fn numbered(tree: &Node) -> Vec<(u32, Item<'_>)> {
    const REPEAT: u32 = 10_000_000;
    let items = shapes(tree);
    let mut used: BTreeSet<u32> = items.iter().map(|i| identity(i.node).0).collect();
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .map(|item| {
            let id = identity(item.node).0;
            if seen.insert(id) {
                return (id, item);
            }
            let mut other = id;
            while !used.insert(other) {
                other = other.wrapping_add(REPEAT);
            }
            (other, item)
        })
        .collect()
}

pub fn tree(xml: &Xml) -> Result<&Node> {
    xml.root
        .path(&["p:cSld", "p:spTree"])
        .context("A slide has no shape tree.")
}

/// The non-visual properties: ID, name and placeholder.
pub fn identity(node: &Node) -> (u32, &str, Option<&Node>) {
    let nv = node.kids.iter().find(|k| k.tag.starts_with("p:nv"));
    let c = nv.and_then(|n| n.child("p:cNvPr"));
    (
        c.and_then(|c| c.attr("id"))
            .and_then(|id| id.parse().ok())
            .unwrap_or(0),
        c.and_then(|c| c.attr("name")).unwrap_or_default(),
        nv.and_then(|n| n.path(&["p:nvPr", "p:ph"])),
    )
}

pub fn text_paragraphs(shape: &Node) -> Vec<&Node> {
    shape
        .child("p:txBody")
        .map(|b| b.all("a:p").collect())
        .unwrap_or_default()
}

pub fn table(shape: &Node) -> Option<&Node> {
    shape.path(&["a:graphic", "a:graphicData", "a:tbl"])
}

/// Every text paragraph of a shape, including table cells.
pub fn all_paragraphs(shape: &Node) -> Vec<&Node> {
    let mut out = text_paragraphs(shape);
    if let Some(table) = table(shape) {
        table.collect("a:p", &mut out);
    }
    out
}

pub fn joined(paragraphs: &[&Node]) -> String {
    paragraphs
        .iter()
        .map(|p| Para::read(p, Dialect::Drawing).text)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn table_text(table: &Node) -> String {
    table
        .all("a:tr")
        .map(|row| {
            row.all("a:tc")
                .filter(|c| {
                    !matches!(c.attr("hMerge"), Some("1")) && !matches!(c.attr("vMerge"), Some("1"))
                })
                .map(|c| {
                    let mut paragraphs = Vec::new();
                    c.collect("a:p", &mut paragraphs);
                    joined(&paragraphs)
                })
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The body placeholder of a notes slide.
pub fn notes_shape(xml: &Xml) -> Option<&Node> {
    let items = shapes(tree(xml).ok()?);
    items
        .into_iter()
        .find(|i| identity(i.node).2.and_then(|p| p.attr("type")) == Some("body"))
        .map(|i| i.node)
}

struct SlideText {
    title: String,
    hidden: bool,
    /// Shape ID and its text.
    shapes: Vec<(u32, String)>,
    notes: String,
}

fn slide_text(deck: &Deck, slide: &SlideRef) -> Result<SlideText> {
    let xml = deck.pkg.xml(&slide.part)?;
    let mut out = SlideText {
        title: String::new(),
        hidden: matches!(xml.root.attr("show"), Some("0" | "false")),
        shapes: Vec::new(),
        notes: String::new(),
    };
    for (id, item) in numbered(tree(&xml)?) {
        let placeholder = identity(item.node).2;
        let mut text = joined(&text_paragraphs(item.node));
        if let Some(table) = table(item.node) {
            text = format!("table:\n{}", table_text(table));
        } else if item.node.find("c:chart").is_some() {
            text =
                model::chart_text(deck, &slide.part, item.node).unwrap_or_else(|| "chart".into());
        }
        let kind = placeholder.and_then(|p| p.attr("type"));
        if matches!(kind, Some("title" | "ctrTitle")) && out.title.is_empty() {
            out.title = text.replace('\n', " ");
        }
        if !text.trim().is_empty() {
            out.shapes.push((id, text));
        }
    }
    if let Some((_, notes)) = deck.notes(&slide.part)?
        && let Some(shape) = notes_shape(&notes)
    {
        out.notes = joined(&text_paragraphs(shape));
    }
    Ok(out)
}

/// The slide and shape named by a location.
pub fn place(at: &Location, total: usize) -> Result<(usize, Option<u32>)> {
    let Place::Slide(slide, shape) = at.place else {
        anyhow::bail!("PowerPoint places look like slide=3 or slide=3&shape=5.");
    };
    ensure!(slide <= total, "The presentation has {total} slides.");
    Ok((slide, shape))
}

pub fn open(bytes: &[u8]) -> Result<Opened> {
    model::open(&Deck::load(bytes)?)
}

pub fn read(bytes: &[u8], at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    let deck = Deck::load(bytes)?;
    let total = deck.slides.len();
    let (only, wanted) = match at {
        Some(at) if at.place != Place::Whole => {
            let (slide, shape) = place(at, total)?;
            (Some(slide), shape)
        }
        _ => (None, None),
    };
    let mut out = String::new();
    let mut next = None;
    for (i, slide) in deck.slides.iter().enumerate() {
        let n = i + 1;
        if only.is_some_and(|o| o != n) {
            continue;
        }
        let content = slide_text(&deck, slide)?;
        let mut unit = String::new();
        if wanted.is_none() {
            let hidden = if content.hidden { " (hidden)" } else { "" };
            unit.push_str(&format!("[slide={n}] {}{hidden}\n", content.title));
        }
        for (id, text) in &content.shapes {
            if wanted.is_none_or(|w| w == *id) {
                unit.push_str(&format!("[slide={n}&shape={id}] {text}\n"));
            }
        }
        if wanted.is_none() && !content.notes.is_empty() {
            unit.push_str(&format!("[slide={n}] Notes: {}\n", content.notes));
        }
        if out.len() + unit.len() > limit {
            if out.is_empty() {
                let mut end = limit.min(unit.len());
                while !unit.is_char_boundary(end) {
                    end -= 1;
                }
                out.push_str(&unit[..end]);
                out.push_str("\n[cut: read one shape at a time, such as slide=N&shape=ID]\n");
                next = (only.is_none() && n < total).then(|| format!("slide={}", n + 1));
            } else {
                next = Some(format!("slide={n}"));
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
    let deck = Deck::load(bytes)?;
    let mut out = Vec::new();
    for (i, slide) in deck.slides.iter().enumerate() {
        let content = slide_text(&deck, slide)?;
        let units = content
            .shapes
            .iter()
            .map(|(id, text)| (Some(*id), text))
            .chain(std::iter::once((None, &content.notes)));
        for (shape, text) in units {
            if out.len() >= limit {
                return Ok(out);
            }
            // `read` labels tables; the label isn't in the file.
            let text = text.strip_prefix("table:\n").unwrap_or(text);
            if let Some(text) = crate::word::snippet(text, query) {
                out.push(Match {
                    at: Location::from(Place::Slide(i + 1, shape)).to_string(),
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
    edit::differences(before, after)
}

pub fn create(content: &Value, images: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    create::create(content, images)
}
