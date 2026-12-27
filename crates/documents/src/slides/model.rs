//! The viewer model. Placeholders take position and text style from the
//! layout and the master.
use super::{
    Deck, Frame, Item, identity, joined, linked, notes_shape, numbered, own_frame, shapes, table,
    text_paragraphs, tree,
};
use crate::Opened;
use crate::package::{Node, Package, Rel, Xml, points, round};
use crate::word::model::{Theme, adjust, hex, number};
use crate::word::para::{Dialect, Kind, Para};
use anyhow::Result;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// A layout or master with its relationships.
struct Sheet {
    part: String,
    xml: Xml,
    rels: Vec<Rel>,
}

fn sheet(pkg: &Package, part: Option<String>) -> Result<Option<Sheet>> {
    let Some(part) = part.filter(|p| pkg.has(p)) else {
        return Ok(None);
    };
    Ok(Some(Sheet {
        xml: pkg.xml(&part)?,
        rels: pkg.rels(&part)?,
        part,
    }))
}

#[derive(Default)]
struct Colors {
    theme: Theme,
    map: BTreeMap<String, String>,
}

impl Colors {
    /// The color of the first color element inside `node`.
    fn color(&self, node: &Node, placeholder: Option<&str>) -> Option<String> {
        let c = node.kids.iter().find(|k| {
            matches!(
                k.tag.as_str(),
                "a:srgbClr" | "a:schemeClr" | "a:sysClr" | "a:prstClr"
            )
        })?;
        let mut color = match c.tag.as_str() {
            "a:srgbClr" => hex(c.attr("val")?)?,
            "a:sysClr" => hex(c.attr("lastClr")?)?,
            "a:prstClr" => match c.attr("val")? {
                "black" => "#000000",
                "white" => "#ffffff",
                "red" => "#ff0000",
                "green" => "#008000",
                "blue" => "#0000ff",
                "yellow" => "#ffff00",
                "gray" | "grey" => "#808080",
                _ => return None,
            }
            .to_owned(),
            _ => {
                let name = c.attr("val")?;
                if name == "phClr" {
                    placeholder?.to_owned()
                } else {
                    let name = self.map.get(name).map_or(name, String::as_str);
                    self.theme.colors.get(name)?.clone()
                }
            }
        };
        for change in &c.kids {
            let value = change.num("val").unwrap_or(100_000.0) / 100_000.0;
            color = match change.tag.as_str() {
                "a:lumMod" | "a:shade" => adjust(&color, value, 0.0),
                "a:lumOff" => adjust(&color, 1.0, value),
                "a:tint" => adjust(&color, 1.0, 1.0 - value),
                _ => color,
            };
        }
        Some(color)
    }

    /// `None` when the node says nothing about fill.
    fn fill(&self, node: &Node, placeholder: Option<&str>) -> Option<Option<String>> {
        node.kids.iter().find_map(|k| match k.tag.as_str() {
            "a:noFill" => Some(None),
            "a:solidFill" => Some(self.color(k, placeholder)),
            "a:gradFill" => Some(
                k.find("a:gs")
                    .and_then(|stop| self.color(stop, placeholder)),
            ),
            "a:pattFill" => Some(k.child("a:fgClr").and_then(|c| self.color(c, placeholder))),
            _ => None,
        })
    }
}

#[derive(Clone, Default)]
struct Style {
    b: bool,
    i: bool,
    u: bool,
    s: bool,
    size: Option<f64>,
    color: Option<String>,
    font: Option<String>,
    baseline: f64,
    align: Option<&'static str>,
    /// `Some(None)` is an explicit "no bullet".
    bullet: Option<Option<Bullet>>,
}

#[derive(Clone)]
enum Bullet {
    Char(String),
    Number(String, i64),
}

