//! OOXML packages. Parts are parsed into a tree that remembers byte spans, so
//! an edit splices new XML into the original part and copies every other zip
//! entry without recompressing it.
use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, events::Event};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    ops::Range,
    time::{Duration, Instant},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const ENTRIES: usize = 10_000;
const UNPACKED: u64 = 768 * 1024 * 1024;
const PART: u64 = 128 * 1024 * 1024;
/// Nodes, plus half the attributes, of all parts of a package together.
const NODES: usize = 4_000_000;
const DEPTH: usize = 192;

/// Transitional and Strict URIs map to the prefixes the readers match on.
const NAMESPACES: &[(&str, &str)] = &[
    ("wordprocessingml/2006/main", "w"),
    ("wordprocessingml/main", "w"),
    ("drawingml/2006/main", "a"),
    ("drawingml/main", "a"),
    ("presentationml/2006/main", "p"),
    ("presentationml/main", "p"),
    ("officeDocument/2006/relationships", "r"),
    ("officeDocument/relationships", "r"),
    ("drawingml/2006/wordprocessingDrawing", "wp"),
    ("drawingml/wordprocessingDrawing", "wp"),
    ("drawingml/2006/picture", "pic"),
    ("drawingml/picture", "pic"),
    ("drawingml/2006/chart", "c"),
    ("drawingml/chart", "c"),
    ("markup-compatibility/2006", "mc"),
    ("officeDocument/2006/math", "m"),
    ("officeDocument/math", "m"),
    ("urn:schemas-microsoft-com:vml", "v"),
    ("office/word/2010/wordprocessingShape", "wps"),
    ("office/word/2010/wordml", "w14"),
];

#[derive(Clone, Debug, Default)]
pub struct Node {
    /// Canonical `prefix:local`. Empty for character data.
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<Node>,
    pub text: String,
    /// The whole element in the source.
    pub span: Range<usize>,
    /// Between the tags. Empty at `span.end` for a self-closing element.
    pub inner: Range<usize>,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn num(&self, name: &str) -> Option<f64> {
        self.attr(name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
    }
    pub fn child(&self, tag: &str) -> Option<&Node> {
        self.kids.iter().find(|k| k.tag == tag)
    }
    pub fn all<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> {
        self.kids.iter().filter(move |k| k.tag == tag)
    }
    pub fn path(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |node, tag| node.child(tag))
    }
    /// The first descendant with the tag, in document order.
    pub fn find(&self, tag: &str) -> Option<&Node> {
        self.kids
            .iter()
            .find_map(|k| if k.tag == tag { Some(k) } else { k.find(tag) })
    }
    pub fn collect<'a>(&'a self, tag: &str, out: &mut Vec<&'a Node>) {
        for kid in &self.kids {
            if kid.tag == tag {
                out.push(kid);
            } else {
                kid.collect(tag, out);
            }
        }
    }
    /// All character data below this node.
    pub fn content(&self) -> String {
        let mut out = self.text.clone();
        for kid in &self.kids {
            out.push_str(&kid.content());
        }
        out
    }
    /// The branch of `mc:AlternateContent` to read.
    pub fn choice(&self) -> Option<&Node> {
        self.child("mc:Choice")
            .or_else(|| self.child("mc:Fallback"))
    }
}

pub struct Xml {
    pub src: String,
    pub root: Node,
    /// Canonical prefix to the one this part declares.
    prefixes: Vec<(&'static str, String)>,
}

fn canonical(uri: &str) -> Option<&'static str> {
    NAMESPACES
        .iter()
        .find(|(end, _)| uri.ends_with(end))
        .map(|(_, prefix)| *prefix)
}

