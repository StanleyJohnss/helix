//! Small helpers over quick-xml. Names are matched by local name so that any
//! namespace prefix works. Only predefined and numeric entities are resolved.
use anyhow::{Result, ensure};
use quick_xml::{
    Reader,
    events::{BytesRef, BytesStart, Event},
};

const NODES: usize = 2_000_000;
const DEPTH: usize = 128;

#[derive(Default)]
pub struct Node {
    pub name: String,
    attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    /// Exact attribute name, including any prefix.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The relationship id, whatever its prefix is.
    pub fn rel(&self) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.ends_with(":id"))
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn path(&self, names: &[&str]) -> Option<&Node> {
        names.iter().try_fold(self, |node, name| node.child(name))
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Every descendant with this name, in document order.
    pub fn find<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for child in &self.children {
            if child.name == name {
                out.push(child);
            }
            child.find(name, out);
        }
    }
}

pub fn local(name: &[u8]) -> &[u8] {
    name.rsplit(|b| *b == b':').next().unwrap_or(name)
}

pub fn attrs(start: &BytesStart) -> Vec<(String, String)> {
    start
        .attributes()
        .with_checks(false)
        .map_while(|a| a.ok())
        .map(|a| {
            let value = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(&a.value).into_owned());
            (String::from_utf8_lossy(a.key.as_ref()).into_owned(), value)
        })
        .collect()
}

pub fn attr(start: &BytesStart, name: &str) -> Option<String> {
    let a = start
        .attributes()
        .with_checks(false)
        .map_while(|a| a.ok())
        .find(|a| a.key.as_ref() == name.as_bytes())?;
    a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
        .ok()
        .map(|v| v.into_owned())
}

pub fn reference(entity: &BytesRef, out: &mut String) {
    if let Ok(Some(c)) = entity.resolve_char_ref() {
        out.push(c);
        return;
    }
    match &**entity {
        b"amp" => out.push('&'),
        b"lt" => out.push('<'),
        b"gt" => out.push('>'),
        b"quot" => out.push('"'),
        b"apos" => out.push('\''),
        _ => {}
    }
}

/// Appends the character data of an event.
pub fn text(event: &Event, out: &mut String) {
    match event {
        Event::Text(t) => out.push_str(&t.xml11_content().unwrap_or_default()),
        Event::CData(t) => out.push_str(&t.xml11_content().unwrap_or_default()),
        Event::GeneralRef(r) => reference(r, out),
        _ => {}
    }
}

pub fn parse(bytes: &[u8]) -> Result<Node> {
    let mut reader = Reader::from_reader(bytes);
    let mut stack = vec![Node::default()];
    let mut nodes = 0;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                nodes += 1;
                ensure!(
                    nodes <= NODES && stack.len() <= DEPTH,
                    "A part of the workbook is too complex."
                );
                let node = Node {
                    name: String::from_utf8_lossy(local(e.name().as_ref())).into_owned(),
                    attrs: attrs(e),
                    ..Node::default()
                };
                if matches!(event, Event::Start(_)) {
                    stack.push(node);
                } else if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                }
            }
            Event::End(_) => {
                if stack.len() > 1
                    && let Some(node) = stack.pop()
                    && let Some(parent) = stack.last_mut()
                {
                    parent.children.push(node);
                }
            }
            Event::Eof => break,
            other => {
                if let Some(node) = stack.last_mut() {
                    text(other, &mut node.text);
                }
            }
        }
    }
    ensure!(stack.len() == 1, "A part of the workbook is cut off.");
    Ok(stack
        .pop()
        .and_then(|mut root| root.children.pop())
        .unwrap_or_default())
}

/// Text for XML content or attributes, without characters XML forbids.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Written as references so that attributes keep them.
            '\r' => out.push_str("&#13;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

/// Resolves a relationship target against the part that names it.
pub fn resolve(part: &str, target: &str) -> String {
    let mut out: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        let mut dir: Vec<&str> = part.split('/').collect();
        dir.pop();
        dir
    };
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.join("/")
}

pub fn rels_of(part: &str) -> String {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let slash = if dir.is_empty() { "" } else { "/" };
    format!("{dir}{slash}_rels/{file}.rels")
}