impl Style {
    fn run(&mut self, rpr: &Node, colors: &Colors) {
        let flag = |v: &str| matches!(v, "1" | "true");
        if let Some(v) = rpr.attr("b") {
            self.b = flag(v);
        }
        if let Some(v) = rpr.attr("i") {
            self.i = flag(v);
        }
        if let Some(v) = rpr.attr("u") {
            self.u = v != "none";
        }
        if let Some(v) = rpr.attr("strike") {
            self.s = v != "noStrike";
        }
        if let Some(v) = rpr.num("sz") {
            self.size = Some(v / 100.0);
        }
        if let Some(v) = rpr.num("baseline") {
            self.baseline = v;
        }
        if let Some(fill) = rpr.child("a:solidFill") {
            self.color = colors.color(fill, None).or(self.color.take());
        }
        if let Some(face) = rpr.child("a:latin").and_then(|l| l.attr("typeface")) {
            let theme = &colors.theme;
            self.font = match face {
                "+mj-lt" => theme.major.clone(),
                "+mn-lt" => theme.minor.clone(),
                face => Some(face.to_owned()),
            };
        }
    }

    fn paragraph(&mut self, ppr: &Node, colors: &Colors) {
        self.align = match ppr.attr("algn") {
            Some("ctr") => Some("center"),
            Some("r") => Some("right"),
            Some("just" | "dist") => Some("justify"),
            Some("l") => None,
            _ => self.align,
        };
        for kid in &ppr.kids {
            match kid.tag.as_str() {
                "a:buNone" => self.bullet = Some(None),
                "a:buChar" => {
                    let c = kid.attr("char").and_then(|c| c.chars().next());
                    let c = c.and_then(|c| crate::word::para::symbol(c as u32));
                    self.bullet = Some(Some(Bullet::Char(c.unwrap_or('•').to_string())));
                }
                "a:buAutoNum" => {
                    let start = kid.num("startAt").unwrap_or(1.0) as i64;
                    let kind = kid.attr("type").unwrap_or("arabicPeriod").to_owned();
                    self.bullet = Some(Some(Bullet::Number(kind, start)));
                }
                "a:defRPr" => self.run(kid, colors),
                _ => {}
            }
        }
    }

    fn json(&self, text: &str) -> Map<String, Value> {
        let mut run = Map::new();
        run.insert("t".into(), text.into());
        for (key, on) in [
            ("b", self.b),
            ("i", self.i),
            ("u", self.u),
            ("s", self.s),
            ("sup", self.baseline > 0.0),
            ("sub", self.baseline < 0.0),
        ] {
            if on {
                run.insert(key.into(), true.into());
            }
        }
        if let Some(font) = &self.font {
            let lower = font.to_ascii_lowercase();
            if ["courier", "consolas", "menlo", "monaco", "mono"]
                .iter()
                .any(|m| lower.contains(m))
            {
                run.insert("code".into(), true.into());
            }
            run.insert("font".into(), font.clone().into());
        }
        if let Some(color) = &self.color {
            run.insert("color".into(), color.clone().into());
        }
        if let Some(size) = self.size {
            run.insert("size".into(), size.into());
        }
        run
    }
}

/// The placeholder of a layout or master that `ph` inherits from.
fn inherited<'a>(sheet: Option<&'a Sheet>, ph: &Node, master: bool) -> Option<&'a Node> {
    let items = shapes(tree(&sheet?.xml).ok()?);
    let family = |kind: Option<&str>| match kind {
        Some("title" | "ctrTitle") => "title",
        None | Some("body" | "obj" | "subTitle") => "body",
        Some("dt") => "dt",
        Some("ftr") => "ftr",
        Some("sldNum") => "sldNum",
        Some(_) => "other",
    };
    let phs = || {
        items
            .iter()
            .filter_map(|i| Some((i.node, identity(i.node).2?)))
    };
    let index = ph.attr("idx");
    phs()
        .find(|(_, p)| !master && index.is_some() && p.attr("idx") == index)
        .or_else(|| phs().find(|(_, p)| family(p.attr("type")) == family(ph.attr("type"))))
        .map(|(node, _)| node)
}

struct Page<'a, 'd> {
    deck: &'d Deck<'a>,
    colors: Colors,
    layout: Option<Sheet>,
    master: Option<Sheet>,
    number: usize,
}

struct Output {
    media: BTreeMap<String, Vec<u8>>,
    names: BTreeMap<String, String>,
    approximate: BTreeSet<String>,
}

