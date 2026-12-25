//! 3MF: a ZIP holding one XML model, millimetres.
use super::{Bed, Item, arrange, check, triangles};
use crate::mesh::Pose;
use anyhow::Result;
use std::{
    fmt::Write as _,
    io::{Cursor, Write as _},
};
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>
"#;

const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>
"#;

/// One object per part, placed by its pose; with a bed, laid out to print
/// instead. Further plates stand to the right of the first.
pub fn threemf(items: &[Item], bed: Option<&Bed>) -> Result<Vec<u8>> {
    check(items)?;
    let poses: Vec<Pose> = match bed {
        None => items.iter().map(|i| i.pose).collect(),
        Some(bed) => arrange(items, bed)?
            .into_iter()
            .map(|p| {
                let x = p.plate as f64 * (bed.width + 20.0);
                Pose::shift([x, 0.0, 0.0]).after(&p.pose)
            })
            .collect(),
    };
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());
    for (name, text) in [
        ("[Content_Types].xml", TYPES),
        ("_rels/.rels", RELS),
        ("3D/3dmodel.model", &model(items, &poses)),
    ] {
        zip.start_file(name, options)?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn model(items: &[Item], poses: &[Pose]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n<resources>\n\
         <basematerials id=\"1\">\n",
    );
    let mut bases: Vec<(String, String)> = vec![];
    let base: Vec<usize> = items
        .iter()
        .map(|item| {
            let [r, g, b] = item
                .material
                .color
                .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
            let entry = (
                item.material.name.clone(),
                format!("#{r:02X}{g:02X}{b:02X}FF"),
            );
            bases.iter().position(|b| *b == entry).unwrap_or_else(|| {
                bases.push(entry);
                bases.len() - 1
            })
        })
        .collect();
    for (name, color) in &bases {
        let _ = writeln!(
            x,
            "<base name=\"{}\" displaycolor=\"{color}\"/>",
            escape(name)
        );
    }
    x.push_str("</basematerials>\n");
    for (i, item) in items.iter().enumerate() {
        let _ = writeln!(
            x,
            "<object id=\"{}\" type=\"model\" name=\"{}\" partnumber=\"{}\" pid=\"1\" pindex=\"{}\">\n<mesh>\n<vertices>",
            i + 2,
            escape(item.name),
            escape(item.id),
            base[i]
        );
        for [a, b, c] in &item.mesh.positions {
            let _ = writeln!(x, "<vertex x=\"{a}\" y=\"{b}\" z=\"{c}\"/>");
        }
        x.push_str("</vertices>\n<triangles>\n");
        for (_, [a, b, c]) in triangles(item.mesh) {
            let _ = writeln!(x, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>");
        }
        x.push_str("</triangles>\n</mesh>\n</object>\n");
    }
    x.push_str("</resources>\n<build>\n");
    for (i, pose) in poses.iter().enumerate() {
        let _ = write!(x, "<item objectid=\"{}\" transform=\"", i + 2);
        // 3MF multiplies row vectors: each row here is the image of an axis.
        for (n, (column, row)) in (0..4).flat_map(|c| (0..3).map(move |r| (c, r))).enumerate() {
            let space = if n == 0 { "" } else { " " };
            let _ = write!(x, "{space}{}", pose.0[row][column]);
        }
        x.push_str("\"/>\n");
    }
    x.push_str("</build>\n</model>\n");
    x
}

fn escape(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_control() || c >= '\u{fffe}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    quick_xml::escape::escape(s.as_str()).into_owned()
}
