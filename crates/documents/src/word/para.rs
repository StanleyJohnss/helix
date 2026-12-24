//! The editable text of one Word or DrawingML paragraph. Only the character
//! data of text elements changes, so run formatting, images, note references
//! and markers around the changed words stay where they are.
use crate::package::{Node, Splice, Xml, diff_deadline, escape};
use anyhow::{Result, ensure};
use similar::{Algorithm, DiffOp};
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
        para.walk(node, dialect, None, None);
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
        });
    }

    fn walk(
        &mut self,
        node: &'a Node,
        dialect: Dialect,
        run: Option<&'a Node>,
        link: Option<&'a Node>,
    ) {
        for kid in &node.kids {
            match (dialect, kid.tag.as_str()) {
                (Dialect::Word, "w:r") | (Dialect::Drawing, "a:r" | "a:fld") => {
                    self.walk(kid, dialect, Some(kid), link)
                }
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
                        self.walk(choice, dialect, run, link)
                    }
                }
                (Dialect::Word, "w:hyperlink" | "w:fldSimple") => {
                    self.walk(kid, dialect, run, Some(kid))
                }
                (
                    Dialect::Word,
                    "w:ins" | "w:moveTo" | "w:sdt" | "w:sdtContent" | "w:smartTag" | "w:customXml"
                    | "w:dir" | "w:bdo",
                ) => self.walk(kid, dialect, run, link),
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

    /// Drops markers of this paragraph's objects from replacement text, since
    /// the objects stay in place.
    pub fn without_markers(&self, text: &str, marker: &Marker) -> String {
        let mut out = text.to_owned();
        for atom in self.atoms.iter().filter(|a| a.kind == Kind::Object) {
            let mark = marker(atom.node);
            if !mark.is_empty() && !self.text.contains(&mark) {
                out = out.replacen(&mark, "", 1);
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

fn tokens(text: &str) -> Vec<&str> {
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
    for op in similar::capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(diff_deadline()))
    {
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

/// Applies replacements, given as ranges of `para.text`, to the XML.
pub fn rewrite(
    xml: &Xml,
    para: &Para,
    edits: &[(Range<usize>, String)],
    dialect: Dialect,
) -> Result<Vec<Splice>> {
    let mut edits = edits.to_vec();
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
        if let Some(&first) = replaced.first() {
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
        // Typing right after a link doesn't extend the link.
        let leaving = before.zip(after).is_some_and(|(b, a)| {
            para.atoms[b].link.is_some_and(|link| {
                para.atoms[a].link.map(|l| l.span.start) != Some(link.span.start)
            })
        });
        let around = texts
            .iter()
            .copied()
            .find(|&i| para.atoms[i].range.start <= at && at <= para.atoms[i].range.end);
        match before.filter(|_| !leaving).or(after).or(around) {
            Some(i) => {
                let offset = at - para.atoms[i].range.start;
                adds[i].push((offset, new.clone(), None));
            }
            None => {
                let rpr = para
                    .atoms
                    .iter()
                    .rev()
                    .find(|a| a.kind == Kind::Element)
                    .map(|a| whole(xml, a.run, dialect).to_owned())
                    .unwrap_or_else(|| mark_properties(xml, para.node, dialect));
                appended.push_str(&run(xml, new, &rpr, dialect));
            }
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
                content.push_str(&encode(xml, &old[done..point], rpr, dialect, field));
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
        content.push_str(&encode(xml, &old[done..], rpr, dialect, field));
        content.push_str(&close_text(xml, dialect));
        out.push((atom.node.span.clone(), content));
    }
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
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for op in
        similar::capture_diff_slices_deadline(Algorithm::Myers, &old, &lines, Some(diff_deadline()))
    {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (a, b) = (op.old_range(), op.new_range());
        let pairs = a.len().min(b.len());
        for k in 0..pairs {
            out.push(Step::Replace(a.start + k, lines[b.start + k].to_owned()));
        }
        for i in a.start + pairs..a.end {
            out.push(Step::Delete(i));
        }
        for line in &lines[b.start + pairs..b.end] {
            out.push(Step::Insert(
                (a.start + pairs).checked_sub(1),
                (*line).to_owned(),
            ));
        }
    }
    out
}
