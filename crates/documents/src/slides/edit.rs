//! Edits and differences of slides and their notes.
use super::create::{Links, add_slide, paragraphs};
use super::{
    Deck, Item, all_paragraphs, identity, joined, notes_shape, numbered, place, shapes, table,
    table_text, text_paragraphs, tree,
};
use crate::address::Place;
use crate::package::{Node, Package, Splice, Xml, escape, splice};
use crate::word::markdown;
use crate::word::para::{Dialect, Para, Step, diff, plan, rewrite};
use crate::{Change, Difference, Location};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

struct Part {
    name: String,
    xml: Xml,
    /// Slide number from 1.
    slide: usize,
    notes: bool,
}

/// Text edits gathered per paragraph, keyed by its position in the part.
type Edits<'a> = BTreeMap<usize, (Para<'a>, Vec<(std::ops::Range<usize>, String)>)>;

#[derive(Default)]
struct Pending<'a> {
    text: Edits<'a>,
    splices: Vec<Splice>,
    links: Links,
}

impl<'a> Pending<'a> {
    fn record(&mut self, para: Para<'a>, new: Vec<(std::ops::Range<usize>, String)>) {
        if !new.is_empty() {
            self.text
                .entry(para.node.span.start)
                .or_insert_with(|| (para, Vec::new()))
                .1
                .extend(new);
        }
    }
}

fn parts(deck: &Deck) -> Result<Vec<Part>> {
    let mut out = Vec::new();
    for (i, slide) in deck.slides.iter().enumerate() {
        out.push(Part {
            name: slide.part.clone(),
            xml: deck.pkg.xml(&slide.part)?,
            slide: i + 1,
            notes: false,
        });
        if let Some((name, xml)) = deck.notes(&slide.part)? {
            out.push(Part {
                name,
                xml,
                slide: i + 1,
                notes: true,
            });
        }
    }
    Ok(out)
}

fn targets(part: &Part) -> Result<Vec<&Node>> {
    Ok(if part.notes {
        notes_shape(&part.xml)
            .map(text_paragraphs)
            .unwrap_or_default()
    } else {
        shapes(tree(&part.xml)?)
            .into_iter()
            .flat_map(|i| all_paragraphs(i.node))
            .collect()
    })
}

fn shape<'a>(part: &'a Part, id: u32) -> Result<Item<'a>> {
    numbered(tree(&part.xml)?)
        .into_iter()
        .find(|i| i.0 == id)
        .map(|i| i.1)
        .with_context(|| format!("Slide {} has no shape {id}.", part.slide))
}

/// A new paragraph that looks like `like`.
fn sibling(xml: &Xml, like: &Node, text: &str) -> String {
    let ppr = like.child("a:pPr").map_or("", |p| xml.raw(p));
    let rpr = like
        .find("a:rPr")
        .map(|p| xml.raw(p).to_owned())
        .or_else(|| {
            like.child("a:endParaRPr")
                .map(|p| xml.raw(p).replace("endParaRPr", "rPr"))
        })
        .unwrap_or_default();
    format!(
        "{}{ppr}{}{rpr}{}{}{}",
        xml.adapt("<a:p>".into()),
        xml.adapt("<a:r>".into()),
        xml.adapt("<a:t>".into()),
        escape(text),
        xml.adapt("</a:t></a:r></a:p>".into())
    )
}