impl Output {
    fn image(&mut self, pkg: &Package, rels: &[Rel], id: &str) -> Option<String> {
        let rel = rels.iter().find(|r| r.id == id && !r.external)?;
        if let Some(name) = self.names.get(&rel.target) {
            return Some(name.clone());
        }
        let bytes = pkg.read(&rel.target).ok()?;
        let base = rel.target.rsplit('/').next()?.to_owned();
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
            self.approximate
                .insert("Some images use a format that may not display.".into());
        }
        self.media.insert(name.clone(), bytes);
        self.names.insert(rel.target.clone(), name.clone());
        Some(name)
    }
}

impl Page<'_, '_> {
    /// Paragraphs of a text body with the styles of `chain`, least specific
    /// first, and `bodies` whose list styles apply after them.
    fn paragraphs(
        &self,
        paragraphs: &[&Node],
        styles: &[&Node],
        rels: &[Rel],
        font_color: Option<&str>,
    ) -> Vec<Value> {
        let mut counters = [0i64; 9];
        let mut out = Vec::new();
        for node in paragraphs {
            let ppr = node.child("a:pPr");
            let level = ppr
                .and_then(|p| p.num("lvl"))
                .unwrap_or(0.0)
                .clamp(0.0, 8.0) as usize;
            let mut base = Style {
                font: self.colors.theme.minor.clone(),
                color: font_color.map(str::to_owned).or_else(|| {
                    let name = self.colors.map.get("tx1").map_or("dk1", String::as_str);
                    self.colors.theme.colors.get(name).cloned()
                }),
                size: Some(18.0),
                ..Style::default()
            };
            for style in styles {
                for tag in ["a:defPPr".to_owned(), format!("a:lvl{}pPr", level + 1)] {
                    if let Some(ppr) = style.child(&tag) {
                        base.paragraph(ppr, &self.colors);
                    }
                }
            }
            if let Some(color) = font_color {
                base.color = Some(color.to_owned());
            }
            if let Some(ppr) = ppr {
                base.paragraph(ppr, &self.colors);
            }
            let para = Para::read(node, Dialect::Drawing);
            let mut runs: Vec<Value> = Vec::new();
            for atom in &para.atoms {
                if atom.kind == Kind::Object {
                    continue;
                }
                let mut style = base.clone();
                let mut link = None;
                if let Some(rpr) = atom.run.and_then(|r| r.child("a:rPr")) {
                    style.run(rpr, &self.colors);
                    if let Some(click) = rpr.child("a:hlinkClick") {
                        link = click
                            .attr("r:id")
                            .and_then(|id| rels.iter().find(|r| r.id == id && r.external))
                            .map(|r| r.target.clone());
                        style.u = true;
                        style.color = self.colors.theme.colors.get("hlink").cloned();
                    }
                }
                let field = atom.run.filter(|r| r.attr("type") == Some("slidenum"));
                let text = match field {
                    Some(_) => self.number.to_string(),
                    None => para.text[atom.range.clone()].to_owned(),
                };
                if text.is_empty() {
                    continue;
                }
                let mut run = style.json(&text);
                if let Some(link) = link {
                    run.insert("link".into(), link.into());
                }
                runs.push(Value::Object(run));
            }
            let mut value = json!({"runs": runs});
            if level > 0 {
                value["level"] = level.into();
            }
            if let Some(align) = base.align {
                value["align"] = align.into();
            }
            for deeper in counters.iter_mut().skip(level + 1) {
                *deeper = 0;
            }
            match base.bullet.flatten() {
                Some(_) if para.text.is_empty() => {}
                Some(Bullet::Char(c)) => value["marker"] = c.into(),
                Some(Bullet::Number(kind, start)) => {
                    counters[level] = if counters[level] == 0 {
                        start
                    } else {
                        counters[level].saturating_add(1)
                    };
                    let format = [
                        ("alphaLc", "lowerLetter"),
                        ("alphaUc", "upperLetter"),
                        ("romanLc", "lowerRoman"),
                        ("romanUc", "upperRoman"),
                    ]
                    .iter()
                    .find(|(prefix, _)| kind.starts_with(prefix))
                    .map_or("decimal", |f| f.1);
                    let n = number(counters[level], format);
                    value["marker"] = if kind.ends_with("ParenR") {
                        format!("{n})").into()
                    } else {
                        format!("{n}.").into()
                    };
                }
                None => counters[level] = 0,
            }
            out.push(value);
        }
        out
    }

