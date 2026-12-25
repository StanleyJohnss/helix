//! The editable text of one Word or DrawingML paragraph. Only the character
//! data of text elements changes, so run formatting, images, note references
//! and markers around the changed words stay where they are.
use crate::package::{Node, Splice, Xml, diff_ops, escape};
use anyhow::{Result, ensure};
use similar::DiffOp;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
pub enum Dialect {
    Word,
    Drawing,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    /// A tab, line break or symbol stored as its own element.
    Element,
    /// An image, note or other object. It has no editable text.
    Object,
}

pub struct Atom<'a> {
    /// Byte range in the editable text.
    pub range: Range<usize>,
    pub kind: Kind,
    pub node: &'a Node,
    pub run: Option<&'a Node>,
    pub link: Option<&'a Node>,
    /// A link or field that typing next to it must not grow.
    pub bound: Option<Bound>,
}

#[derive(Clone)]
pub struct Bound {
    pub key: String,
    /// Its text is a result that is calculated again.
    field: bool,
    span: Range<usize>,
}

pub struct Para<'a> {
    pub node: &'a Node,
    pub atoms: Vec<Atom<'a>>,
    pub text: String,
}

/// How an object appears in text for Astra, such as `[image: logo]`.
pub type Marker<'m> = dyn Fn(&Node) -> String + 'm;

impl<'a> Para<'a> {
    pub fn read(node: &'a Node, dialect: Dialect) -> Self {
        let mut para = Para {
            node,
            atoms: Vec::new(),
            text: String::new(),
        };
        let mut fields = Vec::new();
        para.walk(node, dialect, None, None, &mut fields);
        para
    }

    fn push(
        &mut self,
        text: &str,
        kind: Kind,
        node: &'a Node,
        run: Option<&'a Node>,
        link: Option<&'a Node>,
    ) {
        let start = self.text.len();
        self.text.push_str(text);
        self.atoms.push(Atom {
            range: start..self.text.len(),
            kind,
            node,
            run,
            link,
            bound: link.map(|l| Bound {
                key: l.span.start.to_string(),
                field: l.tag != "w:hyperlink",
                span: l.span.clone(),
            }),
        });
    }

    fn walk(
        &mut self,
        node: &'a Node,
        dialect: Dialect,
        run: Option<&'a Node>,
        link: Option<&'a Node>,
        fields: &mut Vec<(usize, usize)>,
    ) {
        for kid in &node.kids {
            match (dialect, kid.tag.as_str()) {
                (Dialect::Word, "w:r") => self.walk(kid, dialect, Some(kid), link, fields),
                (Dialect::Drawing, "a:r" | "a:fld") => {
                    let first = self.atoms.len();
                    self.walk(kid, dialect, Some(kid), link, fields);
                    // A link is a property of each of its runs here.
                    let target = kid
                        .path(&["a:rPr", "a:hlinkClick"])
                        .and_then(|h| h.attr("r:id"));
                    if let Some(target) = target {
                        for atom in &mut self.atoms[first..] {
                            atom.bound = Some(Bound {
                                key: target.to_owned(),
                                field: false,
                                span: kid.span.clone(),
                            });
                        }
                    }
                    // A field element holds only its own result.
                    if kid.tag == "a:fld" {
                        for atom in &mut self.atoms[first..] {
                            atom.bound = Some(Bound {
                                key: format!("fld{}", kid.span.start),
                                field: true,
                                span: kid.span.clone(),
                            });
                        }
                    }
                }
                // A complex field spans runs, from `begin` to `end`.
                (Dialect::Word, "w:fldChar") => match (kid.attr("w:fldCharType"), run) {
                    (Some("begin"), Some(run)) => fields.push((self.atoms.len(), run.span.start)),
                    (Some("end"), Some(run)) => {
                        if let Some((first, start)) = fields.pop() {
                            let bound = Bound {
                                key: start.to_string(),
                                field: true,
                                span: start..run.span.end,
                            };
                            for atom in &mut self.atoms[first..] {
                                atom.bound = Some(bound.clone());
                            }
                        }
                    }
                    _ => {}
                },
                (Dialect::Word, "w:t") | (Dialect::Drawing, "a:t") => {
                    self.push(&kid.content(), Kind::Text, kid, run, link)
                }
                (Dialect::Word, "w:tab" | "w:ptab") if run.is_some() => {
                    self.push("\t", Kind::Element, kid, run, link)
                }
                (Dialect::Word, "w:br" | "w:cr") => match kid.attr("w:type") {
                    None | Some("textWrapping") => self.push("\n", Kind::Element, kid, run, link),
                    _ => self.push("", Kind::Object, kid, run, link),
                },
                (Dialect::Drawing, "a:br") => self.push("\n", Kind::Element, kid, Some(kid), link),
                (Dialect::Word, "w:noBreakHyphen") => {
                    self.push("\u{2011}", Kind::Element, kid, run, link)
                }
                (Dialect::Word, "w:sym") => {
                    let symbol = kid
                        .attr("w:char")
                        .and_then(|c| u32::from_str_radix(c, 16).ok())
                        .and_then(symbol)
                        .unwrap_or('•');
                    self.push(&symbol.to_string(), Kind::Element, kid, run, link)
                }
                (
                    Dialect::Word,
                    "w:drawing"
                    | "w:pict"
                    | "w:object"
                    | "w:footnoteReference"
                    | "w:endnoteReference"
                    | "m:oMath"
                    | "m:oMathPara",
                ) => self.push("", Kind::Object, kid, run, link),
                (Dialect::Word, "mc:AlternateContent") if run.is_some() => {
                    self.push("", Kind::Object, kid, run, link)
                }
                (Dialect::Word, "mc:AlternateContent") => {
                    if let Some(choice) = kid.choice() {
                        self.walk(choice, dialect, run, link, fields)
                    }
                }
                (Dialect::Word, "w:hyperlink" | "w:fldSimple") => {
                    self.walk(kid, dialect, run, Some(kid), fields)
                }
                (
                    Dialect::Word,
                    "w:ins" | "w:moveTo" | "w:sdt" | "w:sdtContent" | "w:smartTag" | "w:customXml"
                    | "w:dir" | "w:bdo",
                ) => self.walk(kid, dialect, run, link, fields),
                _ => {}
            }
        }
    }

