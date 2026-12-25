//! Markdown to WordprocessingML, for new files and inserted paragraphs. It
//! uses the styles and lists a document already has and adds what's missing.
use super::markdown::{Block, Span};
use super::model::Numbering;
use super::{Doc, related};
use crate::package::{
    DECLARATION, EMU, Node, Package, REL_BASE, escape, image_size, pack, relationships, splice,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"";
const WORD_TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.";

type Images<'a> = dyn Fn(&str) -> Result<Vec<u8>> + 'a;

struct StyleDef {
    key: &'static str,
    names: &'static [&'static str],
    kind: &'static str,
    id: &'static str,
    body: &'static str,
}

const STYLES: &[StyleDef] = &[
    StyleDef {
        key: "h1",
        names: &["heading 1"],
        kind: "paragraph",
        id: "Heading1",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="360" w:after="160"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:color w:val="1F3864"/><w:sz w:val="36"/></w:rPr>"#,
    },
    StyleDef {
        key: "h2",
        names: &["heading 2"],
        kind: "paragraph",
        id: "Heading2",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="280" w:after="120"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:color w:val="1F3864"/><w:sz w:val="28"/></w:rPr>"#,
    },
    StyleDef {
        key: "h3",
        names: &["heading 3"],
        kind: "paragraph",
        id: "Heading3",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="80"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:color w:val="2F5496"/><w:sz w:val="24"/></w:rPr>"#,
    },
    StyleDef {
        key: "h4",
        names: &["heading 4"],
        kind: "paragraph",
        id: "Heading4",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="200" w:after="80"/><w:outlineLvl w:val="3"/></w:pPr><w:rPr><w:b/><w:i/><w:color w:val="2F5496"/></w:rPr>"#,
    },
    StyleDef {
        key: "h5",
        names: &["heading 5"],
        kind: "paragraph",
        id: "Heading5",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="160" w:after="60"/><w:outlineLvl w:val="4"/></w:pPr><w:rPr><w:color w:val="2F5496"/></w:rPr>"#,
    },
    StyleDef {
        key: "h6",
        names: &["heading 6"],
        kind: "paragraph",
        id: "Heading6",
        body: r#"<w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="160" w:after="60"/><w:outlineLvl w:val="5"/></w:pPr><w:rPr><w:i/><w:color w:val="2F5496"/></w:rPr>"#,
    },
    StyleDef {
        key: "quote",
        names: &["quote", "intense quote", "block text"],
        kind: "paragraph",
        id: "Quote",
        body: r#"<w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="10" w:color="BFBFBF"/></w:pBdr><w:ind w:left="480"/></w:pPr><w:rPr><w:i/><w:color w:val="595959"/></w:rPr>"#,
    },
    StyleDef {
        key: "code",
        names: &["code", "html preformatted", "source code"],
        kind: "paragraph",
        id: "Code",
        body: r#"<w:qFormat/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="240" w:right="240"/></w:pPr><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:sz w:val="19"/></w:rPr>"#,
    },
    StyleDef {
        key: "list",
        names: &["list paragraph"],
        kind: "paragraph",
        id: "ListParagraph",
        body: r#"<w:qFormat/><w:pPr><w:spacing w:after="60"/><w:ind w:left="720"/></w:pPr>"#,
    },
    StyleDef {
        key: "table",
        names: &["table grid"],
        kind: "table",
        id: "TableGrid",
        body: r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:left w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:right w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/></w:tblBorders><w:tblCellMar><w:top w:w="60" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="60" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>"#,
    },
    StyleDef {
        key: "link",
        names: &["hyperlink"],
        kind: "character",
        id: "Hyperlink",
        body: r#"<w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr>"#,
    },
    StyleDef {
        key: "inline",
        names: &["code char", "html code", "verbatim char"],
        kind: "character",
        id: "CodeChar",
        body: r#"<w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/><w:sz w:val="20"/></w:rPr>"#,
    },
];

fn style_xml(def: &StyleDef, id: &str) -> String {
    format!(
        "<w:style w:type=\"{}\" w:styleId=\"{id}\"><w:name w:val=\"{}\"/>{}</w:style>",
        def.kind, def.names[0], def.body
    )
}

