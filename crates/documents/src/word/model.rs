//! Styles, numbering, themes and the viewer model of a Word document.
use super::{Doc, cell_blocks, label_marker, rows, textbox_paragraphs};
use crate::package::{Node, Package, Rel, points, round};
use crate::word::para::{Dialect, Kind, Para, symbol};
use anyhow::Result;
use serde_json::{Map, Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Default)]
pub struct Theme {
    pub colors: BTreeMap<String, String>,
    pub major: Option<String>,
    pub minor: Option<String>,
}

impl Theme {
    pub fn read(pkg: &Package, part: Option<&str>) -> Self {
        let mut theme = Theme::default();
        let Some(xml) = part.and_then(|p| pkg.xml(p).ok()) else {
            return theme;
        };
        if let Some(scheme) = xml.root.find("a:clrScheme") {
            for entry in scheme.kids.iter().filter(|k| !k.tag.is_empty()) {
                let color = entry.kids.iter().find_map(|c| match c.tag.as_str() {
                    "a:srgbClr" => c.attr("val"),
                    "a:sysClr" => c.attr("lastClr"),
                    _ => None,
                });
                if let Some(color) = color.and_then(hex) {
                    theme
                        .colors
                        .insert(entry.tag.trim_start_matches("a:").to_owned(), color);
                }
            }
        }
        let font = |which: &str| {
            xml.root
                .find(which)
                .and_then(|f| f.child("a:latin"))
                .and_then(|l| l.attr("typeface"))
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        theme.major = font("a:majorFont");
        theme.minor = font("a:minorFont");
        theme
    }
}

/// `#rrggbb` from six hex digits.
pub fn hex(value: &str) -> Option<String> {
    (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", value.to_ascii_lowercase()))
}

/// Scales each channel by `factor` and then moves it towards white by `lift`.
pub fn adjust(color: &str, factor: f64, lift: f64) -> String {
    let Ok(n) = u32::from_str_radix(color.trim_start_matches('#'), 16) else {
        return color.to_owned();
    };
    let channel = |shift: u32| {
        let v = f64::from((n >> shift) & 0xff) * factor;
        (v + (255.0 - v) * lift).round().clamp(0.0, 255.0) as u32
    };
    format!("#{:02x}{:02x}{:02x}", channel(16), channel(8), channel(0))
}

pub fn word_color(node: &Node, attr: &str, prefix: &str, theme: &Theme) -> Option<String> {
    let themed = node.attr(&format!("w:{prefix}Color")).and_then(|name| {
        let name = match name {
            "dark1" | "text1" => "dk1",
            "light1" | "background1" => "lt1",
            "dark2" | "text2" => "dk2",
            "light2" | "background2" => "lt2",
            "hyperlink" => "hlink",
            "followedHyperlink" => "folHlink",
            other => other,
        };
        let color = theme.colors.get(name)?;
        let byte = |key: &str| {
            node.attr(&format!("w:{prefix}{key}"))
                .and_then(|v| u8::from_str_radix(v, 16).ok())
                .map(|v| f64::from(v) / 255.0)
        };
        let shade = byte("Shade").unwrap_or(1.0);
        let lift = byte("Tint").map_or(0.0, |t| 1.0 - t);
        Some(adjust(color, shade, lift))
    });
    themed.or_else(|| node.attr(attr).and_then(hex))
}

fn on(node: &Node) -> bool {
    !matches!(node.attr("w:val"), Some("0" | "false" | "off" | "none"))
}

fn twips(node: &Node, name: &str) -> Option<f64> {
    node.num(name).map(|v| round(v / 20.0))
}

#[derive(Clone, Default, PartialEq)]
pub struct RunProps {
    b: Option<bool>,
    i: Option<bool>,
    u: Option<bool>,
    s: Option<bool>,
    color: Option<String>,
    hl: Option<String>,
    size: Option<f64>,
    font: Option<String>,
    vert: Option<&'static str>,
    code: bool,
}

impl RunProps {
    pub fn apply(&mut self, rpr: &Node, theme: &Theme) {
        for p in &rpr.kids {
            match p.tag.as_str() {
                "w:b" => self.b = Some(on(p)),
                "w:i" => self.i = Some(on(p)),
                "w:u" => self.u = Some(on(p)),
                "w:strike" | "w:dstrike" => self.s = Some(on(p)),
                "w:color" => self.color = word_color(p, "w:val", "theme", theme),
                "w:highlight" => self.hl = p.attr("w:val").and_then(highlight),
                "w:shd" => {
                    if let Some(fill) = word_color(p, "w:fill", "themeFill", theme) {
                        self.hl = Some(fill);
                    }
                }
                "w:sz" => self.size = p.num("w:val").map(|v| v / 2.0),
                "w:rFonts" => {
                    let themed = p.attr("w:asciiTheme").and_then(|t| {
                        if t.starts_with("major") {
                            theme.major.clone()
                        } else {
                            theme.minor.clone()
                        }
                    });
                    if let Some(font) = themed.or_else(|| p.attr("w:ascii").map(str::to_owned)) {
                        let lower = font.to_ascii_lowercase();
                        self.code = ["courier", "consolas", "menlo", "monaco", "mono"]
                            .iter()
                            .any(|m| lower.contains(m));
                        self.font = Some(font);
                    }
                }
                "w:vertAlign" => {
                    self.vert = match p.attr("w:val") {
                        Some("superscript") => Some("sup"),
                        Some("subscript") => Some("sub"),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
    }

    pub fn run(&self, text: &str) -> Map<String, Value> {
        let mut run = Map::new();
        run.insert("t".into(), text.into());
        for (key, flag) in [("b", self.b), ("i", self.i), ("u", self.u), ("s", self.s)] {
            if flag == Some(true) {
                run.insert(key.into(), true.into());
            }
        }
        if self.code {
            run.insert("code".into(), true.into());
        }
        for (key, value) in [
            ("color", &self.color),
            ("hl", &self.hl),
            ("font", &self.font),
        ] {
            if let Some(value) = value {
                run.insert(key.into(), value.clone().into());
            }
        }
        if let Some(size) = self.size {
            run.insert("size".into(), size.into());
        }
        if let Some(vert) = self.vert {
            run.insert(vert.into(), true.into());
        }
        run
    }
}

fn highlight(name: &str) -> Option<String> {
    let color = match name {
        "yellow" => "#ffff00",
        "green" => "#00ff00",
        "cyan" => "#00ffff",
        "magenta" => "#ff00ff",
        "blue" => "#0000ff",
        "red" => "#ff0000",
        "darkBlue" => "#00008b",
        "darkCyan" => "#008b8b",
        "darkGreen" => "#006400",
        "darkMagenta" => "#8b008b",
        "darkRed" => "#8b0000",
        "darkYellow" => "#808000",
        "darkGray" => "#a9a9a9",
        "lightGray" => "#d3d3d3",
        "black" => "#000000",
        "white" => "#ffffff",
        _ => return None,
    };
    Some(color.into())
}

#[derive(Clone, Default)]
pub struct ParaProps {
    align: Option<&'static str>,
    left: Option<f64>,
    before: Option<f64>,
    after: Option<f64>,
    fill: Option<String>,
    pub num: Option<String>,
    pub level: Option<usize>,
    outline: Option<usize>,
    break_before: bool,
}

impl ParaProps {
    fn apply(&mut self, ppr: &Node, theme: &Theme) {
        for p in &ppr.kids {
            match p.tag.as_str() {
                "w:jc" => {
                    self.align = match p.attr("w:val") {
                        Some("center") => Some("center"),
                        Some("right" | "end") => Some("right"),
                        Some("both" | "distribute") => Some("justify"),
                        Some("left" | "start") => Some("left"),
                        _ => self.align,
                    }
                }
                "w:ind" => {
                    if let Some(left) = twips(p, "w:left").or_else(|| twips(p, "w:start")) {
                        self.left = Some(left);
                    }
                }
                "w:spacing" => {
                    self.before = twips(p, "w:before").or(self.before);
                    self.after = twips(p, "w:after").or(self.after);
                }
                "w:shd" => self.fill = word_color(p, "w:fill", "themeFill", theme),
                "w:numPr" => {
                    if let Some(id) = p.child("w:numId").and_then(|n| n.attr("w:val")) {
                        self.num = Some(id.to_owned());
                    }
                    if let Some(level) = p.child("w:ilvl").and_then(|n| n.num("w:val")) {
                        self.level = Some(level.clamp(0.0, 8.0) as usize);
                    }
                }
                "w:outlineLvl" => {
                    self.outline = p.num("w:val").map(|v| v.max(0.0) as usize);
                }
                "w:pageBreakBefore" => self.break_before = on(p),
                _ => {}
            }
        }
    }
}

pub struct Style {
    pub name: String,
    pub kind: String,
    based: Option<String>,
    ppr: Option<Node>,
    rpr: Option<Node>,
}

#[derive(Default)]
pub struct Styles {
    pub map: BTreeMap<String, Style>,
    default_paragraph: Option<String>,
    ppr: Option<Node>,
    rpr: Option<Node>,
}

impl Styles {
    pub fn read(pkg: &Package, part: Option<&str>) -> Result<Self> {
        let mut styles = Styles::default();
        let Some(part) = part else {
            return Ok(styles);
        };
        let xml = pkg.xml(part)?;
        let root = &xml.root;
        styles.ppr = root
            .path(&["w:docDefaults", "w:pPrDefault", "w:pPr"])
            .cloned();
        styles.rpr = root
            .path(&["w:docDefaults", "w:rPrDefault", "w:rPr"])
            .cloned();
        for style in root.all("w:style") {
            let Some(id) = style.attr("w:styleId") else {
                continue;
            };
            let kind = style.attr("w:type").unwrap_or("paragraph").to_owned();
            if kind == "paragraph" && matches!(style.attr("w:default"), Some("1" | "true")) {
                styles.default_paragraph = Some(id.to_owned());
            }
            let value = |tag: &str| style.child(tag).and_then(|n| n.attr("w:val"));
            styles.map.insert(
                id.to_owned(),
                Style {
                    name: value("w:name").unwrap_or(id).to_ascii_lowercase(),
                    kind,
                    based: value("w:basedOn").map(str::to_owned),
                    ppr: style.child("w:pPr").cloned(),
                    rpr: style.child("w:rPr").cloned(),
                },
            );
        }
        Ok(styles)
    }

    /// The style and what it is based on, the base first.
    fn chain(&self, id: Option<&str>) -> Vec<&Style> {
        let mut chain = Vec::new();
        let mut next = id;
        while let Some(style) = next.and_then(|id| self.map.get(id)) {
            chain.push(style);
            next = style.based.as_deref();
            if chain.len() > 20 {
                break;
            }
        }
        chain.reverse();
        chain
    }

    pub fn paragraph(&self, node: &Node, theme: &Theme) -> (ParaProps, RunProps, Option<usize>) {
        let ppr = node.child("w:pPr");
        let id = ppr
            .and_then(|p| p.child("w:pStyle"))
            .and_then(|s| s.attr("w:val"))
            .or(self.default_paragraph.as_deref());
        let chain = self.chain(id);
        let mut para = ParaProps::default();
        let mut run = RunProps::default();
        if let Some(defaults) = &self.ppr {
            para.apply(defaults, theme);
        }
        if let Some(defaults) = &self.rpr {
            run.apply(defaults, theme);
        }
        for style in &chain {
            if let Some(ppr) = &style.ppr {
                para.apply(ppr, theme);
            }
            if let Some(rpr) = &style.rpr {
                run.apply(rpr, theme);
            }
        }
        if let Some(ppr) = ppr {
            para.apply(ppr, theme);
        }
        let named = chain.iter().rev().find_map(|s| {
            if s.name == "title" {
                return Some(1);
            }
            let level = s.name.strip_prefix("heading ")?.parse::<usize>().ok()?;
            Some(level.clamp(1, 9))
        });
        let heading = named.or(para.outline.filter(|l| *l < 9).map(|l| l + 1));
        (para, run, heading)
    }

    pub fn character(&self, run: &mut RunProps, rpr: &Node, theme: &Theme) {
        let id = rpr.child("w:rStyle").and_then(|s| s.attr("w:val"));
        for style in self.chain(id) {
            if let Some(rpr) = &style.rpr {
                run.apply(rpr, theme);
            }
            if style.name.contains("code") {
                run.code = true;
            }
        }
        run.apply(rpr, theme);
    }
}

#[derive(Clone)]
struct Level {
    start: i64,
    format: String,
    text: String,
    left: Option<f64>,
}

#[derive(Default)]
pub struct Numbering {
    abstracts: BTreeMap<String, BTreeMap<usize, Level>>,
    /// numId to abstract ID and the levels that restart.
    nums: BTreeMap<String, (String, BTreeMap<usize, i64>)>,
    counters: BTreeMap<String, [Option<i64>; 9]>,
    restarted: BTreeSet<(String, usize)>,
}

fn level(node: &Node) -> Level {
    let value = |tag: &str| node.child(tag).and_then(|n| n.attr("w:val"));
    Level {
        start: value("w:start").and_then(|v| v.parse().ok()).unwrap_or(1),
        format: value("w:numFmt").unwrap_or("decimal").to_owned(),
        text: value("w:lvlText").unwrap_or_default().to_owned(),
        left: node
            .path(&["w:pPr", "w:ind"])
            .and_then(|i| twips(i, "w:left").or_else(|| twips(i, "w:start"))),
    }
}

impl Numbering {
    pub fn read(pkg: &Package, part: Option<&str>, styles: &Styles) -> Result<Self> {
        let mut out = Numbering::default();
        let Some(part) = part else {
            return Ok(out);
        };
        let xml = pkg.xml(part)?;
        let index = |n: &Node| n.num("w:ilvl").unwrap_or(0.0).clamp(0.0, 8.0) as usize;
        let mut links = Vec::new();
        for definition in xml.root.all("w:abstractNum") {
            let Some(id) = definition.attr("w:abstractNumId") else {
                continue;
            };
            if let Some(style) = definition
                .child("w:numStyleLink")
                .and_then(|l| l.attr("w:val"))
            {
                links.push((id.to_owned(), style.to_owned()));
            }
            out.abstracts.insert(
                id.to_owned(),
                definition
                    .all("w:lvl")
                    .map(|l| (index(l), level(l)))
                    .collect(),
            );
        }
        for num in xml.root.all("w:num") {
            let (Some(id), Some(base)) = (
                num.attr("w:numId"),
                num.child("w:abstractNumId").and_then(|a| a.attr("w:val")),
            ) else {
                continue;
            };
            let restarts = num
                .all("w:lvlOverride")
                .filter_map(|o| Some((index(o), o.child("w:startOverride")?.num("w:val")? as i64)))
                .collect();
            out.nums.insert(id.to_owned(), (base.to_owned(), restarts));
        }
        for (id, style) in links {
            let target = styles
                .map
                .get(&style)
                .and_then(|s| s.ppr.as_ref())
                .and_then(|p| p.path(&["w:numPr", "w:numId"]))
                .and_then(|n| n.attr("w:val"))
                .and_then(|num| out.nums.get(num))
                .and_then(|(base, _)| out.abstracts.get(base))
                .cloned();
            if let Some(levels) = target {
                out.abstracts.insert(id, levels);
            }
        }
        Ok(out)
    }

    /// Whether the list shows numbers rather than bullets at this level.
    pub fn ordered(&self, num: &str, depth: usize) -> Option<bool> {
        let (base, _) = self.nums.get(num)?;
        let level = self.abstracts.get(base)?.get(&depth)?;
        Some(!matches!(level.format.as_str(), "bullet" | "none"))
    }

    /// Advances the counter and returns the marker and indent of the item.
    pub fn next(&mut self, num: &str, depth: usize) -> Option<(String, Option<f64>)> {
        let (base, restarts) = self.nums.get(num)?.clone();
        let levels = self.abstracts.get(&base)?;
        let level = levels.get(&depth)?;
        let counters = self.counters.entry(base).or_default();
        if let Some(start) = restarts.get(&depth)
            && self.restarted.insert((num.to_owned(), depth))
        {
            counters[depth] = Some(*start);
        } else {
            counters[depth] = Some(counters[depth].map_or(level.start, |c| c.saturating_add(1)));
        }
        for deeper in counters.iter_mut().skip(depth + 1) {
            *deeper = None;
        }
        let marker = if level.format == "bullet" {
            level
                .text
                .chars()
                .next()
                .and_then(|c| symbol(c as u32))
                .map_or("•".into(), |c| c.to_string())
        } else if level.format == "none" {
            String::new()
        } else {
            let mut text = level.text.clone();
            for (k, counter) in counters.iter().enumerate().take(depth + 1) {
                let at = levels.get(&k);
                let value = counter.or(at.map(|l| l.start)).unwrap_or(1);
                let format = at.map_or("decimal", |l| &l.format);
                text = text.replace(&format!("%{}", k + 1), &number(value, format));
            }
            text
        };
        Some((marker, level.left))
    }
}

pub fn number(value: i64, format: &str) -> String {
    let letter = |base: u8| {
        if value < 1 {
            return value.to_string();
        }
        let c = char::from(base + ((value - 1) % 26) as u8);
        String::from(c).repeat((((value - 1) / 26) as usize + 1).min(4))
    };
    let roman = || {
        if !(1..4000).contains(&value) {
            return value.to_string();
        }
        let mut rest = value;
        let mut out = String::new();
        for (n, s) in [
            (1000, "m"),
            (900, "cm"),
            (500, "d"),
            (400, "cd"),
            (100, "c"),
            (90, "xc"),
            (50, "l"),
            (40, "xl"),
            (10, "x"),
            (9, "ix"),
            (5, "v"),
            (4, "iv"),
            (1, "i"),
        ] {
            while rest >= n {
                out.push_str(s);
                rest -= n;
            }
        }
        out
    };
    match format {
        "lowerLetter" => letter(b'a'),
        "upperLetter" => letter(b'A'),
        "lowerRoman" => roman(),
        "upperRoman" => roman().to_uppercase(),
        "decimalZero" => format!("{value:02}"),
        _ => value.to_string(),
    }
}

/// Builds the blocks of one part.
pub struct Builder<'a, 'd> {
    pub doc: &'d Doc<'a>,
    pub rels: Cow<'d, [Rel]>,
    pub numbering: Numbering,
    pub media: BTreeMap<String, Vec<u8>>,
    /// Package part to media name.
    names: BTreeMap<String, String>,
    pub approximate: BTreeSet<String>,
}

impl<'a, 'd> Builder<'a, 'd> {
    pub fn new(doc: &'d Doc<'a>, numbering: Numbering) -> Self {
        Builder {
            doc,
            rels: Cow::Borrowed(&doc.rels),
            numbering,
            media: BTreeMap::new(),
            names: BTreeMap::new(),
            approximate: BTreeSet::new(),
        }
    }

    fn note(&mut self, text: &str) {
        self.approximate.insert(text.to_owned());
    }

    fn image(&mut self, rel: &str) -> Option<String> {
        let rel = self.rels.iter().find(|r| r.id == rel)?;
        if rel.external {
            self.note("Linked images aren't loaded.");
            return None;
        }
        let part = rel.target.clone();
        if let Some(name) = self.names.get(&part) {
            return Some(name.clone());
        }
        let bytes = self.doc.pkg.read(&part).ok()?;
        let base = part.rsplit('/').next()?.to_owned();
        let name = if self.media.contains_key(&base) {
            format!("{}-{base}", self.names.len())
        } else {
            base
        };
        let lower = name.to_ascii_lowercase();
        if [".emf", ".wmf", ".tif", ".tiff"]
            .iter()
            .any(|e| lower.ends_with(e))
        {
            self.note("Some images use a format that may not display.");
        }
        self.media.insert(name.clone(), bytes);
        self.names.insert(part, name.clone());
        Some(name)
    }

    /// Image runs of a drawing or VML picture.
    pub fn pictures(&mut self, node: &Node) -> Vec<Value> {
        let mut out = Vec::new();
        let mut blips = Vec::new();
        node.collect("a:blip", &mut blips);
        let extent = node.find("wp:extent");
        let alt = node
            .find("wp:docPr")
            .and_then(|p| p.attr("descr"))
            .filter(|d| !d.is_empty());
        if node.find("wp:anchor").is_some() || node.tag == "wp:anchor" {
            self.note("Floating pictures are shown inline.");
        }
        for blip in blips {
            let Some(src) = blip.attr("r:embed").and_then(|id| self.image(id)) else {
                continue;
            };
            let size = |k: &str| extent.and_then(|e| e.num(k)).map_or(0.0, points);
            let mut img = json!({"src": src, "w": size("cx"), "h": size("cy")});
            if let Some(alt) = alt {
                img["alt"] = alt.into();
            }
            out.push(json!({"t": "", "img": img}));
        }
        if let Some(data) = node.find("v:imagedata")
            && let Some(src) = data.attr("r:id").and_then(|id| self.image(id))
        {
            let style = node
                .find("v:shape")
                .and_then(|s| s.attr("style"))
                .unwrap_or_default();
            let size = |key: &str| {
                style
                    .split(';')
                    .filter_map(|p| p.split_once(':'))
                    .find(|(k, _)| k.trim() == key)
                    .and_then(|(_, v)| v.trim().trim_end_matches("pt").parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            out.push(
                json!({"t": "", "img": {"src": src, "w": size("width"), "h": size("height")}}),
            );
        }
        out
    }

    fn link(&self, node: &Node) -> Option<String> {
        if let Some(id) = node.attr("r:id") {
            return self
                .rels
                .iter()
                .find(|r| r.id == id && r.external)
                .map(|r| r.target.clone());
        }
        node.attr("w:anchor").map(|a| format!("#{a}"))
    }

    /// Runs and whether a page break falls before and after them.
    fn runs(&mut self, node: &Node, base: &RunProps) -> (Vec<Value>, bool, bool) {
        let para = Para::read(node, Dialect::Word);
        let mut out: Vec<Map<String, Value>> = Vec::new();
        let (mut before, mut after, mut seen) = (false, false, false);
        for atom in &para.atoms {
            let mut props = base.clone();
            if let Some(rpr) = atom.run.and_then(|r| r.child("w:rPr")) {
                self.doc.styles.character(&mut props, rpr, &self.doc.theme);
            }
            let link = atom.link.and_then(|l| self.link(l));
            let mut pieces = Vec::new();
            if atom.kind == Kind::Object {
                match atom.node.tag.as_str() {
                    "w:br" => {
                        if atom.node.attr("w:type") == Some("page") {
                            if seen { after = true } else { before = true }
                        } else {
                            self.note("Column breaks aren't shown.");
                        }
                    }
                    "w:footnoteReference" | "w:endnoteReference" => {
                        if let Some(n) = self.doc.note_number(atom.node) {
                            let mut run = props.run(&n.to_string());
                            run.insert("sup".into(), true.into());
                            pieces.push(run);
                        }
                    }
                    "m:oMath" | "m:oMathPara" => {
                        self.note("Equations are shown as plain text.");
                        pieces.push(props.run(&atom.node.content()));
                    }
                    _ => {
                        let images = self.pictures(atom.node);
                        let boxes = textbox_paragraphs(atom.node);
                        if !boxes.is_empty() {
                            self.note("Text boxes are shown inline.");
                            for paragraph in boxes {
                                let text = Para::read(paragraph, Dialect::Word).text;
                                pieces.push(props.run(&format!("\n{text}")));
                            }
                        } else if images.is_empty() {
                            self.note("Some shapes, charts or diagrams aren't drawn.");
                            pieces.push(props.run(&label_marker(atom.node)));
                        }
                        pieces.extend(images.into_iter().filter_map(|v| match v {
                            Value::Object(map) => Some(map),
                            _ => None,
                        }));
                    }
                }
            } else {
                seen = true;
                if !atom.range.is_empty() {
                    pieces.push(props.run(&para.text[atom.range.clone()]));
                }
            }
            // An object's run carries the marker `read` prints for it.
            if atom.kind == Kind::Object {
                let marker = self.doc.marker(atom.node);
                if let Some(run) = pieces.first_mut().filter(|_| !marker.is_empty()) {
                    run.insert("mark".into(), marker.into());
                }
            }
            for mut run in pieces {
                if let Some(link) = &link {
                    run.insert("link".into(), link.clone().into());
                }
                push_run(&mut out, run);
            }
        }
        (out.into_iter().map(Value::Object).collect(), before, after)
    }

    pub fn paragraph(&mut self, node: &Node, i: Option<usize>, out: &mut Vec<Value>) {
        let (props, base, heading) = self.doc.styles.paragraph(node, &self.doc.theme);
        let (runs, before, after) = self.runs(node, &base);
        let numbered = props
            .num
            .as_deref()
            .and_then(|n| self.numbering.next(n, props.level.unwrap_or(0)));
        let page_break = |i: Option<usize>| {
            let mut block = json!({"type": "break"});
            if let Some(i) = i {
                block["i"] = i.into();
            }
            block
        };
        let empty = runs.is_empty() && numbered.is_none();
        if props.break_before || before {
            out.push(page_break(i));
        }
        let mut block = Map::new();
        if let Some(i) = i {
            block.insert("i".into(), i.into());
        }
        let kind = if heading.is_some() {
            "h"
        } else if numbered.is_some() {
            "li"
        } else {
            "p"
        };
        block.insert("type".into(), kind.into());
        let mut indent = props.left;
        if let Some((marker, left)) = numbered {
            block.insert("marker".into(), marker.into());
            block.insert("level".into(), props.level.unwrap_or(0).into());
            indent = indent.or(left);
        }
        if let Some(level) = heading {
            block.insert("level".into(), level.into());
        }
        if let Some(align) = props.align.filter(|a| *a != "left") {
            block.insert("align".into(), align.into());
        }
        for (key, value) in [
            ("indent", indent),
            ("before", props.before),
            ("after", props.after),
        ] {
            if let Some(value) = value.filter(|v| *v != 0.0) {
                block.insert(key.into(), value.into());
            }
        }
        if let Some(fill) = props.fill {
            block.insert("fill".into(), fill.into());
        }
        block.insert("runs".into(), runs.into());
        let section_break = node
            .path(&["w:pPr", "w:sectPr"])
            .is_some_and(|s| s.child("w:type").and_then(|t| t.attr("w:val")) != Some("continuous"));
        // A paragraph that only holds a page break is the break itself.
        if !(before && empty) {
            out.push(Value::Object(block));
        }
        if after || section_break {
            out.push(page_break(i));
        }
    }

    pub fn block(&mut self, node: &Node, i: Option<usize>, out: &mut Vec<Value>) {
        if node.tag == "w:p" {
            return self.paragraph(node, i, out);
        }
        let widths: Vec<f64> = node
            .child("w:tblGrid")
            .map(|g| {
                g.all("w:gridCol")
                    .map(|c| twips(c, "w:w").unwrap_or(0.0))
                    .collect()
            })
            .unwrap_or_default();
        let grid = rows(node);
        let mut table = Vec::new();
        for (r, row) in grid.iter().enumerate() {
            let mut cells: Vec<Value> = Vec::new();
            for cell in row {
                if cell.merge == Some(false) {
                    continue;
                }
                let mut blocks = Vec::new();
                for block in cell_blocks(cell.node) {
                    self.block(block, None, &mut blocks);
                }
                let mut value = json!({"blocks": blocks});
                // `cell=row,column` counts grid columns, which spans, merges
                // and skipped columns move away from the place in the row.
                if cell.column != cells.len() {
                    value["col"] = (cell.column + 1).into();
                }
                if cell.span > 1 {
                    value["colspan"] = cell.span.into();
                }
                if cell.merge == Some(true) {
                    let below = grid[r + 1..]
                        .iter()
                        .take_while(|row| {
                            row.iter()
                                .any(|c| c.column == cell.column && c.merge == Some(false))
                        })
                        .count();
                    if below > 0 {
                        value["rowspan"] = (below + 1).into();
                    }
                }
                let fill = cell
                    .node
                    .path(&["w:tcPr", "w:shd"])
                    .and_then(|s| word_color(s, "w:fill", "themeFill", &self.doc.theme));
                if let Some(fill) = fill {
                    value["fill"] = fill.into();
                }
                cells.push(value);
            }
            table.push(Value::Array(cells));
        }
        if node
            .path(&["w:tblPr", "w:tblStyle"])
            .and_then(|s| s.attr("w:val"))
            .is_some_and(|s| !matches!(s, "TableGrid" | "TableNormal"))
        {
            self.note("Table style shading and borders are simplified.");
        }
        let mut block = json!({"type": "table", "widths": widths, "rows": table});
        if let Some(i) = i {
            block["i"] = i.into();
        }
        out.push(block);
    }
}

/// Joins a run to the previous one when only the text differs.
fn push_run(out: &mut Vec<Map<String, Value>>, run: Map<String, Value>) {
    if let Some(last) = out.last_mut()
        && !run.contains_key("img")
        && !last.contains_key("img")
        // Two objects stay two runs, even if they read alike.
        && !run.contains_key("mark")
        && last.len() == run.len()
        && run.iter().all(|(k, v)| k == "t" || last.get(k) == Some(v))
    {
        let joined = format!(
            "{}{}",
            last["t"].as_str().unwrap_or_default(),
            run["t"].as_str().unwrap_or_default()
        );
        last.insert("t".into(), joined.into());
        return;
    }
    out.push(run);
}