fn replace<'a>(
    part: &'a Part,
    node: &'a Node,
    text: &str,
    pending: &mut Pending<'a>,
) -> Result<()> {
    ensure!(
        table(node).is_none(),
        "Change table text with `find` and `replace`."
    );
    let xml = &part.xml;
    let group = text_paragraphs(node);
    let Some(first) = group.first() else {
        ensure!(node.tag == "p:sp", "That shape holds no text.");
        let body: String = text
            .replace("\r\n", "\n")
            .split('\n')
            .map(|line| format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", escape(line)))
            .collect();
        let body = format!("<p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody>");
        let before = node.child("p:extLst");
        pending
            .splices
            .push(xml.append(node, before, &xml.adapt(body)));
        return Ok(());
    };
    let paras: Vec<Para> = group
        .iter()
        .map(|p| Para::read(p, Dialect::Drawing))
        .collect();
    let old: Vec<String> = paras.iter().map(|p| p.text.clone()).collect();
    let mut paras: Vec<Option<Para>> = paras.into_iter().map(Some).collect();
    for step in plan(&old, text) {
        match step {
            Step::Replace(i, text) => {
                if let Some(para) = paras.get_mut(i).and_then(Option::take) {
                    let new = diff(&para.text, &text);
                    pending.record(para, new);
                }
            }
            Step::Insert(after, line) => {
                let (at, like) = match after.and_then(|i| group.get(i)) {
                    Some(node) => (node.span.end, *node),
                    None => (first.span.start, *first),
                };
                pending.splices.push((at..at, sibling(xml, like, &line)));
            }
            Step::Delete(i) => {
                if let Some(node) = group.get(i) {
                    pending.splices.push((node.span.clone(), String::new()));
                }
            }
        }
    }
    Ok(())
}

fn insert<'a>(
    part: &'a Part,
    item: &Item<'a>,
    after: bool,
    text: &str,
    pending: &mut Pending<'a>,
    deck_rels: &BTreeSet<String>,
) -> Result<()> {
    let group = text_paragraphs(item.node);
    let anchor = if after { group.last() } else { group.first() };
    let anchor = *anchor.context("That shape holds no text.")?;
    let xml = &part.xml;
    let blocks = markdown::parse(text, false);
    let placeholder = identity(item.node).2.is_some();
    let styled = blocks.iter().any(|b| {
        !matches!(b, markdown::Block::Paragraph(s) if s.iter().all(|s| {
            !(s.bold || s.italic || s.code || s.strike || s.link.is_some())
        }))
    });
    let new = if styled {
        pending.links.reserve(deck_rels);
        xml.adapt(paragraphs(&blocks, placeholder, None, &mut pending.links))
    } else {
        // Plain lines look like their neighbour.
        text.trim_end_matches('\n')
            .split('\n')
            .map(|line| sibling(xml, anchor, line.trim_end_matches('\r')))
            .collect()
    };
    let at = if after {
        anchor.span.end
    } else {
        anchor.span.start
    };
    pending.splices.push((at..at, new));
    Ok(())
}

pub fn apply(bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    let mut deck = Deck::load(bytes)?;
    let parts = parts(&deck)?;
    let total = deck.slides.len();
    let mut pending: Vec<Pending> = parts.iter().map(|_| Pending::default()).collect();
    let mut removed = BTreeSet::new();
    let mut added: Vec<(usize, bool, String)> = Vec::new();
    for change in changes {
        if let Some(find) = change.find.as_deref() {
            let replacement = change
                .replace
                .as_deref()
                .context("`find` needs `replace`.")?;
            ensure!(!find.is_empty(), "`find` can't be empty.");
            let mut hits = Vec::new();
            for (k, part) in parts.iter().enumerate() {
                for node in targets(part)? {
                    let para = Para::read(node, Dialect::Drawing);
                    let found: Vec<usize> = para.text.match_indices(find).map(|m| m.0).collect();
                    if !found.is_empty() {
                        hits.push((k, para, found));
                    }
                }
            }
            let count: usize = hits.iter().map(|h| h.2.len()).sum();
            ensure!(count > 0, "Not found: {find}");
            ensure!(
                change.all || count == 1,
                "`{find}` appears {count} times. Use `all` or a longer quote."
            );
            let minimal = diff(find, replacement);
            for (k, para, found) in hits {
                let new = found
                    .iter()
                    .flat_map(|&at| {
                        minimal
                            .iter()
                            .map(move |(r, s)| (at + r.start..at + r.end, s.clone()))
                    })
                    .collect();
                pending[k].record(para, new);
            }
            continue;
        }
        let at = change
            .at
            .as_deref()
            .context("A change needs `at` or `find`.")?;
        let at = Location::parse(at)?;
        ensure!(
            at.place != Place::Whole,
            "A change needs a place such as slide=2."
        );
        let (slide, id) = place(&at, total)?;
        let after = match change.insert.as_deref() {
            None => None,
            Some("after") => Some(true),
            Some("before") => Some(false),
            Some(_) => bail!("`insert` is \"after\" or \"before\"."),
        };
        let Some(id) = id else {
            if change.delete {
                removed.insert(slide);
            } else if let (Some(after), Some(text)) = (after, change.text.as_deref()) {
                added.push((slide, after, text.to_owned()));
            } else {
                bail!("Name a shape, such as slide={slide}&shape=2.");
            }
            continue;
        };
        let k = parts
            .iter()
            .position(|p| p.slide == slide && !p.notes)
            .context("No such slide")?;
        let part = &parts[k];
        let item = shape(part, id)?;
        if change.delete {
            let mut targets = Vec::new();
            if let Some(timing) = part.xml.root.child("p:timing") {
                timing.collect("p:spTgt", &mut targets);
            }
            let shape_id = identity(item.node).0.to_string();
            ensure!(
                targets.iter().all(|t| t.attr("spid") != Some(&shape_id)),
                "That shape is animated. Delete it in PowerPoint so the animation stays valid."
            );
            pending[k]
                .splices
                .push((item.outer.span.clone(), String::new()));
            continue;
        }
        let text = change
            .text
            .as_deref()
            .context("A change needs `text`, `insert` or `delete`.")?;
        match after {
            Some(after) => {
                let used = deck
                    .pkg
                    .rels(&part.name)?
                    .into_iter()
                    .map(|r| r.id)
                    .collect();
                insert(part, &item, after, text, &mut pending[k], &used)?;
            }
            None => replace(part, item.node, text, &mut pending[k])?,
        }
    }
    let mut written = Vec::new();
    for (part, mut pending) in parts.iter().zip(pending) {
        for (para, list) in pending.text.values() {
            pending
                .splices
                .extend(rewrite(&part.xml, para, list, Dialect::Drawing)?);
        }
        if !pending.splices.is_empty() {
            let out = splice(&part.xml.src, pending.splices)?;
            Xml::parse(out.clone().into_bytes())?;
            written.push((part.name.clone(), out, pending.links));
        }
    }
    for (name, out, links) in written {
        deck.pkg.put(&name, out);
        links.apply(&mut deck.pkg, &name)?;
    }
    if !removed.is_empty() || !added.is_empty() {
        reorder(&mut deck, &removed, &added)?;
    }
    deck.pkg.save()
}