impl Xml {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        Self::parse_within(bytes, NODES).map(|parsed| parsed.0)
    }

    /// Also returns how much of the budget the tree takes.
    fn parse_within(bytes: Vec<u8>, budget: usize) -> Result<(Self, usize)> {
        let src = String::from_utf8(bytes)
            .ok()
            .context("A part isn't UTF-8 XML.")?;
        // The reader skips a byte order mark without counting it, which would
        // shift every span.
        let src = match src.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => src,
        };
        let mut reader = Reader::from_str(&src);
        let mut stack: Vec<(Node, usize)> = vec![(Node::default(), 0)];
        let mut scopes: Vec<(String, String)> = Vec::new();
        let mut prefixes: Vec<(&'static str, String)> = Vec::new();
        let (mut nodes, mut attributes) = (0, 0);
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event().context("A part has malformed XML.")?;
            let end = reader.buffer_position() as usize;
            ensure!(
                nodes + attributes / 2 < budget,
                "The document is too large to open."
            );
            let empty = matches!(event, Event::Empty(_));
            let text = match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    ensure!(stack.len() < DEPTH, "The document is nested too deeply.");
                    let mark = scopes.len();
                    let mut raw = Vec::new();
                    for attribute in tag.attributes() {
                        let attribute = attribute.context("A part has malformed XML.")?;
                        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                        let value = attribute
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .context("A part has malformed XML.")?
                            .into_owned();
                        if key == "xmlns" || key.starts_with("xmlns:") {
                            let prefix = key.get(6..).unwrap_or_default().to_owned();
                            if let Some(known) = canonical(&value)
                                && !prefixes.iter().any(|(k, _)| *k == known)
                            {
                                prefixes.push((known, prefix.clone()));
                            }
                            scopes.push((prefix, value.clone()));
                        }
                        raw.push((key, value));
                    }
                    let resolve = |name: &str, element: bool| {
                        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
                        if prefix.is_empty() && !element {
                            return name.to_owned();
                        }
                        let known = scopes
                            .iter()
                            .rev()
                            .find(|(p, _)| p == prefix)
                            .and_then(|(_, uri)| canonical(uri));
                        match known {
                            Some(known) => format!("{known}:{local}"),
                            None if element && prefix.is_empty() => local.to_owned(),
                            None => name.to_owned(),
                        }
                    };
                    nodes += 1;
                    attributes += raw.len();
                    let node = Node {
                        tag: resolve(&String::from_utf8_lossy(tag.name().as_ref()), true),
                        attrs: raw
                            .into_iter()
                            .map(|(k, v)| (resolve(&k, false), v))
                            .collect(),
                        span: start..end,
                        inner: end..end,
                        ..Node::default()
                    };
                    if empty {
                        scopes.truncate(mark);
                        if let Some((parent, _)) = stack.last_mut() {
                            parent.kids.push(node);
                        }
                    } else {
                        stack.push((node, mark));
                    }
                    continue;
                }
                Event::End(_) => {
                    ensure!(stack.len() > 1, "A part has malformed XML.");
                    if let Some((mut node, mark)) = stack.pop() {
                        node.inner.end = start;
                        node.span.end = end;
                        scopes.truncate(mark);
                        if let Some((parent, _)) = stack.last_mut() {
                            parent.kids.push(node);
                        }
                    }
                    continue;
                }
                Event::Text(t) => t
                    .xml10_content()
                    .context("A part has malformed XML.")?
                    .into_owned(),
                Event::CData(t) => t
                    .decode()
                    .context("A part has malformed XML.")?
                    .into_owned(),
                Event::GeneralRef(r) => {
                    match r.resolve_char_ref().context("Bad character reference")? {
                        Some(c) => c.to_string(),
                        None => match &*r.decode().context("A part has malformed XML.")? {
                            "amp" => "&".into(),
                            "lt" => "<".into(),
                            "gt" => ">".into(),
                            "quot" => "\"".into(),
                            "apos" => "'".into(),
                            _ => bail!("A part uses an unknown XML entity."),
                        },
                    }
                }
                Event::DocType(_) => bail!("A part declares a DTD."),
                Event::Eof => break,
                _ => continue,
            };
            if let Some((parent, _)) = stack.last_mut() {
                match parent.kids.last_mut() {
                    Some(last) if last.tag.is_empty() => {
                        last.text.push_str(&text);
                        last.span.end = end;
                    }
                    _ => {
                        nodes += 1;
                        parent.kids.push(Node {
                            text,
                            span: start..end,
                            inner: start..end,
                            ..Node::default()
                        })
                    }
                }
            }
        }
        ensure!(stack.len() == 1, "A part has unclosed elements.");
        let root = stack
            .pop()
            .and_then(|(top, _)| top.kids.into_iter().find(|k| !k.tag.is_empty()))
            .context("A part is empty.")?;
        let cost = nodes + attributes / 2;
        Ok((
            Self {
                src,
                root,
                prefixes,
            },
            cost,
        ))
    }

    pub fn raw(&self, node: &Node) -> &str {
        &self.src[node.span.clone()]
    }

    /// Renames canonical prefixes in generated XML to the ones of this part.
    pub fn adapt(&self, fragment: String) -> String {
        let renamed: Vec<_> = self
            .prefixes
            .iter()
            .filter(|(known, actual)| known != actual)
            .collect();
        if renamed.is_empty() {
            return fragment;
        }
        let mut out = String::new();
        let mut inside = false;
        let mut rest = fragment.as_str();
        while let Some(c) = rest.chars().next() {
            let before = out.ends_with(['<', ' ']) || out.ends_with("</");
            if inside && before {
                let found = renamed.iter().find(|(known, _)| {
                    rest.strip_prefix(*known)
                        .is_some_and(|r| r.starts_with(':'))
                });
                if let Some((known, actual)) = found {
                    rest = &rest[known.len() + 1..];
                    if !actual.is_empty() {
                        out.push_str(actual);
                        out.push(':');
                    }
                    continue;
                }
            }
            inside = match c {
                '<' => true,
                '>' => false,
                _ => inside,
            };
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// Adds XML as the last children of `node`, or before `before`.
    pub fn append(&self, node: &Node, before: Option<&Node>, xml: &str) -> Splice {
        if let Some(before) = before {
            return (before.span.start..before.span.start, xml.to_owned());
        }
        let raw = self.raw(node);
        match raw.strip_suffix("/>") {
            Some(open) => {
                let name = raw[1..]
                    .split([' ', '/', '\t', '\r', '\n'])
                    .next()
                    .unwrap_or_default();
                (node.span.clone(), format!("{open}>{xml}</{name}>"))
            }
            None => (node.inner.end..node.inner.end, xml.to_owned()),
        }
    }
}

pub type Splice = (Range<usize>, String);

pub fn splice(source: &str, mut edits: Vec<Splice>) -> Result<String> {
    // Stable, so several insertions at one point keep their order.
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(source.len());
    let mut done = 0;
    for (range, replacement) in edits {
        ensure!(
            range.start >= done,
            "Two changes overlap. Combine them into one."
        );
        out.push_str(
            source
                .get(done..range.start)
                .context("Invalid edit range")?,
        );
        out.push_str(&replacement);
        done = range.end;
    }
    out.push_str(source.get(done..).context("Invalid edit range")?);
    Ok(out)
}

/// Escapes text for XML and drops characters XML 1.0 can't carry.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Literal ones turn into spaces in a rewritten attribute.
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Rel {
    pub id: String,
    /// The last segment of the type URI, such as `image`.
    pub kind: String,
    /// A part name, or the URL of an external target.
    pub target: String,
    pub external: bool,
}

pub struct Package<'a> {
    /// Parsed once. Reading needs `&mut`, and callers share the package.
    zip: RefCell<ZipArchive<Cursor<&'a [u8]>>>,
    names: Vec<String>,
    /// The cost of each part parsed so far, charged once per part.
    parsed: RefCell<BTreeMap<String, usize>>,
    /// New contents. `None` removes the part.
    changed: BTreeMap<String, Option<Vec<u8>>>,
}

