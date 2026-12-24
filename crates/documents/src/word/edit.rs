use super::para::{Dialect, Kind, Para, Step, diff, plan, rewrite, run, whole};
use super::write::Writer;
use super::{Doc, cell_at, cell_blocks, markdown, paragraphs, place};
use crate::address::Place;
use crate::package::{Node, Splice, Xml, diff_deadline, escape, splice};
use crate::{Change, Location};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

/// Text edits gathered per paragraph, keyed by its position in the part.
type Edits<'a> = BTreeMap<usize, (Para<'a>, Vec<(std::ops::Range<usize>, String)>)>;

fn record<'a>(edits: &mut Edits<'a>, para: Para<'a>, new: Vec<(std::ops::Range<usize>, String)>) {
    if !new.is_empty() {
        edits
            .entry(para.node.span.start)
            .or_insert_with(|| (para, Vec::new()))
            .1
            .extend(new);
    }
}

fn has_section(node: &Node) -> bool {
    node.path(&["w:pPr", "w:sectPr"]).is_some()
}

/// The edits that give a paragraph this text. Objects stay where they are,
/// so their markers and whatever the viewer showed for them are ignored.
/// Text typed right after an object becomes a new run behind it.
fn retext(
    doc: &Doc,
    para: &Para,
    text: &str,
    splices: &mut Vec<Splice>,
) -> Vec<(std::ops::Range<usize>, String)> {
    let text = para.without_markers(text, &|n| doc.marker(n));
    // The viewer's text, with the ranges that belong to objects.
    let mut shown = String::new();
    let mut objects = Vec::new();
    for atom in &para.atoms {
        let start = shown.len();
        if atom.kind == Kind::Object {
            shown.push_str(&doc.viewed(atom.node));
            if shown.len() > start {
                objects.push((start..shown.len(), atom.run));
            }
        } else {
            shown.push_str(&para.text[atom.range.clone()]);
        }
    }
    if objects.is_empty() {
        return diff(&para.text, &text);
    }
    // An object's text can touch a word, so compare by character.
    let hidden = |at: usize| {
        objects
            .iter()
            .map(|(o, _)| at.min(o.end).saturating_sub(o.start))
            .sum::<usize>()
    };
    let changes = similar::TextDiff::configure()
        .deadline(diff_deadline())
        .diff_chars(shown.as_str(), text.as_str());
    let offsets = |s: &str| {
        s.char_indices()
            .map(|c| c.0)
            .chain([s.len()])
            .collect::<Vec<_>>()
    };
    let (old, new) = (offsets(&shown), offsets(&text));
    changes
        .ops()
        .iter()
        .filter(|op| !matches!(op, similar::DiffOp::Equal { .. }))
        .filter_map(|op| {
            let (a, b) = (op.old_range(), op.new_range());
            let (a, b) = (old[a.start]..old[a.end], new[b.start]..new[b.end]);
            let range = a.start - hidden(a.start)..a.end - hidden(a.end);
            let replacement = text[b].to_owned();
            let behind = objects
                .iter()
                .find(|(o, _)| a.is_empty() && o.end == a.start)
                .and_then(|(_, run)| *run);
            if let Some(object) = behind {
                let style = para
                    .atoms
                    .iter()
                    .rev()
                    .find(|t| t.kind == Kind::Text && t.range.end <= range.start)
                    .map_or("", |t| whole(&doc.xml, t.run, Dialect::Word));
                let added = run(&doc.xml, &replacement, style, Dialect::Word);
                splices.push((object.span.end..object.span.end, added));
                return None;
            }
            (!range.is_empty() || !replacement.is_empty()).then_some((range, replacement))
        })
        .collect()
}

/// Removes a block but keeps section breaks and range markers.
fn removal(xml: &Xml, node: &Node) -> Splice {
    let mut keep = String::new();
    for tag in [
        "w:bookmarkStart",
        "w:bookmarkEnd",
        "w:commentRangeStart",
        "w:commentRangeEnd",
    ] {
        let mut found = Vec::new();
        node.collect(tag, &mut found);
        keep.extend(found.iter().map(|n| xml.raw(n)));
    }
    if let Some(section) = node.path(&["w:pPr", "w:sectPr"]) {
        keep = format!(
            "{}{}{}{keep}{}",
            xml.adapt("<w:p><w:pPr>".into()),
            xml.raw(section),
            xml.adapt("</w:pPr>".into()),
            xml.adapt("</w:p>".into())
        );
    }
    (node.span.clone(), keep)
}