    fn text_styles<'s>(&'s self, ph: Option<&Node>) -> Vec<&'s Node> {
        let mut out = Vec::new();
        let kind = ph.map(|p| p.attr("type"));
        if ph.is_none() {
            out.extend(self.deck.xml.root.child("p:defaultTextStyle"));
        }
        let tag = match kind {
            Some(Some("title" | "ctrTitle")) => "p:titleStyle",
            Some(None | Some("body" | "obj" | "subTitle")) => "p:bodyStyle",
            _ => "p:otherStyle",
        };
        if ph.is_some() {
            out.extend(
                self.master
                    .as_ref()
                    .and_then(|m| m.xml.root.path(&["p:txStyles", tag])),
            );
        }
        out
    }

    /// Adds one shape, or nothing for empty placeholders.
    fn shape(
        &self,
        item: &Item,
        rels: &[Rel],
        part: &str,
        decoration: bool,
        out: &mut Output,
    ) -> Option<Value> {
        let node = item.node;
        let (id, name, ph) = identity(node);
        let c_nv = node.find("p:cNvPr");
        if c_nv.and_then(|c| c.attr("hidden")) == Some("1") {
            return None;
        }
        let from_layout = ph.and_then(|p| inherited(self.layout.as_ref(), p, false));
        let layout_ph = from_layout.and_then(|n| identity(n).2);
        let from_master =
            ph.and_then(|p| inherited(self.master.as_ref(), layout_ph.unwrap_or(p), true));
        let parents = [from_master, from_layout, Some(node)];
        let frame = parents
            .iter()
            .rev()
            .find_map(|n| n.and_then(own_frame))
            .map(|f| item.place(f))
            .unwrap_or(Frame {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                rot: 0.0,
            });
        let mut shape = json!({
            "id": id, "name": name, "type": "other",
            "x": points(frame.x), "y": points(frame.y), "w": points(frame.w), "h": points(frame.h),
        });
        if frame.rot != 0.0 {
            shape["rot"] = round(frame.rot).into();
        }
        if decoration {
            shape["inherited"] = true.into();
        }

        // Geometry, fill and line: own properties, then parents, then the style.
        let style = node.child("p:style");
        let reference = |tag: &str| {
            style
                .and_then(|s| s.child(tag))
                .filter(|r| r.num("idx") != Some(0.0))
                .and_then(|r| self.colors.color(r, None))
        };
        let properties = || {
            parents
                .iter()
                .rev()
                .filter_map(|n| n.and_then(|n| n.child("p:spPr")))
        };
        if let Some(geom) = properties().find_map(|p| p.child("a:prstGeom")?.attr("prst")) {
            shape["geom"] = geom.into();
        } else if properties().any(|p| p.child("a:custGeom").is_some()) {
            out.approximate
                .insert("Custom shapes are drawn as rectangles.".into());
        }
        let fill = properties()
            .find_map(|p| self.colors.fill(p, None))
            .unwrap_or_else(|| reference("a:fillRef"));
        if let Some(fill) = fill {
            shape["fill"] = fill.into();
        }
        match properties().find_map(|p| p.child("a:ln")) {
            Some(ln) => {
                let color = self
                    .colors
                    .fill(ln, None)
                    .unwrap_or_else(|| reference("a:lnRef"));
                if let Some(color) = color {
                    let width = ln.num("w").map_or(0.75, points);
                    shape["line"] = json!({"color": color, "w": width});
                }
            }
            None => {
                if let Some(color) = reference("a:lnRef") {
                    shape["line"] = json!({"color": color, "w": 0.75});
                }
            }
        }
        if properties().any(|p| p.child("a:effectLst").is_some_and(|e| !e.kids.is_empty())) {
            out.approximate
                .insert("Shadows and effects aren't drawn.".into());
        }

        if let Some(blip) = node
            .path(&["p:blipFill"])
            .or_else(|| node.path(&["p:spPr", "a:blipFill"]))
        {
            let embed = blip.child("a:blip").and_then(|b| b.attr("r:embed"));
            if let Some(src) = embed.and_then(|id| out.image(&self.deck.pkg, rels, id)) {
                shape["type"] = "image".into();
                shape["src"] = src.into();
                if let Some(rect) = blip.child("a:srcRect") {
                    let side = |k: &str| rect.num(k).unwrap_or(0.0) / 100_000.0;
                    let crop = ["l", "t", "r", "b"].map(side);
                    if crop.iter().any(|c| *c != 0.0) {
                        shape["crop"] =
                            json!({"l": crop[0], "t": crop[1], "r": crop[2], "b": crop[3]});
                    }
                }
                return Some(shape);
            }
            if node.tag == "p:pic" {
                out.approximate.insert("Some media can't be shown.".into());
            }
        }
        if let Some(table) = table(node) {
            shape["type"] = "table".into();
            let widths: Vec<f64> = table
                .child("a:tblGrid")
                .map(|g| {
                    g.all("a:gridCol")
                        .map(|c| points(c.num("w").unwrap_or(0.0)))
                        .collect()
                })
                .unwrap_or_default();
            shape["widths"] = widths.into();
            let styles = self.text_styles(None);
            let rows: Vec<Value> = table
                .all("a:tr")
                .map(|row| {
                    row.all("a:tc")
                        .filter(|c| c.attr("hMerge") != Some("1") && c.attr("vMerge") != Some("1"))
                        .map(|cell| {
                            let paragraphs: Vec<&Node> = cell
                                .child("a:txBody")
                                .map(|b| b.all("a:p").collect())
                                .unwrap_or_default();
                            let blocks: Vec<Value> = self
                                .paragraphs(&paragraphs, &styles, rels, None)
                                .into_iter()
                                .map(|mut p| {
                                    p["type"] = "p".into();
                                    p
                                })
                                .collect();
                            let mut value = json!({"blocks": blocks});
                            for (from, to) in [("gridSpan", "colspan"), ("rowSpan", "rowspan")] {
                                if let Some(n) = cell.num(from).filter(|n| *n > 1.0) {
                                    value[to] = (n as usize).into();
                                }
                            }
                            let fill = cell.child("a:tcPr").and_then(|p| self.colors.fill(p, None));
                            if let Some(Some(fill)) = fill {
                                value["fill"] = fill.into();
                            }
                            value
                        })
                        .collect()
                })
                .collect();
            shape["rows"] = rows.into();
            if table.path(&["a:tblPr", "a:tableStyleId"]).is_some() {
                out.approximate
                    .insert("Table styles are simplified.".into());
            }
            return Some(shape);
        }
        if node.find("c:chart").is_some() {
            shape["type"] = "chart".into();
            match chart(self.deck, part, node) {
                Some(chart) => {
                    shape["chart"] = chart;
                    out.approximate
                        .insert("Charts are redrawn from their data.".into());
                }
                None => {
                    out.approximate.insert("Some charts can't be drawn.".into());
                }
            }
            return Some(shape);
        }
        if node.tag == "p:graphicFrame" {
            out.approximate
                .insert("Diagrams and embedded objects aren't drawn.".into());
            return Some(shape);
        }

        fn body(n: Option<&Node>) -> Option<&Node> {
            n.and_then(|n| n.child("p:txBody"))
        }
        let paragraphs = text_paragraphs(node);
        let has_text = !joined(&paragraphs).is_empty();
        if ph.is_some() && !has_text {
            return None;
        }
        if has_text || node.child("p:txBody").is_some() {
            let mut styles = self.text_styles(ph);
            styles.extend(
                parents
                    .iter()
                    .filter_map(|n| body(*n).and_then(|b| b.child("a:lstStyle"))),
            );
            let font = style
                .and_then(|s| s.child("a:fontRef"))
                .and_then(|r| self.colors.color(r, None));
            shape["type"] = "text".into();
            shape["paragraphs"] = self
                .paragraphs(&paragraphs, &styles, rels, font.as_deref())
                .into();
            let anchor = parents
                .iter()
                .rev()
                .find_map(|n| body(*n)?.child("a:bodyPr")?.attr("anchor"));
            shape["valign"] = match anchor {
                Some("ctr") => "ctr",
                Some("b") => "b",
                _ => "t",
            }
            .into();
        }
        Some(shape)
    }
}