    pub fn has_objects(&self) -> bool {
        self.atoms.iter().any(|a| a.kind == Kind::Object)
    }

    /// The text with objects shown by their markers.
    pub fn shown(&self, marker: &Marker) -> String {
        let mut out = String::new();
        for atom in &self.atoms {
            if atom.kind == Kind::Object {
                out.push_str(&marker(atom.node));
            } else {
                out.push_str(&self.text[atom.range.clone()]);
            }
        }
        out
    }
}

/// Private-use code points of the Symbol and Wingdings fonts that lists use.
pub fn symbol(code: u32) -> Option<char> {
    match code {
        0xf0b7 | 0xb7 => Some('•'),
        0xf0a7 | 0xa7 => Some('▪'),
        0xf0d8 => Some('➢'),
        0xf0fc => Some('✓'),
        0xf076 => Some('❖'),
        0xf0a8 => Some('◻'),
        0xf0e0 => Some('→'),
        0xf000..=0xf0ff => Some('•'),
        code => char::from_u32(code),
    }
}

pub fn tokens(text: &str) -> Vec<&str> {
    let class = |c: char| {
        if c.is_alphanumeric() {
            1
        } else if c == ' ' {
            2
        } else {
            0
        }
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for (i, c) in text.char_indices() {
        let next = class(c);
        if previous.is_some_and(|p| p != next || next == 0) {
            out.push(&text[start..i]);
            start = i;
        }
        previous = Some(next);
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Word-level replacements that turn `old` into `new`, as byte ranges of `old`.
pub fn diff(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let a = tokens(old);
    let b = tokens(new);
    let offsets = |t: &[&str]| {
        let mut at = vec![0];
        let mut end = 0;
        for token in t {
            end += token.len();
            at.push(end);
        }
        at
    };
    let (ai, bi) = (offsets(&a), offsets(&b));
    let mut out: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for op in diff_ops(similar::Algorithm::Myers, &a, &b) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let x = ai[op.old_range().start]..ai[op.old_range().end];
        let y = bi[op.new_range().start]..bi[op.new_range().end];
        match out.last_mut() {
            // A lone space between two changes belongs to the change.
            Some((px, py)) if old[px.end..x.start].chars().all(char::is_whitespace) => {
                px.end = x.end;
                py.end = y.end;
            }
            _ => out.push((x, y)),
        }
    }
    out.into_iter()
        .map(|(x, y)| (x, new[y].to_owned()))
        .collect()
}

fn run_properties(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Word => "w:rPr",
        Dialect::Drawing => "a:rPr",
    }
}

fn properties<'a>(xml: &'a Xml, run: Option<&Node>, dialect: Dialect) -> Vec<&'a str> {
    run.and_then(|r| r.child(run_properties(dialect)))
        .map(|p| {
            p.kids
                .iter()
                .filter(|k| !k.tag.is_empty())
                .map(|k| &xml.src[k.span.clone()])
                .collect()
        })
        .unwrap_or_default()
}

