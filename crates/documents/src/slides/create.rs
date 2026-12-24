//! New presentations from the slide list, and new slides in existing ones.
use super::{identity, linked, shapes, tree};
use crate::package::{
    DECLARATION, EMU, Package, REL_BASE, escape, image_size, pack, relationships,
};
use crate::word::markdown::{self, Block, Span};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeSet;

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const PML: &str = "application/vnd.openxmlformats-officedocument.presentationml.";
const WIDTH: i64 = 12_192_000;
const HEIGHT: i64 = 6_858_000;
const LEFT: i64 = 838_200;
const CONTENT: i64 = WIDTH - 2 * LEFT;
const BODY_TOP: i64 = 1_645_920;
const BODY_HEIGHT: i64 = 4_526_280;

/// Hyperlinks a part needs, with IDs chosen before it is written.
#[derive(Default)]
pub struct Links {
    used: BTreeSet<String>,
    added: Vec<(String, String)>,
}

impl Links {
    pub fn reserve(&mut self, ids: &BTreeSet<String>) {
        self.used.extend(ids.iter().cloned());
    }

    fn add(&mut self, url: &str) -> String {
        let mut n = 1;
        while self.used.contains(&format!("rId{n}")) {
            n += 1;
        }
        let id = format!("rId{n}");
        self.used.insert(id.clone());
        self.added.push((id.clone(), url.to_owned()));
        id
    }

    fn entries(&self) -> String {
        self.added
            .iter()
            .map(|(id, url)| relation(id, "hyperlink", url, true))
            .collect()
    }

    pub fn apply(self, pkg: &mut Package, part: &str) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let (dir, file) = part.rsplit_once('/').context("Unexpected part name")?;
        let name = format!("{dir}/_rels/{file}.rels");
        if !pkg.has(&name) {
            pkg.put(&name, relationships(&self.entries()));
            return Ok(());
        }
        let xml = pkg.xml(&name)?;
        let out =
            crate::package::splice(&xml.src, vec![xml.append(&xml.root, None, &self.entries())])?;
        pkg.put(&name, out);
        Ok(())
    }
}

fn relation(id: &str, kind: &str, target: &str, external: bool) -> String {
    let mode = if external {
        " TargetMode=\"External\""
    } else {
        ""
    };
    format!(
        "<Relationship Id=\"{id}\" Type=\"{REL_BASE}{kind}\" Target=\"{}\"{mode}/>",
        escape(target)
    )
}

fn runs(spans: &[Span], bold: bool, size: Option<u32>, links: &mut Links) -> String {
    let mut out = String::new();
    for span in spans {
        let mut attrs = String::from(" lang=\"en-US\"");
        if let Some(size) = size {
            attrs.push_str(&format!(" sz=\"{size}\""));
        }
        if span.bold || bold {
            attrs.push_str(" b=\"1\"");
        }
        if span.italic {
            attrs.push_str(" i=\"1\"");
        }
        if span.strike {
            attrs.push_str(" strike=\"sngStrike\"");
        }
        let mut children = String::new();
        if span.code {
            children.push_str("<a:latin typeface=\"Courier New\"/>");
        }
        if let Some(url) = span.link.as_deref().filter(|u| u.contains(':')) {
            children.push_str(&format!("<a:hlinkClick r:id=\"{}\"/>", links.add(url)));
        }
        out.push_str(&format!(
            "<a:r><a:rPr{attrs}>{children}</a:rPr><a:t>{}</a:t></a:r>",
            escape(&span.text)
        ));
    }
    out
}