/// A field that begins inside the removed blocks has to end there too.
fn whole_fields(blocks: &[&Node]) -> Result<()> {
    let mut depth = 0i32;
    for block in blocks {
        let mut marks = Vec::new();
        block.collect("w:fldChar", &mut marks);
        for mark in marks {
            match mark.attr("w:fldCharType") {
                Some("begin") => depth += 1,
                Some("end") => depth -= 1,
                _ => {}
            }
            ensure!(depth >= 0, "Deleting that would cut a field in half.");
        }
    }
    ensure!(depth == 0, "Deleting that would cut a field in half.");
    Ok(())
}

/// A new paragraph that looks like `like`.
fn sibling(xml: &Xml, like: &Node, text: &str) -> String {
    let properties: String = like
        .child("w:pPr")
        .map(|p| {
            p.kids
                .iter()
                .filter(|k| !matches!(k.tag.as_str(), "" | "w:sectPr" | "w:pPrChange"))
                .map(|k| xml.raw(k))
                .collect()
        })
        .unwrap_or_default();
    let run = like
        .find("w:r")
        .and_then(|r| r.child("w:rPr"))
        .map_or("", |p| xml.raw(p));
    let body = escape(text).replace('\t', "</w:t><w:tab/><w:t xml:space=\"preserve\">");
    format!(
        "{}{properties}{}{run}{}",
        xml.adapt("<w:p><w:pPr>".into()),
        xml.adapt("</w:pPr><w:r>".into()),
        xml.adapt(format!(
            "<w:t xml:space=\"preserve\">{body}</w:t></w:r></w:p>"
        ))
    )
}

/// Replaces the text of several paragraphs, leaving unchanged ones alone.
fn replace<'a>(
    doc: &'a Doc,
    group: &[&'a Node],
    text: &str,
    edits: &mut Edits<'a>,
    splices: &mut Vec<Splice>,
) -> Result<()> {
    let marker = |n: &Node| doc.marker(n);
    let paras: Vec<Para> = group.iter().map(|p| Para::read(p, Dialect::Word)).collect();
    let first = group.first().context("There's no paragraph there.")?;
    let steps = if group.len() == 1 {
        // One paragraph stays one. New lines become line breaks.
        vec![Step::Replace(0, text.replace("\r\n", "\n"))]
    } else {
        let shown: Vec<String> = paras.iter().map(|p| p.shown(&marker)).collect();
        plan(&shown, text)
    };
    let mut removed = 0;
    let mut inserted = 0;
    let mut paras: Vec<Option<Para>> = paras.into_iter().map(Some).collect();
    for step in steps {
        match step {
            Step::Replace(i, text) => {
                let Some(para) = paras.get_mut(i).and_then(Option::take) else {
                    continue;
                };
                let new = retext(doc, &para, &text, splices);
                record(edits, para, new);
            }
            Step::Insert(after, line) => {
                inserted += 1;
                let (at, like) = match after.and_then(|i| group.get(i)) {
                    Some(node) => (node.span.end, *node),
                    None => (first.span.start, *first),
                };
                splices.push((at..at, sibling(&doc.xml, like, &line)));
            }
            Step::Delete(i) => {
                let node = group.get(i).context("There's no paragraph there.")?;
                ensure!(
                    !paras[i].as_ref().is_some_and(Para::has_objects) && !has_section(node),
                    "That would delete an image, note or section break. Change those paragraphs one at a time."
                );
                whole_fields(&[node])?;
                removed += 1;
                splices.push(removal(&doc.xml, node));
            }
        }
    }
    ensure!(
        removed < group.len() + inserted,
        "A cell needs at least one paragraph."
    );
    Ok(())
}

