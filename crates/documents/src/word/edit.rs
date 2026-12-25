use super::para::{Dialect, Kind, Para, Step, beside, diff, plan, rewrite, tokens, whole};
use super::write::{Writer, body};
use super::{Doc, cell_at, cell_blocks, markdown, paragraphs, place, side};
use crate::address::{Part, Place};
use crate::package::{Node, Splice, Xml, splice};
use crate::{Change, Location};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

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

pub(super) fn has_section(node: &Node) -> bool {
    node.path(&["w:pPr", "w:sectPr"]).is_some()
}

/// An object a paragraph's text can name.
struct Named {
    atom: usize,
    /// Where it sits in the editable text.
    at: usize,
    marker: String,
    /// What the viewer showed for it, if that differs from the marker.
    viewed: String,
    /// The words next to it, with the spaces between, which show that a
    /// number beside it is its own.
    before: String,
    after: String,
}

impl Named {
    /// Whether `text[range]` can be the viewer's string for this object. Text
    /// that holds the marker isn't the viewer's. An equation is not part of a
    /// word, unless the word is the one that stood next to it. A note's number
    /// stands for a note
    /// only where it still has one of its neighbours, and never as part of a
    /// longer number that was typed.
    fn viewed_at(&self, text: &str, range: &Range<usize>) -> bool {
        let word = &text[range.clone()];
        if self.viewed.is_empty()
            || word != self.viewed
            || !self.marker.is_empty() && text.contains(&self.marker)
        {
            return false;
        }
        let (head, tail) = (&text[..range.start], &text[range.end..]);
        let before = !self.before.is_empty() && head.ends_with(&self.before);
        let after = !self.after.is_empty() && tail.starts_with(&self.after);
        if !self.marker.starts_with("[^") {
            let part = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let joins_before =
                part(word.chars().next()) && part(head.chars().next_back()) && !before;
            let joins_after = part(word.chars().next_back()) && part(tail.chars().next()) && !after;
            return !joins_before && !joins_after;
        }
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        // A number set off by a space wasn't a note that followed a word.
        let spaced = |s: &str| s.ends_with(char::is_whitespace);
        if !before && !after && spaced(head) && !self.before.is_empty() && !spaced(&self.before) {
            return false;
        }
        (before || !digit(head.chars().next_back()))
            && (after || !digit(tail.chars().next()))
            && (before
                || after
                || self.before.is_empty() && head.is_empty()
                || self.after.is_empty() && tail.is_empty())
    }
}

/// The words of `text`, with each of `whole` that `keep` accepts in one piece.
fn pieces(
    text: &str,
    whole: &[&str],
    keep: impl Fn(&str, &Range<usize>) -> bool,
) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    // Longer strings come first, so a marker wins over the number inside it.
    for &string in whole {
        for (at, _) in text.match_indices(string) {
            let range = at..at + string.len();
            let free = found
                .iter()
                .all(|f| f.end <= range.start || range.end <= f.start);
            if free && keep(string, &range) {
                found.push(range);
            }
        }
    }
    found.sort_by_key(|r| r.start);
    let mut out = Vec::new();
    let mut done = 0;
    for range in found.into_iter().map(Some).chain([None]) {
        let end = range.as_ref().map_or(text.len(), |r| r.start);
        let mut at = done;
        for token in tokens(&text[done..end]) {
            out.push(at..at + token.len());
            at += token.len();
        }
        if let Some(range) = range {
            done = range.end;
            out.push(range);
        }
    }
    out
}