/// Drops what view properties and the like say about deleted slides. A link
/// that would be left without its target refuses the deletion.
fn unlink(pkg: &mut Package, gone: &[String], presentation: &str) -> Result<()> {
    let sources: Vec<String> = pkg
        .names()
        .filter_map(|name| {
            let (dir, file) = name.strip_suffix(".rels")?.rsplit_once("_rels/")?;
            Some(format!("{dir}{file}"))
        })
        .collect();
    fn uses(node: &Node, ids: &[String]) -> bool {
        node.kids.iter().any(|kid| {
            let listed = kid.tag == "p:sld";
            let used = kid
                .attrs
                .iter()
                .any(|(name, value)| name.starts_with("r:") && ids.contains(value));
            !listed && (used || uses(kid, ids))
        })
    }
    for source in sources {
        if source == presentation || gone.contains(&source) || !pkg.has(&source) {
            continue;
        }
        let ids: Vec<String> = pkg
            .rels(&source)?
            .into_iter()
            .filter(|r| !r.external && gone.contains(&r.target))
            .map(|r| r.id)
            .collect();
        if ids.is_empty() {
            continue;
        }
        let xml = pkg.xml(&source)?;
        ensure!(
            !uses(&xml.root, &ids),
            "`{source}` links to a slide being deleted. Remove that link first."
        );
        let mut found = Vec::new();
        xml.root.collect("p:sld", &mut found);
        let edits: Vec<Splice> = found
            .into_iter()
            .filter(|n| n.attr("r:id").is_some_and(|r| ids.iter().any(|i| i == r)))
            .map(|n| (n.span.clone(), String::new()))
            .collect();
        if !edits.is_empty() {
            let out = splice(&xml.src, edits)?;
            pkg.put(&source, out);
        }
        for id in ids {
            pkg.unrelate(&source, &id)?;
        }
    }
    Ok(())
}

fn section_entry<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
    node.kids.iter().find_map(|kid| {
        let listed =
            kid.tag.ends_with(":sldId") && !kid.tag.starts_with("p:") && kid.attr("id") == Some(id);
        if listed {
            Some(kid)
        } else {
            section_entry(kid, id)
        }
    })
}