pub fn apply(bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    let mut doc = Doc::load(bytes)?;
    let numbering = doc.numbering()?;
    // Inserts add styles, links and images to the package as they go.
    let mut writer = Writer::new(&doc)?;
    let blocks = doc.blocks()?;
    let total = blocks.len();
    let mut edits: Edits = BTreeMap::new();
    let mut splices = Vec::new();
    for change in changes {
        if let Some(find) = change.find.as_deref() {
            let replacement = change
                .replace
                .as_deref()
                .context("`find` needs `replace`.")?;
            ensure!(!find.is_empty(), "`find` can't be empty.");
            let mut hits = Vec::new();
            for block in &blocks {
                for node in paragraphs(block) {
                    let para = Para::read(node, Dialect::Word);
                    let found: Vec<usize> = para.text.match_indices(find).map(|(i, _)| i).collect();
                    if !found.is_empty() {
                        hits.push((para, found));
                    }
                }
            }
            let count: usize = hits.iter().map(|h| h.1.len()).sum();
            ensure!(count > 0, "Not found: {find}");
            ensure!(
                change.all || count == 1,
                "`{find}` appears {count} times. Use `all` or a longer quote."
            );
            let minimal = diff(find, replacement);
            for (para, found) in hits {
                let new = found
                    .iter()
                    .flat_map(|&at| {
                        minimal
                            .iter()
                            .map(move |(r, s)| (at + r.start..at + r.end, s.clone()))
                    })
                    .collect();
                record(&mut edits, para, new);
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
            "A change needs a paragraph such as p=3."
        );
        let (from, to, cell) = place(&at, total)?;
        let range = &blocks[from - 1..to];
        let cell = cell.map(|(r, c)| cell_at(range[0], r, c)).transpose()?;
        let inner = cell.map(|c| {
            cell_blocks(c)
                .into_iter()
                .filter(|b| b.tag == "w:p")
                .collect::<Vec<_>>()
        });
        if change.delete {
            match &inner {
                Some(group) => empty(group, &mut edits),
                None => {
                    whole_fields(range)?;
                    splices.extend(range.iter().map(|n| removal(&doc.xml, n)));
                }
            }
        } else if let Some(side) = change.insert.as_deref() {
            let after = match side {
                "after" => true,
                "before" => false,
                _ => bail!("`insert` is \"after\" or \"before\"."),
            };
            let text = change.text.as_deref().context("An insert needs `text`.")?;
            let group: &[&Node] = inner.as_deref().unwrap_or(range);
            let anchor = if after { group.last() } else { group.first() };
            let anchor = anchor.context("There's nothing to insert next to.")?;
            let parsed = markdown::parse(text, false);
            let mut xml = writer.blocks(&parsed, Some((anchor, &numbering)))?;
            let table = anchor.tag == "w:tbl" || cell.is_some();
            if table && after && xml.ends_with("</w:tbl>") {
                xml.push_str("<w:p/>");
            }
            if anchor.tag == "w:tbl" && xml.starts_with("<w:tbl>") {
                xml = if after {
                    format!("<w:p/>{xml}")
                } else {
                    format!("{xml}<w:p/>")
                };
            }
            let point = if after {
                anchor.span.end
            } else {
                anchor.span.start
            };
            splices.push((point..point, doc.xml.adapt(xml)));
        } else {
            let text = change
                .text
                .as_deref()
                .context("A change needs `text`, `insert` or `delete`.")?;
            match &inner {
                Some(group) => replace(&doc, group, text, &mut edits, &mut splices)?,
                None => {
                    ensure!(
                        range.iter().all(|b| b.tag == "w:p"),
                        "A table is edited cell by cell, such as p={from}&cell=1,1."
                    );
                    replace(&doc, range, text, &mut edits, &mut splices)?;
                }
            }
        }
    }
    for (para, list) in edits.values() {
        splices.extend(rewrite(&doc.xml, para, list, Dialect::Word)?);
    }
    drop(edits);
    drop(blocks);
    let out = splice(&doc.xml.src, splices)?;
    // Refuses to write anything that wouldn't open again.
    Xml::parse(out.clone().into_bytes())?;
    let additions = writer.finish();
    additions.apply(&mut doc.pkg, &doc.part)?;
    doc.pkg.put(&doc.part, out);
    doc.pkg.save()
}

/// Empties the paragraphs of a cell without removing them.
fn empty<'a>(group: &[&'a Node], edits: &mut Edits<'a>) {
    for node in group {
        let para = Para::read(node, Dialect::Word);
        if !para.text.is_empty() {
            let all = vec![(0..para.text.len(), String::new())];
            record(edits, para, all);
        }
    }
}
