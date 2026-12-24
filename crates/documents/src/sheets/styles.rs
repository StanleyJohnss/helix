//! Cell formats from styles.xml, with theme and tint colors resolved.
use super::{format, xml};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, rc::Rc};

const INDEXED: [u32; 64] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x000000,
    0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000, 0x008000,
    0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc,
    0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00, 0x00ffff,
    0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff,
    0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

#[derive(Clone)]
pub struct Xf {
    pub code: Rc<str>,
    /// Index into `Styles::looks`, absent for the plain look.
    pub look: Option<usize>,
    /// Shows something even when the cell is empty.
    pub painted: bool,
    pub date: bool,
    pub percent: bool,
}

pub struct Styles {
    pub xfs: Vec<Xf>,
    pub looks: Vec<Value>,
    /// What conditional formats add to a look.
    pub dxfs: Vec<Map<String, Value>>,
    pub theme: Vec<u32>,
}

impl Default for Styles {
    fn default() -> Self {
        Self {
            xfs: vec![plain("General")],
            looks: Vec::new(),
            dxfs: Vec::new(),
            theme: theme_colors(None),
        }
    }
}

fn plain(code: &str) -> Xf {
    Xf {
        code: code.into(),
        look: None,
        painted: false,
        date: format::is_date(code),
        percent: format::is_percent(code),
    }
}

impl Styles {
    pub fn xf(&self, index: u32) -> &Xf {
        // `default` and `parse` always leave one entry.
        self.xfs.get(index as usize).unwrap_or(&self.xfs[0])
    }
}

fn theme_colors(theme: Option<&xml::Node>) -> Vec<u32> {
    let mut colors = vec![
        0x000000, 0xffffff, 0x44546a, 0xe7e6e6, 0x4472c4, 0xed7d31, 0xa5a5a5, 0xffc000, 0x5b9bd5,
        0x70ad47, 0x0563c1, 0x954f72,
    ];
    if let Some(scheme) = theme.and_then(|t| t.path(&["themeElements", "clrScheme"])) {
        for (slot, entry) in scheme.children.iter().take(colors.len()).enumerate() {
            let value = entry.children.first().and_then(|c| {
                c.attr("lastClr")
                    .or_else(|| c.attr("val"))
                    .and_then(|v| u32::from_str_radix(v, 16).ok())
            });
            if let Some(value) = value {
                colors[slot] = value;
            }
        }
    }
    // Spreadsheet indices swap each dark/light pair of the theme.
    colors.swap(0, 1);
    colors.swap(2, 3);
    colors
}

fn tinted(rgb: u32, tint: f64) -> u32 {
    let [_, r, g, b] = rgb.to_be_bytes().map(|c| c as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (mut h, mut s, mut l) = (0.0, 0.0, (max + min) / 2.0);
    let d = max - min;
    if d > 0.0 {
        s = d / if l > 0.5 { 2.0 - max - min } else { max + min };
        h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        } / 6.0;
    }
    let tint = tint.clamp(-1.0, 1.0);
    l = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    };
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |mut t: f64| {
        t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u32
    };
    channel(h + 1.0 / 3.0) << 16 | channel(h) << 8 | channel(h - 1.0 / 3.0)
}

/// A color element, given its attributes.
pub fn color_of<'a>(attr: impl Fn(&str) -> Option<&'a str>, theme: &[u32]) -> Option<String> {
    let number = |name: &str| attr(name).and_then(|v| v.parse::<usize>().ok());
    let rgb = if let Some(rgb) = attr("rgb") {
        u32::from_str_radix(rgb, 16).ok()? & 0xff_ffff
    } else if let Some(i) = number("theme") {
        *theme.get(i)?
    } else {
        *INDEXED.get(number("indexed")?)?
    };
    let rgb = match attr("tint").and_then(|t| t.parse().ok()) {
        Some(tint) => tinted(rgb, tint),
        None => rgb,
    };
    Some(format!("#{rgb:06x}"))
}

fn color(node: Option<&xml::Node>, theme: &[u32]) -> Option<String> {
    let node = node?;
    color_of(|name| node.attr(name), theme)
}