/// The highest slide ID that a section lists, which may belong to no slide.
fn last_section_id(node: &Node) -> u64 {
    node.kids
        .iter()
        .map(|kid| {
            let listed = kid.tag.ends_with(":sldId") && !kid.tag.starts_with("p:");
            let own = kid
                .attr("id")
                .filter(|_| listed)
                .and_then(|i| i.parse().ok());
            own.unwrap_or(0).max(last_section_id(kid))
        })
        .max()
        .unwrap_or(0)
}

/// Removes and adds slides in the slide list of the presentation.
fn reorder(
    deck: &mut Deck,
    removed: &BTreeSet<usize>,
    added: &[(usize, bool, String)],
) -> Result<()> {
    let list = deck
        .xml
        .root
        .child("p:sldIdLst")
        .context("The presentation has no slide list.")?;
    let entry = |n: usize| {
        let slide = &deck.slides[n - 1];
        list.all("p:sldId")
            .find(|s| s.attr("id") == Some(&slide.id) && s.attr("r:id") == Some(&slide.rid))
            .context("No such slide")
    };
    let mut edits: Vec<Splice> = Vec::new();
    let mut next_id = deck
        .slides
        .iter()
        .filter_map(|s| s.id.parse::<u64>().ok())
        .max()
        .unwrap_or(255)
        .max(last_section_id(&deck.xml.root));
    for (slide, after, text) in added {
        let node = entry(*slide)?;
        let like = deck.slides[slide - 1].part.clone();
        let rid = add_slide(&mut deck.pkg, &deck.part, &like, text)?;
        next_id = next_id
            .checked_add(1)
            .context("The presentation has no free slide IDs.")?;
        let xml = format!("<p:sldId id=\"{next_id}\" r:id=\"{rid}\"/>");
        let at = if *after {
            node.span.end
        } else {
            node.span.start
        };
        edits.push((at..at, deck.xml.adapt(xml)));
        // A deck with sections lists every slide in one of them.
        if let Some(entry) = section_entry(&deck.xml.root, &deck.slides[slide - 1].id) {
            let at = if *after {
                entry.span.end
            } else {
                entry.span.start
            };
            edits.push((at..at, format!("<{} id=\"{next_id}\"/>", entry.tag)));
        }
    }
    let mut ids = BTreeSet::new();
    let mut rids = BTreeSet::new();
    for &slide in removed {
        let node = entry(slide)?;
        edits.push((node.span.clone(), String::new()));
        let gone = &deck.slides[slide - 1];
        ids.insert(gone.id.clone());
        rids.insert(gone.rid.clone());
    }
    // Sections and custom shows also list slides.
    fn references(
        node: &Node,
        ids: &BTreeSet<String>,
        rids: &BTreeSet<String>,
        out: &mut Vec<Splice>,
    ) {
        for kid in &node.kids {
            let section = kid.tag.ends_with(":sldId")
                && node.tag.ends_with(":sldIdLst")
                && !kid.tag.starts_with("p:")
                && kid.attr("id").is_some_and(|i| ids.contains(i));
            let show = kid.tag == "p:sld" && kid.attr("r:id").is_some_and(|i| rids.contains(i));
            if section || show {
                out.push((kid.span.clone(), String::new()));
            } else {
                references(kid, ids, rids, out);
            }
        }
    }
    references(&deck.xml.root, &ids, &rids, &mut edits);
    let out = splice(&deck.xml.src, edits)?;
    deck.pkg.put(&deck.part, out);

    let gone: Vec<String> = removed
        .iter()
        .map(|&n| deck.slides[n - 1].part.clone())
        .collect();
    for (n, slide) in deck.slides.iter().enumerate() {
        if removed.contains(&(n + 1)) {
            continue;
        }
        ensure!(
            deck.pkg
                .rels(&slide.part)?
                .iter()
                .all(|r| !gone.contains(&r.target)),
            "Another slide links to a slide being deleted. Remove that link first."
        );
    }
    let mut leaving = gone.clone();
    for slide in &gone {
        leaving.extend(deck.linked(slide, "notesSlide")?);
    }
    unlink(&mut deck.pkg, &leaving, &deck.part)?;
    for &slide in removed {
        let gone = &deck.slides[slide - 1];
        let notes = deck.linked(&gone.part, "notesSlide")?;
        deck.pkg.unrelate(&deck.part, &gone.rid)?;
        for part in std::iter::once(gone.part.clone()).chain(notes) {
            deck.pkg.content_type(&part, None)?;
            if let Some((dir, file)) = part.rsplit_once('/') {
                let rels = format!("{dir}/_rels/{file}.rels");
                if deck.pkg.has(&rels) {
                    deck.pkg.remove(&rels);
                }
            }
            deck.pkg.remove(&part);
        }
    }
    Ok(())
}