pub const REL_BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

impl<'a> Package<'a> {
    pub fn open(source: &'a [u8]) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(source))
            .context("The file isn't a valid Office package.")?;
        ensure!(zip.len() <= ENTRIES, "The package has too many parts.");
        let mut names = Vec::with_capacity(zip.len());
        let mut total = 0u64;
        for i in 0..zip.len() {
            let file = zip.by_index_raw(i)?;
            let name = file.name()?.into_owned();
            ensure!(
                !name.starts_with('/')
                    && !name.contains('\\')
                    && !name.split('/').any(|s| s == ".."),
                "The package has an unsafe part name."
            );
            total = total.saturating_add(file.size());
            ensure!(total <= UNPACKED, "The package is too large when unpacked.");
            names.push(name);
        }
        Ok(Self {
            zip: RefCell::new(zip),
            names,
            parsed: RefCell::new(BTreeMap::new()),
            changed: BTreeMap::new(),
        })
    }

    pub fn has(&self, name: &str) -> bool {
        match self.changed.get(name) {
            Some(part) => part.is_some(),
            None => self.names.iter().any(|n| n == name),
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names
            .iter()
            .chain(self.changed.keys().filter(|k| !self.names.contains(k)))
            .map(String::as_str)
            .filter(|n| self.has(n))
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        if let Some(part) = self.changed.get(name) {
            return part.clone().context("The part was removed.");
        }
        let mut zip = self.zip.borrow_mut();
        let file = zip
            .by_name(name)
            .with_context(|| format!("The package has no part {name}."))?;
        // The declared sizes were checked against the total, so hold to them.
        let size = file.size();
        ensure!(size <= PART, "A part is too large.");
        let mut out = Vec::new();
        file.take(size + 1)
            .read_to_end(&mut out)
            .context("A part is damaged.")?;
        ensure!(out.len() as u64 <= size, "A part is larger than it claims.");
        Ok(out)
    }

    pub fn xml(&self, name: &str) -> Result<Xml> {
        let bytes = self.read(name)?;
        let used: usize = self
            .parsed
            .borrow()
            .iter()
            .filter(|(other, _)| *other != name)
            .map(|(_, cost)| cost)
            .sum();
        let (xml, cost) = Xml::parse_within(bytes, NODES.saturating_sub(used))
            .with_context(|| format!("Can't read {name}."))?;
        self.parsed.borrow_mut().insert(name.to_owned(), cost);
        Ok(xml)
    }

    pub fn put(&mut self, name: &str, bytes: impl Into<Vec<u8>>) {
        self.changed.insert(name.to_owned(), Some(bytes.into()));
    }

    pub fn remove(&mut self, name: &str) {
        self.changed.insert(name.to_owned(), None);
    }

    /// An unused part name such as `word/media/image3.png`.
    pub fn free(&self, prefix: &str, suffix: &str) -> (String, usize) {
        let mut n = 1;
        loop {
            let name = format!("{prefix}{n}{suffix}");
            if !self.has(&name) {
                return (name, n);
            }
            n += 1;
        }
    }

    pub fn rels(&self, part: &str) -> Result<Vec<Rel>> {
        let name = rels_name(part);
        if !self.has(&name) {
            return Ok(Vec::new());
        }
        let xml = self.xml(&name)?;
        let base = part.rsplit_once('/').map_or("", |(dir, _)| dir);
        Ok(xml
            .root
            .all("Relationship")
            .filter_map(|r| {
                let external = r.attr("TargetMode") == Some("External");
                let target = r.attr("Target")?;
                Some(Rel {
                    id: r.attr("Id")?.to_owned(),
                    kind: r.attr("Type")?.rsplit('/').next()?.to_owned(),
                    target: if external {
                        target.to_owned()
                    } else {
                        resolve(base, target)
                    },
                    external,
                })
            })
            .collect())
    }

    /// The main part named by the package relationships.
    pub fn main(&self) -> Result<String> {
        self.rels("")?
            .into_iter()
            .find(|r| r.kind == "officeDocument")
            .map(|r| r.target)
            .context("The package has no main document.")
    }

    /// Adds a relationship from `part` and returns its ID.
    pub fn relate(
        &mut self,
        part: &str,
        kind: &str,
        target: &str,
        external: bool,
    ) -> Result<String> {
        let name = rels_name(part);
        let used = self.rels(part)?;
        let mut n = used.len() + 1;
        while used.iter().any(|r| r.id == format!("rId{n}")) {
            n += 1;
        }
        let mode = if external {
            " TargetMode=\"External\""
        } else {
            ""
        };
        let target = if external {
            target.to_owned()
        } else {
            format!("/{target}")
        };
        let entry = format!(
            "<Relationship Id=\"rId{n}\" Type=\"{REL_BASE}{kind}\" Target=\"{}\"{mode}/>",
            escape(&target)
        );
        if self.has(&name) {
            let xml = self.xml(&name)?;
            let out = splice(&xml.src, vec![xml.append(&xml.root, None, &entry)])?;
            self.put(&name, out);
        } else {
            self.put(&name, relationships(&entry));
        }
        Ok(format!("rId{n}"))
    }

    pub fn unrelate(&mut self, part: &str, id: &str) -> Result<()> {
        let name = rels_name(part);
        let xml = self.xml(&name)?;
        let edits = xml
            .root
            .all("Relationship")
            .filter(|r| r.attr("Id") == Some(id))
            .map(|r| (r.span.clone(), String::new()))
            .collect();
        let out = splice(&xml.src, edits)?;
        self.put(&name, out);
        Ok(())
    }

    /// Sets or, with `None`, drops the content type of a part.
    pub fn content_type(&mut self, part: &str, mime: Option<&str>) -> Result<()> {
        const TYPES: &str = "[Content_Types].xml";
        let xml = self.xml(TYPES)?;
        let full = format!("/{part}");
        let mut edits: Vec<Splice> = xml
            .root
            .all("Override")
            .filter(|o| o.attr("PartName") == Some(&full))
            .map(|o| (o.span.clone(), String::new()))
            .collect();
        if let Some(mime) = mime {
            let entry = format!(
                "<Override PartName=\"{}\" ContentType=\"{mime}\"/>",
                escape(&full)
            );
            edits.push(xml.append(&xml.root, None, &entry));
        }
        let out = splice(&xml.src, edits)?;
        self.put(TYPES, out);
        Ok(())
    }

    pub fn default_type(&mut self, extension: &str, mime: &str) -> Result<()> {
        const TYPES: &str = "[Content_Types].xml";
        let xml = self.xml(TYPES)?;
        let known = xml.root.all("Default").any(|d| {
            d.attr("Extension")
                .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        });
        if !known {
            let entry = format!("<Default Extension=\"{extension}\" ContentType=\"{mime}\"/>");
            let first = xml.root.kids.first();
            let out = splice(&xml.src, vec![xml.append(&xml.root, first, &entry)])?;
            self.put(TYPES, out);
        }
        Ok(())
    }

    pub fn save(&self) -> Result<Vec<u8>> {
        let mut zip = self.zip.borrow_mut();
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let file = zip.by_index_raw(i)?;
            let name = file.name()?.into_owned();
            match self.changed.get(&name) {
                None => out.raw_copy_file(file)?,
                Some(Some(bytes)) => {
                    drop(file);
                    // Parsing drops a byte order mark; the part keeps it.
                    let mut head = [0; 3];
                    let marked =
                        zip.by_index(i)?.read_exact(&mut head).is_ok() && head == *b"\xef\xbb\xbf";
                    out.start_file(name, options())?;
                    if marked && !bytes.starts_with(&head) {
                        out.write_all(&head)?;
                    }
                    out.write_all(bytes)?;
                }
                Some(None) => {}
            }
        }
        for (name, bytes) in &self.changed {
            if let Some(bytes) = bytes
                && !self.names.contains(name)
            {
                out.start_file(name.as_str(), options())?;
                out.write_all(bytes)?;
            }
        }
        Ok(out.finish()?.into_inner())
    }
}

