//! Byte spans of XML elements, so that a part can be changed in a few places
//! and keep everything else as it was written.
use super::xml;
use anyhow::{Result, ensure};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::ops::Range;

/// Kept small: a sheet has millions of these, so attributes are read on demand.
#[derive(Clone, Copy)]
pub struct Element<'a> {
    /// The whole part.
    text: &'a str,
    pub start: usize,
    /// Just past the start tag.
    pub body: usize,
    /// Where the end tag starts. Equal to `end` for an empty element.
    pub close: usize,
    pub end: usize,
    pub depth: usize,
}

impl<'a> Element<'a> {
    fn inside(&self) -> &'a str {
        let tag = &self.text[self.start + 1..self.body - 1];
        tag.strip_suffix('/').unwrap_or(tag)
    }

    /// Qualified name, with any prefix.
    pub fn name(&self) -> &'a str {
        let inside = self.inside();
        let end = inside.find(char::is_whitespace).unwrap_or(inside.len());
        &inside[..end]
    }

    pub fn local(&self) -> &'a str {
        let name = self.name();
        name.rsplit(':').next().unwrap_or(name)
    }

    pub fn prefix(&self) -> &'a str {
        &self.name()[..self.name().len() - self.local().len()]
    }

    pub fn span(&self) -> Range<usize> {
        self.start..self.end
    }

    pub fn empty(&self) -> bool {
        self.close == self.end
    }

    fn tag_start(&self) -> BytesStart<'a> {
        BytesStart::from_content(self.inside(), self.name().len())
    }

    pub fn attr(&self, name: &str) -> Option<String> {
        xml::attr(&self.tag_start(), name)
    }

    /// The relationship id, whatever its prefix is.
    pub fn rel(&self) -> Option<String> {
        let attrs = xml::attrs(&self.tag_start());
        attrs
            .into_iter()
            .find(|a| a.0.ends_with(":id"))
            .map(|a| a.1)
    }

    /// An editable copy of the start tag.
    pub fn edit(&self) -> Tag {
        Tag {
            name: self.name().to_owned(),
            attrs: xml::attrs(&self.tag_start()),
        }
    }
}

pub struct Tag {
    pub name: String,
    attrs: Vec<(String, String)>,
}

impl Tag {
    pub fn set(&mut self, name: &str, value: Option<String>) {
        let at = self.attrs.iter().position(|a| a.0 == name);
        match (at, value) {
            (Some(i), Some(value)) => self.attrs[i].1 = value,
            (Some(i), None) => {
                self.attrs.remove(i);
            }
            (None, Some(value)) => self.attrs.push((name.into(), value)),
            (None, None) => {}
        }
    }

    /// The start tag, or the whole element when `empty`.
    pub fn write(&self, empty: bool) -> String {
        let mut out = format!("<{}", self.name);
        for (k, v) in &self.attrs {
            out.push_str(&format!(" {k}=\"{}\"", xml::escape(v)));
        }
        out.push_str(if empty { "/>" } else { ">" });
        out
    }
}

/// All elements in document order. The text must be UTF-8 without a mark.
pub fn elements(text: &str) -> Result<Vec<Element<'_>>> {
    ensure!(!text.starts_with('\u{feff}'), "Unexpected byte order mark.");
    let mut reader = Reader::from_str(text);
    let mut out: Vec<Element> = Vec::new();
    let mut open = Vec::new();
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let end = reader.buffer_position() as usize;
        match &event {
            Event::Start(_) | Event::Empty(_) => {
                ensure!(
                    out.len() < 20_000_000 && open.len() < 128,
                    "A part of the workbook is too complex."
                );
                out.push(Element {
                    text,
                    start,
                    body: end,
                    close: end,
                    end,
                    depth: open.len(),
                });
                if matches!(event, Event::Start(_)) {
                    open.push(out.len() - 1);
                }
            }
            Event::End(_) => {
                if let Some(i) = open.pop() {
                    out[i].close = start;
                    out[i].end = end;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(open.is_empty(), "A part of the workbook is cut off.");
    Ok(out)
}

/// Replaces spans of `text`. They must not overlap; equal positions apply in
/// the order given.
pub fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (range, new) in edits {
        out.push_str(&text[copied..range.start]);
        out.push_str(&new);
        copied = range.end;
    }
    out.push_str(&text[copied..]);
    out
}