/// A differential format: only what it changes.
fn difference(dxf: &xml::Node, theme: &[u32]) -> Map<String, Value> {
    let mut look = Map::new();
    if let Some(font) = dxf.child("font") {
        for key in ["b", "i", "u"] {
            if let Some(node) = font.child(key) {
                look.insert(key.into(), json!(flag(Some(node))));
            }
        }
        if let Some(c) = color(font.child("color"), theme) {
            look.insert("color".into(), json!(c));
        }
    }
    if let Some(fill) = dxf.path(&["fill", "patternFill"]) {
        // A solid differential fill is written in the background color.
        let c = color(fill.child("bgColor"), theme).or_else(|| color(fill.child("fgColor"), theme));
        if let Some(c) = c.filter(|_| fill.attr("patternType") != Some("none")) {
            look.insert("fill".into(), json!(c));
        }
    }
    look
}

fn flag(node: Option<&xml::Node>) -> bool {
    node.is_some_and(|n| !matches!(n.attr("val"), Some("0" | "false" | "none")))
}

pub fn parse(styles: &xml::Node, theme: Option<&xml::Node>) -> Styles {
    let theme = theme_colors(theme);
    let list = |name: &str| -> Vec<&xml::Node> {
        styles
            .child(name)
            .map(|n| n.children.iter().collect())
            .unwrap_or_default()
    };
    let formats: HashMap<u32, &str> = list("numFmts")
        .iter()
        .filter_map(|n| Some((n.attr("numFmtId")?.parse().ok()?, n.attr("formatCode")?)))
        .collect();
    let (fonts, fills, borders) = (list("fonts"), list("fills"), list("borders"));
    let mut out = Styles {
        xfs: Vec::new(),
        looks: Vec::new(),
        dxfs: list("dxfs")
            .into_iter()
            .take(10_000)
            .map(|d| difference(d, &theme))
            .collect(),
        theme: Vec::new(),
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    for xf in list("cellXfs").into_iter().take(65_536) {
        let id = |name: &str| {
            xf.attr(name)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let number = id("numFmtId") as u32;
        let code = formats
            .get(&number)
            .copied()
            .unwrap_or_else(|| format::builtin(number));
        let mut look = Map::new();
        if let Some(font) = fonts.get(id("fontId")) {
            for (name, key) in [("b", "b"), ("i", "i"), ("u", "u")] {
                if flag(font.child(name)) {
                    look.insert(key.into(), json!(true));
                }
            }
            if let Some(c) = color(font.child("color"), &theme)
                && c != "#000000"
            {
                look.insert("color".into(), json!(c));
            }
            let size = font
                .child("sz")
                .and_then(|s| s.attr("val"))
                .and_then(|v| v.parse::<f64>().ok());
            if let Some(size) = size
                && size != 11.0
            {
                look.insert("size".into(), json!(size));
            }
        }
        let mut painted = false;
        if let Some(fill) = fills.get(id("fillId")) {
            let solid = fill
                .child("patternFill")
                .filter(|p| !matches!(p.attr("patternType"), None | Some("none" | "gray125")))
                .and_then(|p| color(p.child("fgColor"), &theme));
            let gradient = fill
                .path(&["gradientFill", "stop"])
                .and_then(|s| color(s.child("color"), &theme));
            if let Some(c) = solid.or(gradient) {
                look.insert("fill".into(), json!(c));
                painted = true;
            }
        }
        if let Some(border) = borders.get(id("borderId"))
            && border.children.iter().any(|side| {
                side.name != "diagonal" && side.attr("style").is_some_and(|s| s != "none")
            })
        {
            look.insert("border".into(), json!(true));
            painted = true;
        }
        if let Some(a) = xf.child("alignment") {
            let align = match a.attr("horizontal") {
                Some("left") => Some("left"),
                Some("center" | "centerContinuous") => Some("center"),
                Some("right") => Some("right"),
                Some("justify" | "distributed") => Some("justify"),
                _ => None,
            };
            if let Some(align) = align {
                look.insert("align".into(), json!(align));
            }
            match a.attr("vertical") {
                Some("top") => {
                    look.insert("valign".into(), json!("top"));
                }
                Some("center") => {
                    look.insert("valign".into(), json!("center"));
                }
                _ => {}
            }
            if matches!(a.attr("wrapText"), Some("1" | "true")) {
                look.insert("wrap".into(), json!(true));
            }
        }
        let look = (!look.is_empty()).then(|| {
            let look = Value::Object(look);
            *seen.entry(look.to_string()).or_insert_with(|| {
                out.looks.push(look.clone());
                out.looks.len() - 1
            })
        });
        out.xfs.push(Xf {
            look,
            painted,
            ..plain(code)
        });
    }
    if out.xfs.is_empty() {
        out.xfs.push(plain("General"));
    }
    out.theme = theme;
    out
}