fn abstract_num(id: usize, ordered: bool) -> String {
    let mut levels = String::new();
    for level in 0..9 {
        let (format, text) = if ordered {
            let format = ["decimal", "lowerLetter", "lowerRoman"][level % 3];
            (format, format!("%{}.", level + 1))
        } else {
            ("bullet", ["•", "◦", "▪"][level % 3].to_owned())
        };
        levels.push_str(&format!(
            "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
            720 * (level + 1)
        ));
    }
    format!(
        "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{levels}</w:abstractNum>"
    )
}

pub struct Writer<'a> {
    /// Existing style IDs by the key of `STYLES`.
    known: BTreeMap<&'static str, String>,
    style_ids: BTreeSet<String>,
    new_styles: Vec<String>,
    rel_ids: BTreeSet<String>,
    rels: Vec<(String, &'static str, String, bool)>,
    media: Vec<(String, Vec<u8>, &'static str)>,
    media_names: BTreeSet<String>,
    next_abstract: usize,
    next_num: usize,
    bullets: Option<usize>,
    numbers: Option<usize>,
    bullet_num: Option<usize>,
    abstracts: Vec<String>,
    nums: Vec<String>,
    drawing_id: usize,
    /// Twips between the margins.
    width: f64,
    images: Option<&'a Images<'a>>,
    /// Goes on elements with `r:id` if the root doesn't declare `r`.
    declare: &'static str,
}

impl<'a> Writer<'a> {
    pub fn new(doc: &Doc) -> Result<Self> {
        let mut known = BTreeMap::new();
        for def in STYLES {
            let found = def.names.iter().find_map(|name| {
                doc.styles
                    .map
                    .iter()
                    .find(|(_, s)| s.name == *name && s.kind == def.kind)
                    .map(|(id, _)| id.clone())
            });
            if let Some(id) = found {
                known.insert(def.key, id);
            }
        }
        let (mut next_abstract, mut next_num) = (0, 1);
        if let Some(part) = related(&doc.pkg, &doc.part, "numbering")? {
            let xml = doc.pkg.xml(&part)?;
            let max = |tag: &str, key: &str| {
                xml.root
                    .all(tag)
                    .filter_map(|n| n.attr(key)?.parse::<u32>().ok())
                    // Word stores these as signed 32-bit numbers.
                    .filter(|n| *n < i32::MAX as u32 / 2)
                    .max()
            };
            next_abstract = max("w:abstractNum", "w:abstractNumId").map_or(0, |n| n as usize + 1);
            next_num = max("w:num", "w:numId").map_or(1, |n| n as usize + 1);
        }
        let section = doc.body()?.child("w:sectPr");
        let value =
            |tag: &str, key: &str| section.and_then(|s| s.child(tag)).and_then(|n| n.num(key));
        let width = value("w:pgSz", "w:w").unwrap_or(12240.0)
            - value("w:pgMar", "w:left").unwrap_or(1440.0)
            - value("w:pgMar", "w:right").unwrap_or(1440.0);
        let mut drawings = Vec::new();
        doc.xml.root.collect("wp:docPr", &mut drawings);
        Ok(Writer {
            known,
            style_ids: doc.styles.map.keys().cloned().collect(),
            new_styles: Vec::new(),
            rel_ids: doc.pkg.rels(&doc.part)?.into_iter().map(|r| r.id).collect(),
            rels: Vec::new(),
            media: Vec::new(),
            media_names: doc.pkg.names().map(str::to_owned).collect(),
            next_abstract,
            next_num,
            bullets: None,
            numbers: None,
            bullet_num: None,
            abstracts: Vec::new(),
            nums: Vec::new(),
            drawing_id: drawings
                .iter()
                .filter_map(|d| d.attr("id")?.parse::<usize>().ok())
                .max()
                .unwrap_or(0)
                .min(1_000_000),
            width: width.clamp(1440.0, 30000.0),
            images: None,
            declare: if doc.xml.root.attrs.iter().any(|(name, uri)| {
                name.starts_with("xmlns:") && uri.ends_with("officeDocument/2006/relationships")
                    || name.starts_with("xmlns:") && uri.ends_with("officeDocument/relationships")
            }) {
                ""
            } else {
                " xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\""
            },
        })
    }

    fn style(&mut self, key: &str) -> String {
        if let Some(id) = self.known.get(key) {
            return id.clone();
        }
        let Some(def) = STYLES.iter().find(|d| d.key == key) else {
            return String::new();
        };
        let mut id = def.id.to_owned();
        while self.style_ids.contains(&id) {
            id.push('1');
        }
        self.style_ids.insert(id.clone());
        self.new_styles.push(style_xml(def, &id));
        self.known.insert(def.key, id.clone());
        id
    }

    fn relate(&mut self, kind: &'static str, target: &str, external: bool) -> String {
        let mut n = self.rel_ids.len() + 1;
        while self.rel_ids.contains(&format!("rId{n}")) {
            n += 1;
        }
        let id = format!("rId{n}");
        self.rel_ids.insert(id.clone());
        self.rels
            .push((id.clone(), kind, target.to_owned(), external));
        id
    }

    fn list(&mut self, ordered: bool, level: usize, start: usize) -> usize {
        let slot = if ordered { self.numbers } else { self.bullets };
        let base = slot.unwrap_or_else(|| {
            let id = self.next_abstract;
            self.next_abstract += 1;
            self.abstracts.push(abstract_num(id, ordered));
            if ordered {
                self.numbers = Some(id);
            } else {
                self.bullets = Some(id);
            }
            id
        });
        if !ordered && let Some(num) = self.bullet_num {
            return num;
        }
        let num = self.next_num;
        self.next_num += 1;
        let restart = if ordered {
            format!(
                "<w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride>"
            )
        } else {
            self.bullet_num = Some(num);
            String::new()
        };
        self.nums.push(format!(
            "<w:num w:numId=\"{num}\"><w:abstractNumId w:val=\"{base}\"/>{restart}</w:num>"
        ));
        num
    }

    fn image(&mut self, path: &str, alt: &str) -> Result<String> {
        let resolve = self
            .images
            .context("Images can only be added to new documents.")?;
        let bytes = resolve(path).with_context(|| format!("Can't read the image {path}."))?;
        let (width, height, extension) = image_size(&bytes)?;
        let mut n = 1;
        while self
            .media_names
            .contains(&format!("word/media/image{n}.{extension}"))
        {
            n += 1;
        }
        let name = format!("word/media/image{n}.{extension}");
        self.media_names.insert(name.clone());
        let rel = self.relate("image", &name, false);
        self.media.push((name, bytes, extension));
        // 96 pixels to the inch, no wider than the text.
        let mut w = f64::from(width) * 0.75;
        let mut h = f64::from(height) * 0.75;
        let scale = (self.width / 20.0 / w).min(600.0 / h).min(1.0);
        w *= scale;
        h *= scale;
        let (cx, cy) = ((w * EMU) as i64, (h * EMU) as i64);
        self.drawing_id += 1;
        let id = self.drawing_id;
        let alt = escape(alt);
        Ok(format!(
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{id}\" name=\"Picture {id}\" descr=\"{alt}\"/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"Picture {id}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:embed=\"{rel}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
        ))
    }

    fn runs(&mut self, spans: &[Span], bold: bool) -> Result<String> {
        let mut out = String::new();
        for span in spans {
            if let Some(path) = &span.image {
                if self.images.is_some() {
                    out.push_str(&self.image(path, &span.text)?);
                    continue;
                }
                out.push_str(&run(&span.text, ""));
                continue;
            }
            let mut rpr = String::new();
            let link = span.link.as_deref().filter(|l| !l.is_empty());
            if link.is_some() {
                let style = self.style("link");
                rpr.push_str(&format!("<w:rStyle w:val=\"{}\"/>", escape(&style)));
            } else if span.code {
                let style = self.style("inline");
                rpr.push_str(&format!("<w:rStyle w:val=\"{}\"/>", escape(&style)));
            }
            if span.bold || bold {
                rpr.push_str("<w:b/>");
            }
            if span.italic {
                rpr.push_str("<w:i/>");
            }
            if span.strike {
                rpr.push_str("<w:strike/>");
            }
            let content = run(&span.text, &rpr);
            match link {
                Some(anchor) if anchor.starts_with('#') => out.push_str(&format!(
                    "<w:hyperlink w:anchor=\"{}\">{content}</w:hyperlink>",
                    escape(&anchor[1..])
                )),
                Some(url) => {
                    let id = self.relate("hyperlink", url, true);
                    out.push_str(&format!(
                        "<w:hyperlink{} r:id=\"{id}\">{content}</w:hyperlink>",
                        self.declare
                    ));
                }
                None => out.push_str(&content),
            }
        }
        Ok(out)
    }

    fn paragraph(&mut self, properties: &str, spans: &[Span], bold: bool) -> Result<String> {
        let ppr = if properties.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{properties}</w:pPr>")
        };
        Ok(format!("<w:p>{ppr}{}</w:p>", self.runs(spans, bold)?))
    }

    fn styled(&mut self, key: &str) -> String {
        format!("<w:pStyle w:val=\"{}\"/>", escape(&self.style(key)))
    }

    fn table(&mut self, rows: &[Vec<Vec<Span>>]) -> Result<String> {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(1).clamp(1, 63);
        let width = (self.width / columns as f64) as i64;
        let style = self.style("table");
        let mut out = format!(
            "<w:tbl><w:tblPr><w:tblStyle w:val=\"{}\"/><w:tblW w:w=\"{}\" w:type=\"dxa\"/></w:tblPr><w:tblGrid>",
            escape(&style),
            width * columns as i64
        );
        out.push_str(&format!("<w:gridCol w:w=\"{width}\"/>").repeat(columns));
        out.push_str("</w:tblGrid>");
        for (r, row) in rows.iter().enumerate() {
            out.push_str("<w:tr>");
            if r == 0 {
                out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for c in 0..columns {
                let fill = if r == 0 {
                    "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"E7E6E6\"/>"
                } else {
                    ""
                };
                let spans = row.get(c).map_or(&[][..], Vec::as_slice);
                let content = self.paragraph("", spans, r == 0)?;
                out.push_str(&format!(
                    "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>{fill}</w:tcPr>{content}</w:tc>"
                ));
            }
            out.push_str("</w:tr>");
        }
        out.push_str("</w:tbl>");
        Ok(out)
    }

    /// XML for the blocks, placed next to `anchor` when editing.
    pub fn blocks(
        &mut self,
        blocks: &[Block],
        anchor: Option<(&Node, &Numbering)>,
    ) -> Result<String> {
        let empty = [Block::Paragraph(Vec::new())];
        let blocks = if blocks.is_empty() { &empty } else { blocks };
        let node = anchor.map(|a| a.0).filter(|n| n.tag == "w:p");
        let ppr = node.and_then(|n| n.child("w:pPr"));
        // The list the anchor belongs to is continued.
        let near = ppr.and_then(|p| p.child("w:numPr")).and_then(|n| {
            let id: usize = n.child("w:numId")?.attr("w:val")?.parse().ok()?;
            let level = n
                .child("w:ilvl")
                .and_then(|l| l.num("w:val"))
                .unwrap_or(0.0);
            let ordered = anchor?.1.ordered(&id.to_string(), level as usize)?;
            Some((id, ordered, level.clamp(0.0, 8.0) as usize))
        });
        // Plain paragraphs look like a plain neighbour.
        let heading = node.is_some_and(|n| {
            n.path(&["w:pPr", "w:outlineLvl"]).is_some()
                || ppr
                    .and_then(|p| p.child("w:pStyle"))
                    .and_then(|s| s.attr("w:val"))
                    .is_some_and(|s| {
                        let s = s.to_ascii_lowercase();
                        s.starts_with("heading") || s == "title" || s == "subtitle"
                    })
        });
        let like: String = match (node, anchor) {
            (Some(_), Some(_)) if near.is_none() && !heading => ppr
                .map(|p| {
                    ["w:pStyle", "w:spacing", "w:ind", "w:jc"]
                        .iter()
                        .filter_map(|tag| p.child(tag))
                        .map(render)
                        .collect()
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        let mut out = String::new();
        let mut active: [Option<usize>; 9] = [None; 9];
        for block in blocks {
            if !matches!(block, Block::Item { .. }) {
                active = [None; 9];
            }
            match block {
                Block::Heading(level, spans) => {
                    let style = self.styled(&format!("h{}", level.clamp(&1, &6)));
                    out.push_str(&self.paragraph(&style, spans, false)?);
                }
                Block::Paragraph(spans) => out.push_str(&self.paragraph(&like, spans, false)?),
                Block::Item {
                    ordered,
                    level,
                    start,
                    spans,
                } => {
                    let level = (*level).min(8);
                    let (num, level) = match near.filter(|n| n.1 == *ordered) {
                        Some((id, _, base)) => (id, (base + level).min(8)),
                        None if *ordered => {
                            active[level + 1..].fill(None);
                            let num = active[level]
                                .unwrap_or_else(|| self.list(true, level, *start));
                            active[level] = Some(num);
                            (num, level)
                        }
                        None => {
                            active[level..].fill(None);
                            (self.list(false, level, 1), level)
                        }
                    };
                    let style = self.styled("list");
                    let properties = format!(
                        "{style}<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{num}\"/></w:numPr>"
                    );
                    out.push_str(&self.paragraph(&properties, spans, false)?);
                }
                Block::Quote(spans) => {
                    let style = self.styled("quote");
                    out.push_str(&self.paragraph(&style, spans, false)?);
                }
                Block::Code(lines) => {
                    let style = self.styled("code");
                    for line in lines {
                        out.push_str(&format!(
                            "<w:p><w:pPr>{style}</w:pPr>{}</w:p>",
                            run(line, "")
                        ));
                    }
                }
                Block::Table(rows) => {
                    if out.ends_with("</w:tbl>") {
                        out.push_str("<w:p/>");
                    }
                    out.push_str(&self.table(rows)?);
                }
                Block::Rule => out.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"BFBFBF\"/></w:pBdr></w:pPr></w:p>"),
                Block::PageBreak => out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
            }
        }
        Ok(out)
    }

    pub fn finish(self) -> Additions {
        Additions {
            styles: self.new_styles.concat(),
            abstracts: self.abstracts.concat(),
            nums: self.nums.concat(),
            rels: self.rels,
            media: self.media,
        }
    }
}

/// An element with its attributes and children, in canonical prefixes.
fn render(node: &Node) -> String {
    if node.tag.is_empty() {
        return escape(&node.text);
    }
    let attrs: String = node
        .attrs
        .iter()
        .map(|(k, v)| format!(" {k}=\"{}\"", escape(v)))
        .collect();
    let kids: String = node.kids.iter().map(render).collect();
    format!("<{0}{attrs}>{kids}</{0}>", node.tag)
}

/// Character data for a `w:t`, closed and reopened around tabs and breaks.
pub fn body(text: &str) -> String {
    let line = |line: &str| {
        line.split('\t')
            .map(escape)
            .collect::<Vec<_>>()
            .join("</w:t><w:tab/><w:t xml:space=\"preserve\">")
    };
    text.replace("\r\n", "\n")
        .split('\n')
        .map(line)
        .collect::<Vec<_>>()
        .join("</w:t><w:br/><w:t xml:space=\"preserve\">")
}

fn run(text: &str, rpr: &str) -> String {
    let rpr = if rpr.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{rpr}</w:rPr>")
    };
    let body = body(text);
    format!("<w:r>{rpr}<w:t xml:space=\"preserve\">{body}</w:t></w:r>")
}

/// What inserted content needs elsewhere in the package.
pub struct Additions {
    styles: String,
    abstracts: String,
    nums: String,
    rels: Vec<(String, &'static str, String, bool)>,
    media: Vec<(String, Vec<u8>, &'static str)>,
}

impl Additions {
    pub fn apply(self, pkg: &mut Package, document: &str) -> Result<()> {
        let dir = document.rsplit_once('/').map_or("", |d| d.0);
        let sibling = |name: &str| {
            if dir.is_empty() {
                name.to_owned()
            } else {
                format!("{dir}/{name}")
            }
        };
        if !self.rels.is_empty() {
            let name = match dir {
                "" => format!("_rels/{document}.rels"),
                _ => format!("{dir}/_rels/{}.rels", &document[dir.len() + 1..]),
            };
            let entries: String = self
                .rels
                .iter()
                .map(|(id, kind, target, external)| {
                    let (target, mode) = if *external {
                        (target.clone(), " TargetMode=\"External\"")
                    } else {
                        (format!("/{target}"), "")
                    };
                    format!(
                        "<Relationship Id=\"{id}\" Type=\"{REL_BASE}{kind}\" Target=\"{}\"{mode}/>",
                        escape(&target)
                    )
                })
                .collect();
            if pkg.has(&name) {
                let xml = pkg.xml(&name)?;
                let out = splice(&xml.src, vec![xml.append(&xml.root, None, &entries)])?;
                pkg.put(&name, out);
            } else {
                pkg.put(&name, relationships(&entries));
            }
        }
        for (name, bytes, extension) in self.media {
            pkg.default_type(extension, &format!("image/{extension}"))?;
            pkg.put(&name, bytes);
        }
        if !self.styles.is_empty() {
            match related(pkg, document, "styles")? {
                Some(part) => {
                    let xml = pkg.xml(&part)?;
                    let styles = xml.adapt(self.styles);
                    let out = splice(&xml.src, vec![xml.append(&xml.root, None, &styles)])?;
                    pkg.put(&part, out);
                }
                None => {
                    let part = sibling("styles.xml");
                    ensure!(!pkg.has(&part), "The document has an unlinked styles part.");
                    let styles = self.styles;
                    pkg.put(
                        &part,
                        format!("{DECLARATION}<w:styles {NS}>{styles}</w:styles>"),
                    );
                    pkg.content_type(&part, Some(&format!("{WORD_TYPE}styles+xml")))?;
                    pkg.relate(document, "styles", &part, false)?;
                }
            }
        }
        if !self.nums.is_empty() || !self.abstracts.is_empty() {
            match related(pkg, document, "numbering")? {
                Some(part) => {
                    let xml = pkg.xml(&part)?;
                    // Definitions come before the lists that use them.
                    let first = xml.root.child("w:num");
                    let end = xml.root.child("w:numIdMacAtCleanup");
                    let abstracts = xml.adapt(self.abstracts);
                    let nums = xml.adapt(self.nums);
                    let edits = match first.or(end) {
                        Some(first) => vec![
                            xml.append(&xml.root, Some(first), &abstracts),
                            xml.append(&xml.root, end, &nums),
                        ],
                        None => vec![xml.append(&xml.root, None, &(abstracts + &nums))],
                    };
                    let out = splice(&xml.src, edits)?;
                    pkg.put(&part, out);
                }
                None => {
                    let part = sibling("numbering.xml");
                    ensure!(
                        !pkg.has(&part),
                        "The document has an unlinked numbering part."
                    );
                    let body = self.abstracts + &self.nums;
                    pkg.put(
                        &part,
                        format!("{DECLARATION}<w:numbering {NS}>{body}</w:numbering>"),
                    );
                    pkg.content_type(&part, Some(&format!("{WORD_TYPE}numbering+xml")))?;
                    pkg.relate(document, "numbering", &part, false)?;
                }
            }
        }
        Ok(())
    }
}

/// A4 with one-inch margins.
fn skeleton() -> Result<Vec<u8>> {
    let normal = "<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"en-US\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>";
    let styles: String = STYLES.iter().map(|d| style_xml(d, d.id)).collect();
    let office = "application/vnd.openxmlformats-officedocument.";
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                "{DECLARATION}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"{office}wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"{WORD_TYPE}styles+xml\"/></Types>"
            )
            .into_bytes(),
        ),
        (
            "_rels/.rels",
            relationships(&format!(
                "<Relationship Id=\"rId1\" Type=\"{REL_BASE}officeDocument\" Target=\"word/document.xml\"/>"
            )),
        ),
        (
            "word/_rels/document.xml.rels",
            relationships(&format!(
                "<Relationship Id=\"rId1\" Type=\"{REL_BASE}styles\" Target=\"styles.xml\"/>"
            )),
        ),
        (
            "word/document.xml",
            format!(
                "{DECLARATION}<w:document {NS}><w:body><w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"
            )
            .into_bytes(),
        ),
        (
            "word/styles.xml",
            format!("{DECLARATION}<w:styles {NS}>{normal}{styles}</w:styles>").into_bytes(),
        ),
    ];
    pack(&parts.map(|(name, bytes)| (name.to_owned(), bytes)))
}

pub fn create(content: &Value, images: &Images) -> Result<Vec<u8>> {
    let source = content
        .as_str()
        .or_else(|| content["markdown"].as_str())
        .or_else(|| content["text"].as_str())
        .context("A Word document is created from Markdown text.")?;
    let empty = skeleton()?;
    let mut doc = Doc::load(&empty)?;
    let mut writer = Writer::new(&doc)?;
    writer.images = Some(images);
    let blocks = super::markdown::parse(source, true);
    let mut body = writer.blocks(&blocks, None)?;
    if body.ends_with("</w:tbl>") {
        body.push_str("<w:p/>");
    }
    let section = doc.body()?.child("w:sectPr").context("No page setup")?;
    let point = section.span.start;
    let out = splice(&doc.xml.src, vec![(point..point, body)])?;
    writer.finish().apply(&mut doc.pkg, &doc.part)?;
    doc.pkg.put(&doc.part, out);
    doc.pkg.save()
}