fn cached(node: Option<&Node>) -> Vec<(usize, String)> {
    let Some(node) = node else {
        return Vec::new();
    };
    let mut points = Vec::new();
    node.collect("c:pt", &mut points);
    points
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let index = p.attr("idx").and_then(|v| v.parse().ok()).unwrap_or(i);
            (index, p.child("c:v").map(Node::content).unwrap_or_default())
        })
        .filter(|(i, _)| *i < 10_000)
        .collect()
}

/// The `chart` model from the values cached in the chart part.
fn chart(deck: &Deck, slide: &str, shape: &Node) -> Option<Value> {
    let id = shape.find("c:chart")?.attr("r:id")?;
    let rels = deck.pkg.rels(slide).ok()?;
    let part = &rels.iter().find(|r| r.id == id && !r.external)?.target;
    let xml = deck.pkg.xml(part).ok()?;
    let space = xml.root.child("c:chart")?;
    let plot = space.child("c:plotArea")?;
    let (node, kind) = plot.kids.iter().find_map(|k| {
        let kind = match k.tag.as_str() {
            "c:barChart" | "c:bar3DChart" => {
                if k.child("c:barDir").and_then(|d| d.attr("val")) == Some("bar") {
                    "bar"
                } else {
                    "column"
                }
            }
            "c:lineChart" | "c:line3DChart" | "c:radarChart" | "c:stockChart" => "line",
            "c:areaChart" | "c:area3DChart" => "area",
            "c:pieChart" | "c:pie3DChart" | "c:doughnutChart" | "c:ofPieChart" => "pie",
            "c:scatterChart" | "c:bubbleChart" => "scatter",
            _ => return None,
        };
        Some((k, kind))
    })?;
    let mut labels: Vec<String> = Vec::new();
    let mut series = Vec::new();
    for ser in node.all("c:ser") {
        let name = ser
            .child("c:tx")
            .map(|t| t.find("c:v").map(Node::content).unwrap_or_default())
            .unwrap_or_default();
        let categories = cached(ser.child("c:cat").or_else(|| ser.child("c:xVal")));
        let values = cached(ser.child("c:val").or_else(|| ser.child("c:yVal")));
        let len = categories
            .iter()
            .chain(&values)
            .map(|p| p.0 + 1)
            .max()
            .unwrap_or(0);
        if labels.len() < len {
            labels.resize(len, String::new());
        }
        for (i, label) in categories {
            labels[i] = label;
        }
        let mut out = vec![Value::Null; len];
        for (i, value) in values {
            if let Ok(value) = value.parse::<f64>() {
                out[i] = json!(value);
            }
        }
        series.push(json!({"name": name, "values": out}));
    }
    let mut chart = json!({"type": kind, "labels": labels, "series": series});
    if let Some(title) = space.child("c:title") {
        let mut texts = Vec::new();
        title.collect("a:t", &mut texts);
        let title: String = texts.iter().map(|t| t.content()).collect();
        if !title.is_empty() {
            chart["title"] = title.into();
        }
    }
    Some(chart)
}