/// The `rPr` of a run as written, or empty.
pub fn whole<'a>(xml: &'a Xml, run: Option<&Node>, dialect: Dialect) -> &'a str {
    run.and_then(|r| r.child(run_properties(dialect)))
        .map_or("", |p| xml.raw(p))
}

/// Character data for the inside of a text element, closing and reopening it
/// around line breaks and tabs.
fn encode(xml: &Xml, text: &str, rpr: &str, dialect: Dialect, field: bool) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = String::new();
    for c in text.chars() {
        match (dialect, c) {
            (Dialect::Word, '\n') => {
                out.push_str(&xml.adapt("</w:t><w:br/><w:t xml:space=\"preserve\">".into()))
            }
            (Dialect::Word, '\t') => {
                out.push_str(&xml.adapt("</w:t><w:tab/><w:t xml:space=\"preserve\">".into()))
            }
            (Dialect::Drawing, '\n') if !field => {
                out.push_str(&xml.adapt("</a:t></a:r><a:br>".into()));
                out.push_str(rpr);
                out.push_str(&xml.adapt("</a:br><a:r>".into()));
                out.push_str(rpr);
                out.push_str(&xml.adapt("<a:t>".into()));
            }
            (Dialect::Drawing, '\n') => out.push(' '),
            (_, c) => out.push_str(&escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    out
}

fn open_text(xml: &Xml, dialect: Dialect) -> String {
    xml.adapt(match dialect {
        Dialect::Word => "<w:t xml:space=\"preserve\">".into(),
        Dialect::Drawing => "<a:t>".into(),
    })
}

fn close_text(xml: &Xml, dialect: Dialect) -> String {
    xml.adapt(match dialect {
        Dialect::Word => "</w:t>".into(),
        Dialect::Drawing => "</a:t>".into(),
    })
}

fn run_tags(xml: &Xml, dialect: Dialect) -> (String, String) {
    let (start, end) = match dialect {
        Dialect::Word => ("<w:r>", "</w:r>"),
        Dialect::Drawing => ("<a:r>", "</a:r>"),
    };
    (xml.adapt(start.into()), xml.adapt(end.into()))
}

/// A new run holding `text`, with `rpr` as written.
pub fn run(xml: &Xml, text: &str, rpr: &str, dialect: Dialect) -> String {
    let (start, end) = run_tags(xml, dialect);
    format!(
        "{start}{rpr}{}{}{}{end}",
        open_text(xml, dialect),
        encode(xml, text, rpr, dialect, false),
        close_text(xml, dialect)
    )
}

/// Run properties for text typed into an empty paragraph.
fn mark_properties(xml: &Xml, node: &Node, dialect: Dialect) -> String {
    match dialect {
        Dialect::Word => node
            .path(&["w:pPr", "w:rPr"])
            .map(|p| {
                let kept: String = p
                    .kids
                    .iter()
                    .filter(|k| {
                        !matches!(
                            k.tag.as_str(),
                            "" | "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" | "w:rPrChange"
                        )
                    })
                    .map(|k| xml.raw(k))
                    .collect();
                if kept.is_empty() {
                    String::new()
                } else {
                    format!(
                        "{}{kept}{}",
                        xml.adapt("<w:rPr>".into()),
                        xml.adapt("</w:rPr>".into())
                    )
                }
            })
            .unwrap_or_default(),
        Dialect::Drawing => node
            .child("a:endParaRPr")
            .map(|p| xml.raw(p).replace("endParaRPr", "rPr"))
            .unwrap_or_default(),
    }
}

/// Types `text` right before or after the object at `para.atoms[object]`, in a
/// Word paragraph. A run that holds more than the object takes the text in
/// place; otherwise it gets a run of its own with `style`.
pub fn beside(
    xml: &Xml,
    para: &Para,
    object: usize,
    after: bool,
    text: &str,
    style: &str,
) -> Splice {
    let atom = &para.atoms[object];
    let edge = |span: &Range<usize>| if after { span.end } else { span.start };
    // Typing at the end of a link or field stays outside it.
    let outside = atom.bound.as_ref().filter(|bound| {
        !para.atoms.iter().enumerate().any(|(i, other)| {
            other.bound.as_ref().is_some_and(|b| b.key == bound.key)
                && if after { i > object } else { i < object }
        })
    });
    let shared = atom.run.filter(|r| {
        r.kids.iter().any(|k| {
            !matches!(k.tag.as_str(), "" | "w:rPr") && k.span.start != atom.node.span.start
        })
    });
    let (point, added) = match (outside, shared, atom.run) {
        (Some(bound), ..) => (edge(&bound.span), run(xml, text, style, Dialect::Word)),
        (None, Some(r), _) => (
            edge(&atom.node.span),
            format!(
                "{}{}{}",
                open_text(xml, Dialect::Word),
                encode(
                    xml,
                    text,
                    whole(xml, Some(r), Dialect::Word),
                    Dialect::Word,
                    false
                ),
                close_text(xml, Dialect::Word)
            ),
        ),
        (None, None, r) => (
            edge(&r.unwrap_or(atom.node).span),
            run(xml, text, style, Dialect::Word),
        ),
    };
    (point..point, added)
}

/// Splits changes at the edges of links where the old and the new words match
/// up one to one, so each word stays inside or outside. A change that reaches
/// into a field stays whole, since the field would lose its share.
fn at_edges(para: &Para, edits: &[(Range<usize>, String)]) -> Vec<(Range<usize>, String)> {
    let key = |a: &Atom| a.bound.as_ref().map(|b| b.key.clone());
    let filled: Vec<&Atom> = para.atoms.iter().filter(|a| !a.range.is_empty()).collect();
    let field = |a: &Atom| a.bound.as_ref().is_some_and(|b| b.field);
    // Where each edge is, and whether a field lies beside it.
    let edges: Vec<(usize, bool)> = filled
        .windows(2)
        .filter(|w| key(w[0]) != key(w[1]))
        .map(|w| (w[1].range.start, field(w[0]) || field(w[1])))
        .collect();
    let mut out = Vec::new();
    for (range, new) in edits {
        let old = para.text.get(range.clone()).unwrap_or_default();
        let (a, b) = (tokens(old), tokens(new));
        let mut crossed = edges
            .iter()
            .filter(|(e, _)| range.start < *e && *e < range.end)
            .peekable();
        if crossed.peek().is_none() || crossed.any(|(_, field)| *field) || a.len() != b.len() {
            out.push((range.clone(), new.clone()));
            continue;
        }
        let (mut from, mut at) = (range.start, range.start);
        let mut text = String::new();
        for (a, b) in a.iter().zip(&b) {
            at += a.len();
            text.push_str(b);
            if at == range.end || edges.iter().any(|(e, _)| *e == at) {
                if para.text[from..at] != text {
                    out.push((from..at, std::mem::take(&mut text)));
                }
                text.clear();
                from = at;
            }
        }
    }
    out
}

/// Applies replacements, given as ranges of `para.text`, to the XML.
pub fn rewrite(
    xml: &Xml,
    para: &Para,
    edits: &[(Range<usize>, String)],
    dialect: Dialect,
) -> Result<Vec<Splice>> {
    let mut edits = at_edges(para, edits);
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    ensure!(
        edits.windows(2).all(|w| w[0].0.end <= w[1].0.start),
        "Two changes overlap. Combine them into one."
    );
    // Per text atom: deletions and insertions at offsets of its own text.
    let mut cuts: Vec<Vec<Range<usize>>> = vec![Vec::new(); para.atoms.len()];
    let mut adds: Vec<Vec<(usize, String, Option<String>)>> = vec![Vec::new(); para.atoms.len()];
    let mut removed = vec![false; para.atoms.len()];
    let mut appended = String::new();
    let mut between: Vec<Splice> = Vec::new();
    let texts: Vec<usize> = (0..para.atoms.len())
        .filter(|&i| para.atoms[i].kind == Kind::Text)
        .collect();
    for (range, new) in &edits {
        ensure!(
            para.text.is_char_boundary(range.start) && para.text.is_char_boundary(range.end),
            "Invalid edit range"
        );
        let mut replaced = Vec::new();
        for (i, atom) in para.atoms.iter().enumerate() {
            let from = atom.range.start.max(range.start);
            let to = atom.range.end.min(range.end);
            if from >= to {
                continue;
            }
            match atom.kind {
                Kind::Text => {
                    cuts[i].push(from - atom.range.start..to - atom.range.start);
                    replaced.push(i);
                }
                Kind::Element => removed[i] = true,
                Kind::Object => {}
            }
        }
        if new.is_empty() {
            continue;
        }
        if !replaced.is_empty() {
            // Text that takes the place of more than a link or field goes
            // outside of it.
            let free: Vec<usize> = replaced
                .iter()
                .copied()
                .filter(|&i| para.atoms[i].bound.is_none())
                .collect();
            let replaced = if free.is_empty() { replaced } else { free };
            let first = replaced[0];
            // The new text takes what all replaced runs have in common.
            let sets: Vec<Vec<&str>> = replaced
                .iter()
                .map(|&i| properties(xml, para.atoms[i].run, dialect))
                .collect();
            let common: Vec<&str> = sets[0]
                .iter()
                .filter(|p| sets.iter().all(|s| s.contains(p)))
                .copied()
                .collect();
            let plain = replaced
                .iter()
                .zip(&sets)
                .find(|(_, set)| set.len() == common.len());
            let (target, rpr) = match plain {
                Some((&i, _)) => (i, None),
                None => {
                    let rpr = if common.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "{}{}{}",
                            xml.adapt(format!("<{}>", run_properties(dialect))),
                            common.concat(),
                            xml.adapt(format!("</{}>", run_properties(dialect)))
                        )
                    };
                    (first, Some(rpr))
                }
            };
            let start = para.atoms[target].range.start;
            adds[target].push((range.start.max(start) - start, new.clone(), rpr));
            continue;
        }
        let at = range.start;
        let before = texts
            .iter()
            .copied()
            .rfind(|&i| para.atoms[i].range.start < at && at <= para.atoms[i].range.end);
        let after = texts
            .iter()
            .copied()
            .find(|&i| para.atoms[i].range.start == at);
        let bound = |i: Option<usize>| i.and_then(|i| para.atoms[i].bound.as_ref());
        let key = |i: Option<usize>| bound(i).map(|b| b.key.as_str());
        // Typing next to a link or field doesn't extend it.
        let inside = before.is_some_and(|i| at < para.atoms[i].range.end);
        // Outside means nothing of the link or field lies on the other side.
        let holds = |i: Option<usize>, side: &dyn Fn(&Range<usize>) -> bool| {
            key(i).is_some_and(|k| {
                para.atoms
                    .iter()
                    .any(|a| a.bound.as_ref().is_some_and(|b| b.key == k) && side(&a.range))
            })
        };
        let leaving =
            !inside && key(before).is_some() && !holds(before, &|r: &Range<usize>| r.end > at);
        let entering =
            !inside && key(after).is_some() && !holds(after, &|r: &Range<usize>| r.start < at);
        let target = before.filter(|_| !leaving).or(after.filter(|_| !entering));
        if let Some(i) = target {
            let offset = at - para.atoms[i].range.start;
            adds[i].push((offset, new.clone(), None));
            continue;
        }
        // A new run of its own, beside the link or field or between elements.
        let plain = |i: &usize| para.atoms[*i].bound.is_none() && para.atoms[*i].range.end <= at;
        let rpr = texts
            .iter()
            .copied()
            .rfind(plain)
            .map(|i| whole(xml, para.atoms[i].run, dialect).to_owned())
            .or_else(|| {
                para.atoms
                    .iter()
                    .rfind(|a| a.kind == Kind::Element && a.range.end <= at)
                    .map(|a| whole(xml, a.run, dialect).to_owned())
            })
            .unwrap_or_else(|| mark_properties(xml, para.node, dialect));
        let edge = leaving
            .then(|| bound(before).map(|b| b.span.end))
            .flatten()
            .or_else(|| {
                entering
                    .then(|| bound(after).map(|b| b.span.start))
                    .flatten()
            });
        if let Some(edge) = edge {
            between.push((edge..edge, run(xml, new, &rpr, dialect)));
            continue;
        }
        let element = |end: bool| {
            para.atoms.iter().find(|a| {
                a.kind == Kind::Element && (if end { a.range.end } else { a.range.start }) == at
            })
        };
        let beside = element(true)
            .map(|a| (a, a.node.span.end))
            .or_else(|| element(false).map(|a| (a, a.node.span.start)));
        match beside {
            // A break in DrawingML stands between runs, not inside one.
            Some((atom, point)) if dialect == Dialect::Drawing => {
                let rpr = whole(xml, atom.run, dialect);
                between.push((point..point, run(xml, new, rpr, dialect)));
            }
            Some((atom, point)) => {
                let text = format!(
                    "{}{}{}",
                    open_text(xml, dialect),
                    encode(xml, new, whole(xml, atom.run, dialect), dialect, false),
                    close_text(xml, dialect)
                );
                between.push((point..point, text));
            }
            None => appended.push_str(&run(xml, new, &rpr, dialect)),
        }
    }
    let mut out = Vec::new();
    for (i, atom) in para.atoms.iter().enumerate() {
        if removed[i] {
            out.push((atom.node.span.clone(), String::new()));
            continue;
        }
        if cuts[i].is_empty() && adds[i].is_empty() {
            continue;
        }
        let old = &para.text[atom.range.clone()];
        let rpr = whole(xml, atom.run, dialect);
        let field = atom.run.is_some_and(|r| r.tag == "a:fld");
        let mut content = open_text(xml, dialect);
        let mut done = 0;
        let mut points: Vec<usize> = adds[i].iter().map(|a| a.0).collect();
        points.extend(cuts[i].iter().map(|c| c.start));
        points.sort_unstable();
        points.dedup();
        for point in points {
            if point > done {
                content.push_str(&escape(&old[done..point]));
                done = point;
            }
            for (_, new, other) in adds[i].iter().filter(|a| a.0 == point) {
                match other {
                    Some(other) if !field => {
                        // Close this run, add one with the shared formatting, reopen.
                        let (start, end) = run_tags(xml, dialect);
                        content.push_str(&close_text(xml, dialect));
                        content.push_str(&end);
                        content.push_str(&run(xml, new, other, dialect));
                        content.push_str(&start);
                        content.push_str(rpr);
                        content.push_str(&open_text(xml, dialect));
                    }
                    _ => content.push_str(&encode(xml, new, rpr, dialect, field)),
                }
            }
            if let Some(cut) = cuts[i].iter().find(|c| c.start == point) {
                done = done.max(cut.end);
            }
        }
        content.push_str(&escape(&old[done..]));
        content.push_str(&close_text(xml, dialect));
        out.push((atom.node.span.clone(), content));
    }
    out.append(&mut between);
    if !appended.is_empty() {
        let before = match dialect {
            Dialect::Word => None,
            Dialect::Drawing => para.node.child("a:endParaRPr"),
        };
        out.push(xml.append(para.node, before, &appended));
    }
    Ok(out)
}