/// Which objects the new text names, and where. The text is lined up with the
/// paragraph word by word, so a marker typed as text keeps to its own place.
fn align(para: &Para, objects: &[Named], text: &str) -> Vec<(usize, Range<usize>)> {
    // A marker outweighs any amount of ordinary text.
    const MARK: u64 = 1 << 32;
    const VIEWED: u64 = 1 << 16;
    let mut markers: Vec<&str> = objects.iter().map(|o| o.marker.as_str()).collect();
    markers.retain(|m| !m.is_empty());
    markers.sort_by_key(|m| std::cmp::Reverse(m.len()));
    let mut viewed: Vec<&str> = objects.iter().map(|o| o.viewed.as_str()).collect();
    viewed.retain(|v| !v.is_empty());
    // "x=1" before the note number inside it.
    viewed.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let whole: Vec<&str> = markers.iter().chain(&viewed).copied().collect();
    // A number inside a longer one is left alone in the paragraph.
    let apart = |text: &str| {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        pieces(text, &whole, |string, range| {
            !string.bytes().all(|b| b.is_ascii_digit())
                || !digit(text[..range.start].chars().next_back())
                    && !digit(text[range.end..].chars().next())
        })
    };
    enum Item<'a> {
        Word(&'a str),
        Object(usize),
    }
    let mut old = Vec::new();
    let mut done = 0;
    for (k, object) in objects.iter().enumerate() {
        let stretch = &para.text[done..object.at];
        old.extend(apart(stretch).into_iter().map(|r| Item::Word(&stretch[r])));
        old.push(Item::Object(k));
        done = object.at;
    }
    let stretch = &para.text[done..];
    old.extend(apart(stretch).into_iter().map(|r| Item::Word(&stretch[r])));
    // In the new text a viewed string splits from what it is glued to only
    // where it can stand for its object.
    let new = pieces(text, &whole, |string, range| {
        markers.contains(&string) || objects.iter().any(|o| o.viewed_at(text, range))
    });
    let weight = |item: &Item, range: &Range<usize>| -> u64 {
        let word = &text[range.clone()];
        let length = word.chars().count() as u64;
        match item {
            Item::Word(old) if *old != word => 0,
            Item::Word(_) if markers.contains(&word) => MARK + 1,
            Item::Word(_) => 2 * length,
            Item::Object(k) => {
                let object = &objects[*k];
                if word == object.marker {
                    MARK
                } else if !object.viewed_at(text, range) {
                    0
                } else if word.bytes().all(|b| b.is_ascii_digit()) {
                    2 * length - 1
                } else {
                    // An equation's words outweigh ordinary ones too.
                    VIEWED
                }
            }
        }
    };
    let width = new.len() + 1;
    if old.len().saturating_mul(width) > 4_000_000 {
        // Too long to line up: take the markers one after another.
        let mut from = 0;
        return objects
            .iter()
            .enumerate()
            .filter(|(_, o)| !o.marker.is_empty())
            .filter_map(|(k, o)| {
                let at = from + text[from..].find(&o.marker)?;
                from = at + o.marker.len();
                Some((k, at..from))
            })
            .collect();
    }
    let mut best = vec![0u64; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let mut value = best[(i + 1) * width + j].max(best[i * width + j + 1]);
            let w = weight(&old[i], &new[j]);
            if w > 0 {
                value = value.max(w + best[(i + 1) * width + j + 1]);
            }
            best[i * width + j] = value;
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        let w = weight(&old[i], &new[j]);
        if w > 0 && best[i * width + j] == w + best[(i + 1) * width + j + 1] {
            if let Item::Object(k) = old[i] {
                out.push((k, new[j].clone()));
            }
            i += 1;
            j += 1;
        } else if best[i * width + j] == best[(i + 1) * width + j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The nearest word of `tokens`, with any spaces on the way to it.
fn neighbour<'t>(tokens: impl Iterator<Item = &'t str>, backwards: bool) -> String {
    let mut found = Vec::new();
    for token in tokens {
        found.push(token);
        if !token.trim().is_empty() {
            break;
        }
    }
    if backwards {
        found.reverse();
    }
    found.concat()
}

/// The edits that give a paragraph this text. Objects stay where they are.
/// The text names them by their markers, as `read` shows them, by what the
/// viewer showed for them, or not at all.
fn retext(
    doc: &Doc,
    xml: &Xml,
    para: &Para,
    text: &str,
    splices: &mut Vec<Splice>,
) -> Vec<(Range<usize>, String)> {
    let places = || {
        para.atoms
            .iter()
            .filter(|a| a.kind == Kind::Object)
            .map(|a| a.range.start)
    };
    let objects: Vec<Named> = para
        .atoms
        .iter()
        .enumerate()
        .filter(|(_, a)| a.kind == Kind::Object)
        .filter_map(|(i, atom)| {
            let marker = doc.marker(atom.node);
            let mut viewed = doc.viewed(atom.node);
            if viewed == marker {
                viewed.clear();
            }
            let at = atom.range.start;
            // Its own words: those between it and the objects next to it.
            let from = places().filter(|&p| p < at).max().unwrap_or(0);
            let to = places().find(|&p| p > at).unwrap_or(para.text.len());
            (!marker.is_empty() || !viewed.is_empty()).then(|| Named {
                atom: i,
                at,
                marker,
                viewed,
                before: neighbour(tokens(&para.text[from..at]).into_iter().rev(), true),
                after: neighbour(tokens(&para.text[at..to]).into_iter(), false),
            })
        })
        .collect();
    if objects.is_empty() {
        return diff(&para.text, text);
    }
    let named = align(para, &objects, text);
    // Stretches of the paragraph and of the new text between the named objects.
    let mut stretches = Vec::new();
    let (mut from, mut start, mut left) = (0, 0, None);
    for (k, range) in &named {
        let object = &objects[*k];
        stretches.push((
            from..object.at,
            text[start..range.start].to_owned(),
            left,
            Some(object.atom),
        ));
        (from, start, left) = (object.at, range.end, Some(object.atom));
    }
    stretches.push((from..para.text.len(), text[start..].to_owned(), left, None));
    // A marker out of order still only names an object that stays put.
    for (k, object) in objects.iter().enumerate() {
        if named.iter().any(|n| n.0 == k)
            || object.marker.is_empty()
            || object.viewed.is_empty() && doc.viewed(para.atoms[object.atom].node) == object.marker
            || para.text.contains(&object.marker)
        {
            continue;
        }
        if let Some(stretch) = stretches.iter_mut().find(|s| s.1.contains(&object.marker)) {
            stretch.1 = stretch.1.replacen(&object.marker, "", 1);
        }
    }
    let mut out = Vec::new();
    for (old, new, left, right) in stretches {
        for (range, replacement) in diff(&para.text[old.clone()], &new) {
            let range = old.start + range.start..old.start + range.end;
            // An object has no width in the text, so text that replaces no
            // other text there needs to be told which side it belongs on.
            let loose = !para.atoms.iter().any(|t| {
                t.kind == Kind::Text && t.range.start.max(range.start) < t.range.end.min(range.end)
            });
            let behind = left.filter(|_| loose && range.start == old.start);
            let ahead = right.filter(|_| loose && range.end == old.end);
            let Some((object, after)) = behind
                .map(|o| (o, true))
                .or(ahead.map(|o| (o, false)))
                .filter(|_| !replacement.is_empty())
            else {
                out.push((range, replacement));
                continue;
            };
            let style = para
                .atoms
                .iter()
                .rev()
                .find(|t| t.kind == Kind::Text && t.range.end <= range.start)
                .or_else(|| para.atoms.iter().find(|t| t.kind == Kind::Text))
                .map_or("", |t| whole(xml, t.run, Dialect::Word));
            splices.push(beside(xml, para, object, after, &replacement, style));
            if !range.is_empty() {
                out.push((range, String::new()));
            }
        }
    }
    out
}

/// Removes a block but keeps section breaks and range markers, except those of
/// the comments in `moved`.
fn removal(xml: &Xml, node: &Node, moved: &BTreeSet<&str>) -> Splice {
    let mut keep = String::new();
    for tag in [
        "w:bookmarkStart",
        "w:bookmarkEnd",
        "w:commentRangeStart",
        "w:commentRangeEnd",
    ] {
        let mut found = Vec::new();
        node.collect(tag, &mut found);
        if tag.starts_with("w:comment") {
            found.retain(|n| n.attr("w:id").is_none_or(|id| !moved.contains(id)));
        }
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
    let body = body(text);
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
    let mut stays = vec![true; group.len()];
    let (mut starts, mut ends, mut references) = (Vec::new(), Vec::new(), Vec::new());
    for step in &steps {
        if let Step::Delete(i) = step
            && let Some(node) = group.get(*i)
        {
            stays[*i] = false;
            node.collect("w:commentRangeStart", &mut starts);
            node.collect("w:commentRangeEnd", &mut ends);
            node.collect("w:commentReference", &mut references);
        }
    }
    let ids = |nodes: &[&'a Node]| -> BTreeSet<&'a str> {
        nodes.iter().filter_map(|n| n.attr("w:id")).collect()
    };
    let (started, ended) = (ids(&starts), ids(&ends));
    // The comments that lose their reference together with the end of their
    // range. A range that began before still ends in front of the reference.
    let moved: BTreeSet<&str> = ids(&references).intersection(&ended).copied().collect();
    for step in steps {
        match step {
            Step::Replace(i, text) => {
                let Some(para) = paras.get_mut(i).and_then(Option::take) else {
                    continue;
                };
                let new = retext(doc, &doc.xml, &para, &text, splices);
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
                splices.push(removal(&doc.xml, node, &moved));
                let mut comments = Vec::new();
                node.collect("w:commentReference", &mut comments);
                if !comments.is_empty() {
                    // A comment moves to the nearest paragraph that stays.
                    let open = |k: &usize| stays[*k] && group[*k].inner.end < group[*k].span.end;
                    let point = if let Some(k) = (0..i).rev().find(open) {
                        group[k].inner.end
                    } else {
                        let k = (i..group.len()).find(open).context(
                            "That would delete a comment. Change those paragraphs one at a time.",
                        )?;
                        (group[k].child("w:pPr")).map_or(group[k].inner.start, |p| p.span.end)
                    };
                    let mut xml = String::new();
                    for comment in comments {
                        let id = comment.attr("w:id").unwrap_or_default();
                        if !started.contains(id)
                            && let Some(end) = ends.iter().find(|e| e.attr("w:id") == Some(id))
                        {
                            xml.push_str(doc.xml.raw(end));
                        }
                        xml.push_str(&doc.xml.adapt("<w:r>".into()));
                        xml.push_str(doc.xml.raw(comment));
                        xml.push_str(&doc.xml.adapt("</w:r>".into()));
                    }
                    splices.push((point..point, xml));
                }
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
    let mut outside = Vec::new();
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
            if count == 0
                && let Some(place) = side::holding(&doc, find)?
            {
                bail!(
                    "`{find}` isn't in the body. Change headers, footers and notes one place at a time, such as {{at:\"{}\", text}}.",
                    Location::from(place)
                );
            }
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
        if let Place::Part(part, number, block, cell) = at.place {
            ensure!(
                !change.delete && change.insert.is_none(),
                "In headers, footers and notes only the text can be replaced, with {{at, text}}. Add or remove lines in Word."
            );
            let text = change.text.as_deref().context("A change needs `text`.")?;
            outside.push((part, number, block, cell, text));
            continue;
        }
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
                    splices.extend(range.iter().map(|n| removal(&doc.xml, n, &BTreeSet::new())));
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
            // A paragraph that already follows keeps the tables apart.
            let followed = cell.is_none() && blocks.get(to).is_some_and(|b| b.tag == "w:p");
            if table && after && !followed && xml.ends_with("</w:tbl>") {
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
    let parts = outside_the_body(&doc, &outside)?;
    additions.apply(&mut doc.pkg, &doc.part)?;
    doc.pkg.put(&doc.part, out);
    for (name, part) in parts {
        doc.pkg.put(&name, part);
    }
    doc.pkg.save()
}

/// New text for one paragraph or cell, by part, number, block and cell.
type Outside<'t> = (Part, usize, usize, Option<(usize, usize)>, &'t str);

/// The header, footer and note parts with these changes made. Only words
/// change, so the fields and objects around them stay.
fn outside_the_body(doc: &Doc, changes: &[Outside]) -> Result<Vec<(String, String)>> {
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    let sides = side::all(doc)?;
    let parts = side::load(doc, &sides);
    let mut edits: BTreeMap<&str, (Edits, Vec<Splice>)> = BTreeMap::new();
    for &(part, number, block, cell, text) in changes {
        let side = side::find(&sides, part, number)?;
        let xml = parts
            .get(&side.name)
            .with_context(|| format!("That {} is damaged.", part.name()))?;
        let blocks = side.blocks(xml);
        let kind = part.name();
        let block = match block {
            0 if blocks.len() == 1 => 1,
            0 => bail!("Say which paragraph, such as {kind}={number}&p=1."),
            block => block,
        };
        let node = *blocks
            .get(block - 1)
            .with_context(|| format!("That {kind} has {} blocks.", blocks.len()))?;
        let node = match cell {
            Some((row, column)) => {
                let group: Vec<&Node> = cell_blocks(cell_at(node, row, column)?)
                    .into_iter()
                    .filter(|b| b.tag == "w:p")
                    .collect();
                ensure!(
                    group.len() == 1,
                    "That cell holds several paragraphs. Change it in Word."
                );
                group[0]
            }
            None => {
                ensure!(
                    node.tag == "w:p",
                    "A table is edited cell by cell, such as {kind}={number}&p={block}&cell=1,1."
                );
                node
            }
        };
        let para = Para::read(node, Dialect::Word);
        let mut text = text.replace("\r\n", "\n");
        // The space that sets a note's words off from its number stays.
        if part == Part::Note && !text.starts_with(char::is_whitespace) {
            let space = para.text.len() - para.text.trim_start().len();
            text.insert_str(0, &para.text[..space]);
        }
        let (edits, splices) = edits.entry(&side.name).or_default();
        let new = retext(doc, xml, &para, &text, splices);
        record(edits, para, new);
    }
    edits
        .into_iter()
        .map(|(name, (edits, mut splices))| {
            let xml = &parts[name];
            for (para, list) in edits.values() {
                splices.extend(rewrite(xml, para, list, Dialect::Word)?);
            }
            let out = splice(&xml.src, splices)?;
            Xml::parse(out.clone().into_bytes())?;
            Ok((name.to_owned(), out))
        })
        .collect()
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