/// Markdown as DrawingML paragraphs. A body placeholder brings its own
/// bullets, and other shapes need them spelled out.
pub fn paragraphs(
    blocks: &[Block],
    placeholder: bool,
    size: Option<u32>,
    links: &mut Links,
) -> String {
    let flat = "<a:pPr marL=\"0\" indent=\"0\"><a:buNone/></a:pPr>";
    let mut out = String::new();
    let mut paragraph = |ppr: &str, content: String| {
        out.push_str(&format!("<a:p>{ppr}{content}</a:p>"));
    };
    for block in blocks {
        match block {
            Block::Item {
                ordered,
                level,
                start,
                spans,
            } => {
                let level = (*level).min(8);
                let margin = 342_900 + 457_200 * level as i64;
                let ppr = if *ordered {
                    format!(
                        "<a:pPr marL=\"{margin}\" lvl=\"{level}\" indent=\"-342900\"><a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\" startAt=\"{}\"/></a:pPr>",
                        (*start).clamp(1, 32_767)
                    )
                } else if placeholder {
                    format!("<a:pPr lvl=\"{level}\"/>")
                } else {
                    format!(
                        "<a:pPr marL=\"{margin}\" lvl=\"{level}\" indent=\"-342900\"><a:buChar char=\"•\"/></a:pPr>"
                    )
                };
                paragraph(&ppr, runs(spans, false, size, links));
            }
            Block::Heading(_, spans) => paragraph(flat, runs(spans, true, size, links)),
            Block::Paragraph(spans) | Block::Quote(spans) => {
                paragraph(flat, runs(spans, false, size, links))
            }
            Block::Code(lines) => {
                for line in lines {
                    let span = Span {
                        text: line.clone(),
                        code: true,
                        ..Span::default()
                    };
                    paragraph(flat, runs(&[span], false, size, links));
                }
            }
            Block::Table(rows) => {
                for row in rows {
                    let cells: Vec<String> = row
                        .iter()
                        .map(|c| c.iter().map(|s| s.text.as_str()).collect())
                        .collect();
                    let span = Span {
                        text: cells.join(" | "),
                        ..Span::default()
                    };
                    paragraph(flat, runs(&[span], false, size, links));
                }
            }
            Block::Rule | Block::PageBreak => {}
        }
    }
    if out.is_empty() {
        out.push_str("<a:p/>");
    }
    out
}

type Frame = (i64, i64, i64, i64);

fn xfrm(tag: &str, (x, y, w, h): Frame) -> String {
    format!("<{tag}><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></{tag}>")
}

/// A placeholder shape. Without a frame it takes the layout's.
fn placeholder(id: usize, name: &str, ph: &str, frame: Option<Frame>, text: &str) -> String {
    let properties = match frame {
        Some(frame) => format!("<p:spPr>{}</p:spPr>", xfrm("a:xfrm", frame)),
        None => "<p:spPr/>".into(),
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name} {id}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph{ph}/></p:nvPr></p:nvSpPr>{properties}<p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>{text}</p:txBody></p:sp>"
    )
}

fn sp_tree(shapes: &str) -> String {
    format!(
        "<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree>"
    )
}

fn slide_xml(shapes: &str) -> String {
    format!(
        "{DECLARATION}<p:sld {NS}><p:cSld>{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>",
        sp_tree(shapes)
    )
}

fn title_text(title: &str, links: &mut Links) -> String {
    format!(
        "<a:p>{}</a:p>",
        runs(&markdown::inline(title), false, None, links)
    )
}

/// Adds a slide with the layout of `like` to the package and returns its
/// relationship ID in the presentation.
pub fn add_slide(pkg: &mut Package, presentation: &str, like: &str, text: &str) -> Result<String> {
    let mut layout = linked(&pkg.rels(like)?, "slideLayout").context("The slide has no layout.")?;
    let mut blocks = markdown::parse(text, false);
    let title = match blocks.first() {
        Some(Block::Heading(_, spans)) => {
            let title: String = spans.iter().map(|s| markdown::escape(&s.text)).collect();
            blocks.remove(0);
            title
        }
        _ => String::new(),
    };
    // A title slide has no room for content, so use the content layout.
    if pkg.xml(&layout)?.root.attr("type") == Some("title")
        && !blocks.is_empty()
        && let Some(master) = linked(&pkg.rels(&layout)?, "slideMaster")
    {
        for rel in pkg.rels(&master)? {
            if rel.kind == "slideLayout" && pkg.xml(&rel.target)?.root.attr("type") == Some("obj") {
                layout = rel.target;
                break;
            }
        }
    }
    let xml = pkg.xml(&layout)?;
    let placeholders: Vec<(&str, String)> = shapes(tree(&xml)?)
        .iter()
        .filter_map(|i| identity(i.node).2)
        .map(|ph| {
            let attrs: String = ["type", "idx"]
                .iter()
                .filter_map(|k| Some(format!(" {k}=\"{}\"", escape(ph.attr(k)?))))
                .collect();
            (ph.attr("type").unwrap_or("obj"), attrs)
        })
        .collect();
    let find = |kinds: &[&str]| placeholders.iter().find(|p| kinds.contains(&p.0));
    let mut links = Links::default();
    links.reserve(&BTreeSet::from(["rId1".to_owned()]));
    let mut body = String::new();
    if let Some((_, ph)) = find(&["title", "ctrTitle"]) {
        body.push_str(&placeholder(
            2,
            "Title",
            ph,
            None,
            &title_text(&title, &mut links),
        ));
    }
    if !blocks.is_empty() {
        let (_, ph) =
            find(&["body", "obj", "subTitle"]).context("That slide layout has no text area.")?;
        let text = paragraphs(&blocks, true, None, &mut links);
        body.push_str(&placeholder(3, "Content", ph, None, &text));
    }
    let dir = like.rsplit_once('/').context("Unexpected part name")?.0;
    let (name, n) = pkg.free(&format!("{dir}/slide"), ".xml");
    pkg.put(&name, slide_xml(&body));
    let rels = relation("rId1", "slideLayout", &format!("/{layout}"), false) + &links.entries();
    pkg.put(
        &format!("{dir}/_rels/slide{n}.xml.rels"),
        relationships(&rels),
    );
    pkg.content_type(&name, Some(&format!("{PML}slide+xml")))?;
    pkg.relate(presentation, "slide", &name, false)
}

fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn table(value: &Value, id: usize, top: i64, links: &mut Links) -> Result<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    if let Some(headers) = value["headers"].as_array() {
        rows.push(headers.iter().map(cell_text).collect());
    }
    let list = value
        .as_array()
        .or_else(|| value["rows"].as_array())
        .context("`table` is a list of rows.")?;
    for row in list {
        let row = row.as_array().context("Each table row is a list.")?;
        rows.push(row.iter().map(cell_text).collect());
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    ensure!(
        (1..=20).contains(&columns) && rows.len() <= 100,
        "A slide table has up to 20 columns and 100 rows."
    );
    let width = CONTENT / columns as i64;
    let size = if rows.len() > 8 { 1200 } else { 1600 };
    let height = if rows.len() > 8 { 320_040 } else { 457_200 };
    let mut xml = String::from("<a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"/><a:tblGrid>");
    xml.push_str(&format!("<a:gridCol w=\"{width}\"/>").repeat(columns));
    xml.push_str("</a:tblGrid>");
    for (r, row) in rows.iter().enumerate() {
        xml.push_str(&format!("<a:tr h=\"{height}\">"));
        let fill = match r {
            0 => "accent1",
            r if r % 2 == 0 => "bg2",
            _ => "bg1",
        };
        for c in 0..columns {
            let mut spans = markdown::inline(row.get(c).map_or("", String::as_str));
            if spans.is_empty() {
                spans.push(Span::default());
            }
            let mut text = runs(&spans, r == 0, Some(size), links);
            if r == 0 {
                text = text.replace(
                    "</a:rPr>",
                    "<a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill></a:rPr>",
                );
            }
            let line = |tag: &str| {
                format!(
                    "<a:{tag} w=\"6350\"><a:solidFill><a:srgbClr val=\"D1D5DB\"/></a:solidFill></a:{tag}>"
                )
            };
            xml.push_str(&format!(
                "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>{text}</a:p></a:txBody><a:tcPr marL=\"91440\" marR=\"91440\" anchor=\"ctr\">{}{}{}{}<a:solidFill><a:schemeClr val=\"{fill}\"/></a:solidFill></a:tcPr></a:tc>",
                line("lnL"),
                line("lnR"),
                line("lnT"),
                line("lnB")
            ));
        }
        xml.push_str("</a:tr>");
    }
    xml.push_str("</a:tbl>");
    let frame = xfrm(
        "p:xfrm",
        (
            LEFT,
            top,
            width * columns as i64,
            height * rows.len() as i64,
        ),
    );
    Ok(format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Table {id}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>{frame}<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\">{xml}</a:graphicData></a:graphic></p:graphicFrame>"
    ))
}

/// The picture fitted into `area`, centered.
fn picture(id: usize, rel: &str, alt: &str, size: (u32, u32), area: Frame) -> String {
    let (x, y, w, h) = area;
    let (pw, ph) = (
        f64::from(size.0) * EMU * 0.75,
        f64::from(size.1) * EMU * 0.75,
    );
    let scale = (w as f64 / pw).min(h as f64 / ph);
    let (cw, ch) = ((pw * scale) as i64, (ph * scale) as i64);
    let frame = xfrm("a:xfrm", (x + (w - cw) / 2, y + (h - ch) / 2, cw, ch));
    format!(
        "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {id}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{rel}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{frame}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
        escape(alt)
    )
}