/// How new text for several paragraphs maps onto the existing ones.
pub enum Step {
    Replace(usize, String),
    /// New paragraph after the given one, or before the first.
    Insert(Option<usize>, String),
    Delete(usize),
}

/// Unchanged paragraphs stay as they are.
pub fn plan(old: &[String], new: &str) -> Vec<Step> {
    let new = new.replace("\r\n", "\n");
    let lines: Vec<&str> = new.split('\n').collect();
    let breaks: Vec<usize> = old.iter().map(|o| o.matches('\n').count() + 1).collect();
    // Paragraphs with line breaks keep them when the line count is unchanged.
    if lines.len() == breaks.iter().sum::<usize>() {
        let mut at = 0;
        return old
            .iter()
            .zip(breaks)
            .enumerate()
            .filter_map(|(i, (old, n))| {
                let text = lines[at..at + n].join("\n");
                at += n;
                (text != *old).then_some(Step::Replace(i, text))
            })
            .collect();
    }
    // Unchanged paragraphs at both ends keep their own line breaks.
    let mut head = 0;
    let mut top = 0;
    while head < old.len()
        && lines
            .get(top..top + breaks[head])
            .is_some_and(|l| l.join("\n") == old[head])
    {
        top += breaks[head];
        head += 1;
    }
    let mut tail = old.len();
    let mut bottom = lines.len();
    while tail > head
        && bottom
            .checked_sub(breaks[tail - 1])
            .filter(|&from| from >= top)
            .is_some_and(|from| lines[from..bottom].join("\n") == old[tail - 1])
    {
        bottom -= breaks[tail - 1];
        tail -= 1;
    }
    let lines = &lines[top..bottom];
    let old: Vec<&str> = old[head..tail].iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for op in diff_ops(similar::Algorithm::Myers, &old, lines) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (a, b) = (op.old_range(), op.new_range());
        let pairs = a.len().min(b.len());
        for k in 0..pairs {
            out.push(Step::Replace(
                head + a.start + k,
                lines[b.start + k].to_owned(),
            ));
        }
        for i in a.start + pairs..a.end {
            out.push(Step::Delete(head + i));
        }
        for line in &lines[b.start + pairs..b.end] {
            out.push(Step::Insert(
                (head + a.start + pairs).checked_sub(1),
                (*line).to_owned(),
            ));
        }
    }
    out
}