pub fn chart_text(deck: &Deck, slide: &str, shape: &Node) -> Option<String> {
    let chart = chart(deck, slide, shape)?;
    let mut out = format!(
        "{} chart {}",
        chart["type"].as_str()?,
        chart["title"].as_str().unwrap_or_default()
    );
    let labels = chart["labels"].as_array()?;
    for series in chart["series"].as_array()? {
        let pairs: Vec<String> = labels
            .iter()
            .zip(series["values"].as_array()?)
            .map(|(l, v)| format!("{}={v}", l.as_str().unwrap_or_default()))
            .collect();
        out.push_str(&format!(
            "\n{}: {}",
            series["name"].as_str().unwrap_or_default(),
            pairs.join(", ")
        ));
    }
    Some(out)
}

pub fn open(deck: &Deck) -> Result<Opened> {
    let size = deck.xml.root.child("p:sldSz");
    let dimension =
        |key: &str, default: f64| points(size.and_then(|s| s.num(key)).unwrap_or(default));
    let mut out = Output {
        media: BTreeMap::new(),
        names: BTreeMap::new(),
        approximate: BTreeSet::new(),
    };
    let mut slides = Vec::new();
    let mut page = Page {
        deck,
        colors: Colors::default(),
        layout: None,
        master: None,
        number: 0,
    };
    for (i, slide) in deck.slides.iter().enumerate() {
        let xml = deck.pkg.xml(&slide.part)?;
        let rels = deck.pkg.rels(&slide.part)?;
        // A layout has a fixed master and theme in this package. Keep only
        // the current layout, even for a deck with many distinct designs.
        let layout = linked(&rels, "slideLayout");
        if page.layout.as_ref().map(|l| &l.part) != layout.as_ref() {
            page.layout = sheet(&deck.pkg, layout)?;
            let master = page
                .layout
                .as_ref()
                .and_then(|l| linked(&l.rels, "slideMaster"));
            page.master = sheet(&deck.pkg, master)?;
            let theme = page.master.as_ref().and_then(|m| linked(&m.rels, "theme"));
            page.colors.theme = Theme::read(&deck.pkg, theme.as_deref());
        }
        page.number = i + 1;
        page.colors.map = xml
            .root
            .path(&["p:clrMapOvr", "a:overrideClrMapping"])
            .or_else(|| page.master.as_ref()?.xml.root.child("p:clrMap"))
            .map(|m| m.attrs.iter().cloned().collect())
            .unwrap_or_default();

        let mut value = json!({"n": i + 1});
        if matches!(xml.root.attr("show"), Some("0" | "false")) {
            value["hidden"] = true.into();
        }
        // Background: the slide, then its layout and master.
        let sheets = [
            Some((&xml, &rels)),
            page.layout.as_ref().map(|s| (&s.xml, &s.rels)),
            page.master.as_ref().map(|s| (&s.xml, &s.rels)),
        ];
        let background = sheets
            .iter()
            .flatten()
            .find_map(|(x, rels)| Some((x.root.path(&["p:cSld", "p:bg"])?, *rels)));
        if let Some((bg, rels)) = background {
            if let Some(properties) = bg.child("p:bgPr") {
                if let Some(Some(fill)) = page.colors.fill(properties, None) {
                    value["fill"] = fill.into();
                }
                let blip = properties.path(&["a:blipFill", "a:blip"]);
                if let Some(src) = blip
                    .and_then(|b| b.attr("r:embed"))
                    .and_then(|id| out.image(&deck.pkg, rels, id))
                {
                    value["src"] = src.into();
                }
            } else if let Some(fill) = bg.child("p:bgRef").and_then(|r| page.colors.color(r, None))
            {
                value["fill"] = fill.into();
            }
        }

        let mut shapes_out = Vec::new();
        let shown = |x: &Xml| !matches!(x.root.attr("showMasterSp"), Some("0" | "false"));
        let mut decorations = Vec::new();
        if shown(&xml) {
            if page.layout.as_ref().is_none_or(|l| shown(&l.xml)) {
                decorations.extend(page.master.as_ref());
            }
            decorations.extend(page.layout.as_ref());
        }
        for sheet in decorations {
            for item in shapes(tree(&sheet.xml)?) {
                if identity(item.node).2.is_none() {
                    shapes_out.extend(page.shape(&item, &sheet.rels, &sheet.part, true, &mut out));
                }
            }
        }
        for (id, item) in numbered(tree(&xml)?) {
            if let Some(mut shape) = page.shape(&item, &rels, &slide.part, false, &mut out) {
                shape["id"] = id.into();
                shapes_out.push(shape);
            }
        }
        let title = shapes(tree(&xml)?)
            .iter()
            .find(|i| {
                matches!(
                    identity(i.node).2.and_then(|p| p.attr("type")),
                    Some("title" | "ctrTitle")
                )
            })
            .map(|i| joined(&text_paragraphs(i.node)).replace('\n', " "));
        if let Some(title) = title.filter(|t| !t.is_empty()) {
            value["title"] = title.into();
        }
        if let Some((_, notes)) = deck.notes(&slide.part)?
            && let Some(shape) = notes_shape(&notes)
        {
            let text = joined(&text_paragraphs(shape));
            if !text.is_empty() {
                value["notes"] = text.into();
            }
        }
        value["shapes"] = shapes_out.into();
        slides.push(value);
    }
    let mut model = json!({
        "kind": "pptx",
        "w": dimension("cx", 9_144_000.0),
        "h": dimension("cy", 6_858_000.0),
        "slides": slides,
    });
    if !out.approximate.is_empty() {
        model["approximate"] = out.approximate.iter().cloned().collect();
    }
    Ok(Opened {
        model,
        media: out.media,
    })
}