fn notes_slide(notes: &str) -> String {
    let paragraphs: String = notes
        .lines()
        .map(|l| {
            format!(
                "<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{}</a:t></a:r></a:p>",
                escape(l)
            )
        })
        .collect();
    let shapes = format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"
    );
    format!(
        "{DECLARATION}<p:notes {NS}><p:cSld>{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>",
        sp_tree(&shapes)
    )
}

fn theme() -> String {
    let color =
        |name: &str, value: &str| format!("<a:{name}><a:srgbClr val=\"{value}\"/></a:{name}>");
    let colors: String = [
        ("dk1", "1F2937"),
        ("lt1", "FFFFFF"),
        ("dk2", "111827"),
        ("lt2", "F3F4F6"),
        ("accent1", "2563EB"),
        ("accent2", "0D9488"),
        ("accent3", "D97706"),
        ("accent4", "DC2626"),
        ("accent5", "7C3AED"),
        ("accent6", "4B5563"),
        ("hlink", "1D4ED8"),
        ("folHlink", "6D28D9"),
    ]
    .iter()
    .map(|(n, v)| color(n, v))
    .collect();
    let font = "<a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>";
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>".repeat(3);
    let lines: String = [6350, 12700, 19050]
        .iter()
        .map(|w| {
            format!(
                "<a:ln w=\"{w}\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln>"
            )
        })
        .collect();
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    format!(
        "{DECLARATION}<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Helix\"><a:themeElements><a:clrScheme name=\"Helix\">{colors}</a:clrScheme><a:fontScheme name=\"Helix\"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name=\"Helix\"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
    )
}

const CLR_MAP: &str = "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>";

/// The short accent bar under a title, drawn by the layouts.
fn accent(y: i64) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"9\" name=\"Accent\"/><p:cNvSpPr/><p:nvPr userDrawn=\"1\"/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
        xfrm("a:xfrm", (LEFT + 91_440, y, 731_520, 54_864))
    )
}

fn layout(kind: &str, name: &str, shapes: &str) -> String {
    format!(
        "{DECLARATION}<p:sldLayout {NS} type=\"{kind}\" preserve=\"1\"><p:cSld name=\"{name}\">{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
        sp_tree(shapes)
    )
}

fn layouts() -> [String; 3] {
    let title = (LEFT, 365_760, CONTENT, 914_400);
    let prompt =
        |text: &str| format!("<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{text}</a:t></a:r></a:p>");
    let ph = |id, name: &str, attrs: &str, frame: Frame, body: &str, level: &str| {
        placeholder(id, name, attrs, Some(frame), body).replace(
            "<a:lstStyle/>",
            &format!("<a:lstStyle>{level}</a:lstStyle>"),
        )
    };
    let title_slide = ph(
        2,
        "Title",
        " type=\"ctrTitle\"",
        (LEFT, 1_554_480, CONTENT, 1_828_800),
        &prompt("Title"),
        "<a:lvl1pPr><a:defRPr sz=\"4800\"/></a:lvl1pPr>",
    )
    .replace("<a:bodyPr>", "<a:bodyPr anchor=\"b\">")
        + &ph(
            3,
            "Subtitle",
            " type=\"subTitle\" idx=\"1\"",
            (LEFT, 3_840_480, CONTENT, 1_371_600),
            &prompt("Subtitle"),
            "<a:lvl1pPr marL=\"0\" indent=\"0\"><a:buNone/><a:defRPr sz=\"2400\"><a:solidFill><a:schemeClr val=\"accent6\"/></a:solidFill></a:defRPr></a:lvl1pPr>",
        )
        + &accent(3_566_160);
    let title_only =
        ph(2, "Title", " type=\"title\"", title, &prompt("Title"), "") + &accent(1_371_600);
    let content = title_only.clone()
        + &ph(
            3,
            "Content",
            " idx=\"1\"",
            (LEFT, BODY_TOP, CONTENT, BODY_HEIGHT),
            &prompt("Text"),
            "",
        );
    [
        layout("title", "Title Slide", &title_slide),
        layout("obj", "Title and Content", &content),
        layout("titleOnly", "Title Only", &title_only),
    ]
}