fn options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

/// A new package from scratch.
pub fn pack(parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        out.start_file(name.as_str(), options())?;
        out.write_all(bytes)?;
    }
    Ok(out.finish()?.into_inner())
}

pub const DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

pub fn relationships(entries: &str) -> Vec<u8> {
    format!("{DECLARATION}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{entries}</Relationships>").into_bytes()
}

fn rels_name(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None if part.is_empty() => "_rels/.rels".into(),
        None => format!("_rels/{part}.rels"),
    }
}

fn resolve(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').filter(|s| !s.is_empty()).collect()
    };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            segment => parts.push(segment),
        }
    }
    parts.join("/")
}

/// When a diff should settle for larger changed blocks.
pub fn diff_deadline() -> Instant {
    Instant::now() + Duration::from_secs(1)
}

/// Differences whose ranges follow one another. The library can hand
/// out ranges that overlap, which would cut text apart, so anything out of
/// order is replaced as a whole.
pub fn diff_ops<T: Eq + std::hash::Hash + Ord>(
    algorithm: similar::Algorithm,
    a: &[T],
    b: &[T],
) -> Vec<similar::DiffOp> {
    use similar::DiffOp;
    let ops = similar::capture_diff_slices_deadline(algorithm, a, b, Some(diff_deadline()));
    let (mut i, mut j) = (0, 0);
    let ordered = ops.iter().all(|op| {
        let (x, y) = (op.old_range(), op.new_range());
        let follows = x.start == i && y.start == j && x.end <= a.len() && y.end <= b.len();
        (i, j) = (x.end, y.end);
        follows && (!matches!(op, DiffOp::Equal { .. }) || a[x] == b[y])
    });
    if ordered && i == a.len() && j == b.len() {
        return ops;
    }
    vec![DiffOp::Replace {
        old_index: 0,
        old_len: a.len(),
        new_index: 0,
        new_len: b.len(),
    }]
}