struct Shape {
    id: u32,
    /// The ID in the file, which may repeat.
    written: u32,
    text: String,
    table: bool,
}

struct Content {
    shapes: Vec<Shape>,
    notes: String,
}

fn content(deck: &Deck, part: &str) -> Result<Content> {
    let xml = deck.pkg.xml(part)?;
    let shapes = numbered(tree(&xml)?)
        .into_iter()
        .map(|(id, i)| Shape {
            id,
            written: identity(i.node).0,
            text: table(i.node).map_or_else(|| joined(&text_paragraphs(i.node)), table_text),
            table: table(i.node).is_some(),
        })
        .collect();
    let notes = deck
        .notes(part)?
        .and_then(|(_, xml)| notes_shape(&xml).map(|s| joined(&text_paragraphs(s))))
        .unwrap_or_default();
    Ok(Content { shapes, notes })
}

pub fn differences(before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    let old = Deck::load(before)?;
    let new = Deck::load(after)?;
    let at = |n: usize, shape: Option<u32>| Location::from(Place::Slide(n, shape)).to_string();
    let all = |c: &Content| {
        c.shapes
            .iter()
            .map(|s| s.text.as_str())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let remove = |at: String| Change {
        at: Some(at),
        delete: true,
        ..Change::default()
    };
    let mut out = Vec::new();
    for (i, slide) in old.slides.iter().enumerate() {
        if new.slides.iter().all(|s| s.id != slide.id) {
            let n = i.min(new.slides.len().saturating_sub(1)) + 1;
            out.push(Difference {
                at: at(n, None),
                change: "removed",
                before: Some(all(&content(&old, &slide.part)?)),
                after: None,
                label: format!("Removed slide {}", i + 1),
                revert: None,
            });
        }
    }
    for (i, slide) in new.slides.iter().enumerate() {
        let n = i + 1;
        let now = content(&new, &slide.part)?;
        let Some(previous) = old.slides.iter().find(|s| s.id == slide.id) else {
            out.push(Difference {
                at: at(n, None),
                change: "added",
                before: None,
                after: Some(all(&now)),
                label: format!("Slide {n}"),
                revert: Some(remove(at(n, None))),
            });
            continue;
        };
        let was = content(&old, &previous.part)?;
        // Numbers of repeated IDs shift when one of them comes or goes.
        let stable = |written: u32| {
            let count = |c: &Content| c.shapes.iter().filter(|s| s.written == written).count();
            let (a, b) = (count(&was), count(&now));
            a == b || a.max(b) == 1
        };
        for shape in &now.shapes {
            let location = at(n, Some(shape.id));
            match was.shapes.iter().find(|s| s.id == shape.id) {
                None => out.push(Difference {
                    at: location.clone(),
                    change: "added",
                    before: None,
                    after: Some(shape.text.clone()),
                    label: format!("Slide {n}"),
                    revert: stable(shape.written).then(|| remove(location)),
                }),
                Some(s) if s.text != shape.text => out.push(Difference {
                    revert: (!shape.table && stable(shape.written)).then(|| Change {
                        at: Some(location.clone()),
                        text: Some(s.text.clone()),
                        ..Change::default()
                    }),
                    at: location,
                    change: "changed",
                    before: Some(s.text.clone()),
                    after: Some(shape.text.clone()),
                    label: format!("Slide {n}"),
                }),
                Some(_) => {}
            }
        }
        for shape in &was.shapes {
            if now.shapes.iter().all(|s| s.id != shape.id) {
                out.push(Difference {
                    at: at(n, None),
                    change: "removed",
                    before: Some(shape.text.clone()),
                    after: None,
                    label: format!("Slide {n}"),
                    revert: None,
                });
            }
        }
        if was.notes != now.notes {
            out.push(Difference {
                at: at(n, None),
                change: "changed",
                before: Some(was.notes),
                after: Some(now.notes),
                label: format!("Slide {n} · notes"),
                revert: None,
            });
        }
    }
    Ok(out)
}