fn level_styles(tag: &str, size: u32, bullets: bool) -> String {
    let levels: String = (0..9)
        .map(|l| {
            let margin = if bullets { 342_900 + 457_200 * l } else { 457_200 * l };
            let bullet = if bullets {
                "<a:spcBef><a:spcPts val=\"800\"/></a:spcBef><a:buClr><a:schemeClr val=\"accent1\"/></a:buClr><a:buChar char=\"•\"/>"
            } else {
                "<a:buNone/>"
            };
            let indent = if bullets { -342_900 } else { 0 };
            let size = size.saturating_sub(l * 200).max(1200.min(size));
            format!(
                "<a:lvl{0}pPr marL=\"{margin}\" indent=\"{indent}\" algn=\"l\">{bullet}<a:defRPr sz=\"{size}\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl{0}pPr>",
                l + 1
            )
        })
        .collect();
    format!("<{tag}>{levels}</{tag}>")
}

fn master() -> String {
    let shapes = placeholder(
        2,
        "Title",
        " type=\"title\"",
        Some((LEFT, 365_760, CONTENT, 914_400)),
        "<a:p/>",
    )
    .replace("<a:bodyPr>", "<a:bodyPr anchor=\"b\">")
        + &placeholder(
            3,
            "Content",
            " type=\"body\" idx=\"1\"",
            Some((LEFT, BODY_TOP, CONTENT, BODY_HEIGHT)),
            "<a:p/>",
        );
    let title = "<p:titleStyle><a:lvl1pPr algn=\"l\"><a:defRPr sz=\"3200\" b=\"1\"><a:solidFill><a:schemeClr val=\"tx2\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/></a:defRPr></a:lvl1pPr></p:titleStyle>";
    let ids: String = (1..=3)
        .map(|i| {
            format!(
                "<p:sldLayoutId id=\"{}\" r:id=\"rId{i}\"/>",
                2_147_483_648u64 + i
            )
        })
        .collect();
    format!(
        "{DECLARATION}<p:sldMaster {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>{}</p:cSld>{CLR_MAP}<p:sldLayoutIdLst>{ids}</p:sldLayoutIdLst><p:txStyles>{title}{}{}</p:txStyles></p:sldMaster>",
        sp_tree(&shapes),
        level_styles("p:bodyStyle", 2000, true),
        level_styles("p:otherStyle", 1800, false)
    )
}

fn notes_master() -> String {
    let shape = |id: u32, name: &str, ph: &str, frame: Frame, extra: &str| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>{extra}</p:sp>",
            xfrm("a:xfrm", frame)
        )
    };
    let shapes = shape(
        2,
        "Slide Image 1",
        "type=\"sldImg\" idx=\"2\"",
        (685_800, 1_143_000, 5_486_400, 3_086_100),
        "",
    ) + &shape(
        3,
        "Notes 2",
        "type=\"body\" sz=\"quarter\" idx=\"1\"",
        (685_800, 4_400_550, 5_486_400, 3_600_450),
        "<p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>",
    );
    format!(
        "{DECLARATION}<p:notesMaster {NS}><p:cSld>{}</p:cSld>{CLR_MAP}{}</p:notesMaster>",
        sp_tree(&shapes),
        level_styles("p:notesStyle", 1200, false)
    )
}