/// English Metric Units per point.
pub const EMU: f64 = 12_700.0;

pub fn points(emu: f64) -> f64 {
    round(emu / EMU)
}

pub fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Pixel size and file extension of a PNG, JPEG or GIF.
pub fn image_size(bytes: &[u8]) -> Result<(u32, u32, &'static str)> {
    let be16 = |i: usize| Some(u16::from_be_bytes(bytes.get(i..i + 2)?.try_into().ok()?) as u32);
    let le16 = |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?) as u32);
    let be32 = |i: usize| Some(u32::from_be_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    let size = if bytes.starts_with(b"\x89PNG") {
        be32(16).zip(be32(20)).map(|(w, h)| (w, h, "png"))
    } else if bytes.starts_with(b"GIF8") {
        le16(6).zip(le16(8)).map(|(w, h)| (w, h, "gif"))
    } else if bytes.starts_with(b"\xff\xd8") {
        let mut i = 2;
        loop {
            let Some(marker) = bytes.get(i + 1).filter(|_| bytes.get(i) == Some(&0xff)) else {
                break None;
            };
            if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                break be16(i + 7).zip(be16(i + 5)).map(|(w, h)| (w, h, "jpeg"));
            }
            match be16(i + 2) {
                _ if *marker == 0xff => i += 1,
                Some(length) => i += 2 + length as usize,
                None => break None,
            }
        }
    } else {
        None
    };
    size.filter(|(w, h, _)| *w > 0 && *h > 0)
        .context("Only PNG, JPEG and GIF images can be embedded.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn escaped_white_space_survives_attributes() {
        let value = "a\nb\tc\rd";
        let xml = format!("<e v=\"{}\"/>", super::escape(value));
        assert!(!xml.contains(['\n', '\t', '\r']), "{xml}");
        let parsed = super::Xml::parse(xml.into_bytes()).unwrap();
        assert_eq!(parsed.root.attr("v"), Some(value));
    }
}