pub fn create(content: &Value, images: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let slides = content["slides"]
        .as_array()
        .or_else(|| content.as_array())
        .context("A presentation is created from {\"slides\": [...]}.")?;
    ensure!(
        !slides.is_empty() && slides.len() <= 500,
        "A presentation needs between 1 and 500 slides."
    );
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut types = String::new();
    let mut kind = |name: &str, mime: &str| {
        types.push_str(&format!(
            "<Override PartName=\"/{name}\" ContentType=\"{mime}\"/>"
        ));
    };
    let mut add = |name: String, content: Vec<u8>| parts.push((name, content));
    let has_notes = slides
        .iter()
        .any(|s| s["notes"].as_str().is_some_and(|n| !n.is_empty()));
    let mut presentation_rels = relation(
        "rId1",
        "slideMaster",
        "slideMasters/slideMaster1.xml",
        false,
    ) + &relation("rId2", "theme", "theme/theme1.xml", false);
    let mut ids = String::new();
    let mut media = 0;
    for (i, slide) in slides.iter().enumerate() {
        let n = i + 1;
        let title = slide["title"].as_str().unwrap_or_default();
        let body = slide["body"].as_str().unwrap_or_default();
        let notes = slide["notes"].as_str().unwrap_or_default();
        let blocks = markdown::parse(body, false);
        let grid = slide.get("table").filter(|t| !t.is_null());
        let image = slide.get("image").filter(|t| !t.is_null());
        let cover = i == 0 && grid.is_none() && image.is_none() && blocks.len() <= 3;
        let layout_number = if cover {
            1
        } else if blocks.is_empty() {
            3
        } else {
            2
        };
        let mut links = Links::default();
        links.reserve(&BTreeSet::from([
            "rId1".into(),
            "rId2".into(),
            "rId3".into(),
        ]));
        let title_ph = if cover {
            " type=\"ctrTitle\""
        } else {
            " type=\"title\""
        };
        let mut shapes = placeholder(2, "Title", title_ph, None, &title_text(title, &mut links));
        let mut slide_rels = relation(
            "rId1",
            "slideLayout",
            &format!("../slideLayouts/slideLayout{layout_number}.xml"),
            false,
        );
        let mut next = 3;
        // Space below the title that the text takes.
        let lines: usize = blocks
            .iter()
            .map(|b| match b {
                Block::Code(lines) => lines.len(),
                Block::Table(rows) => rows.len(),
                _ => 1,
            })
            .sum();
        let body_height = if grid.is_some() {
            (lines as i64 * 420_000).clamp(600_000, 2_100_000)
        } else {
            BODY_HEIGHT
        };
        let beside = image.is_some() && !blocks.is_empty();
        if !blocks.is_empty() {
            let size = match lines {
                0..=9 => None,
                10..=13 => Some(1600),
                _ => Some(1200),
            };
            let text = paragraphs(&blocks, true, size, &mut links);
            let (ph, frame) = if cover {
                (" type=\"subTitle\" idx=\"1\"", None)
            } else {
                let width = if beside {
                    CONTENT / 2 - 137_160
                } else {
                    CONTENT
                };
                let custom = beside || grid.is_some();
                (
                    " idx=\"1\"",
                    custom.then_some((LEFT, BODY_TOP, width, body_height)),
                )
            };
            shapes.push_str(&placeholder(next, "Content", ph, frame, &text));
            next += 1;
        }
        let top = if blocks.is_empty() {
            BODY_TOP
        } else {
            BODY_TOP + body_height + 182_880
        };
        if let Some(grid) = grid {
            shapes.push_str(&table(grid, next, top, &mut links)?);
            next += 1;
        }
        if let Some(image) = image {
            let path = image
                .as_str()
                .or_else(|| image["path"].as_str())
                .context("`image` is a path.")?;
            let bytes = images(path).with_context(|| format!("Can't read the image {path}."))?;
            let (w, h, extension) = image_size(&bytes)?;
            media += 1;
            let file = format!("image{media}.{extension}");
            add(format!("ppt/media/{file}"), bytes);
            slide_rels.push_str(&relation(
                "rId2",
                "image",
                &format!("../media/{file}"),
                false,
            ));
            let top = if grid.is_some() {
                top + 1_600_000
            } else {
                BODY_TOP
            };
            let height = (HEIGHT - 457_200 - top).max(914_400);
            let area = if beside {
                (
                    LEFT + CONTENT / 2 + 137_160,
                    BODY_TOP,
                    CONTENT / 2 - 137_160,
                    BODY_HEIGHT,
                )
            } else {
                (LEFT, top, CONTENT, height)
            };
            shapes.push_str(&picture(
                next,
                "rId2",
                image["alt"].as_str().unwrap_or_default(),
                (w, h),
                area,
            ));
        }
        if !notes.is_empty() {
            slide_rels.push_str(&relation(
                "rId3",
                "notesSlide",
                &format!("../notesSlides/notesSlide{n}.xml"),
                false,
            ));
            let name = format!("ppt/notesSlides/notesSlide{n}.xml");
            kind(&name, &format!("{PML}notesSlide+xml"));
            add(name, notes_slide(notes).into_bytes());
            let rels = relation(
                "rId1",
                "notesMaster",
                "../notesMasters/notesMaster1.xml",
                false,
            ) + &relation("rId2", "slide", &format!("../slides/slide{n}.xml"), false);
            add(
                format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                relationships(&rels),
            );
        }
        let name = format!("ppt/slides/slide{n}.xml");
        kind(&name, &format!("{PML}slide+xml"));
        add(name, slide_xml(&shapes).into_bytes());
        slide_rels.push_str(&links.entries());
        add(
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            relationships(&slide_rels),
        );
        presentation_rels.push_str(&relation(
            &format!("rId{}", n + 10),
            "slide",
            &format!("slides/slide{n}.xml"),
            false,
        ));
        ids.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rId{}\"/>",
            255 + n,
            n + 10
        ));
    }

    let office = "application/vnd.openxmlformats-officedocument.";
    let theme_type = format!("{office}theme+xml");
    let mut notes_list = String::new();
    if has_notes {
        presentation_rels.push_str(&relation(
            "rId3",
            "notesMaster",
            "notesMasters/notesMaster1.xml",
            false,
        ));
        notes_list =
            "<p:notesMasterIdLst><p:notesMasterId r:id=\"rId3\"/></p:notesMasterIdLst>".into();
        kind(
            "ppt/notesMasters/notesMaster1.xml",
            &format!("{PML}notesMaster+xml"),
        );
        add(
            "ppt/notesMasters/notesMaster1.xml".into(),
            notes_master().into_bytes(),
        );
        add(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels".into(),
            relationships(&relation("rId1", "theme", "../theme/theme2.xml", false)),
        );
        kind("ppt/theme/theme2.xml", &theme_type);
        add("ppt/theme/theme2.xml".into(), theme().into_bytes());
    }
    let mut master_rels = String::new();
    for (i, xml) in layouts().into_iter().enumerate() {
        let n = i + 1;
        let name = format!("ppt/slideLayouts/slideLayout{n}.xml");
        kind(&name, &format!("{PML}slideLayout+xml"));
        add(name, xml.into_bytes());
        add(
            format!("ppt/slideLayouts/_rels/slideLayout{n}.xml.rels"),
            relationships(&relation(
                "rId1",
                "slideMaster",
                "../slideMasters/slideMaster1.xml",
                false,
            )),
        );
        master_rels.push_str(&relation(
            &format!("rId{n}"),
            "slideLayout",
            &format!("../slideLayouts/slideLayout{n}.xml"),
            false,
        ));
    }
    master_rels.push_str(&relation("rId4", "theme", "../theme/theme1.xml", false));
    kind(
        "ppt/slideMasters/slideMaster1.xml",
        &format!("{PML}slideMaster+xml"),
    );
    add(
        "ppt/slideMasters/slideMaster1.xml".into(),
        master().into_bytes(),
    );
    add(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
        relationships(&master_rels),
    );
    kind("ppt/theme/theme1.xml", &theme_type);
    add("ppt/theme/theme1.xml".into(), theme().into_bytes());
    kind(
        "ppt/presentation.xml",
        &format!("{PML}presentation.main+xml"),
    );
    add(
        "ppt/presentation.xml".into(),
        format!(
            "{DECLARATION}<p:presentation {NS} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>{notes_list}<p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"{WIDTH}\" cy=\"{HEIGHT}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/>{}</p:presentation>",
            level_styles("p:defaultTextStyle", 1800, false)
        )
        .into_bytes(),
    );
    add(
        "ppt/_rels/presentation.xml.rels".into(),
        relationships(&presentation_rels),
    );
    add(
        "_rels/.rels".into(),
        relationships(&relation(
            "rId1",
            "officeDocument",
            "ppt/presentation.xml",
            false,
        )),
    );
    let defaults: String = [
        (
            "rels",
            "application/vnd.openxmlformats-package.relationships+xml",
        ),
        ("xml", "application/xml"),
        ("png", "image/png"),
        ("jpeg", "image/jpeg"),
        ("gif", "image/gif"),
    ]
    .iter()
    .map(|(e, t)| format!("<Default Extension=\"{e}\" ContentType=\"{t}\"/>"))
    .collect();
    parts.insert(
        0,
        (
            "[Content_Types].xml".into(),
            format!(
                "{DECLARATION}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">{defaults}{types}</Types>"
            )
            .into_bytes(),
        ),
    );
    pack(&parts)
}
