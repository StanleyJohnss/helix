//! Conditional formats resolved into cell styles.
use helix_documents::{cells, open};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn book() -> &'static Path {
    Path::new("/tmp/formats.xlsx")
}

/// Rows 1..=500: A counts up, B repeats names, C holds -1 or 1.
fn fixture() -> Vec<u8> {
    let data: String = (1..=500)
        .map(|r| {
            let name = ["ink", "pen", "ink"].get(r - 1).copied().unwrap_or("x");
            let name = if r > 3 { format!("x{r}") } else { name.into() };
            format!(
                "<row r=\"{r}\"><c r=\"A{r}\" s=\"1\"><v>{r}</v></c><c r=\"B{r}\" t=\"inlineStr\"><is><t>{name}</t></is></c><c r=\"C{r}\"><v>{}</v></c></row>",
                if r % 2 == 0 { -1 } else { 1 }
            )
        })
        .collect();
    let block = |range: &str, rules: &str| {
        format!("<conditionalFormatting sqref=\"{range}\">{rules}</conditionalFormatting>")
    };
    let formats = [
        block(
            "A1:A500",
            "<cfRule type=\"colorScale\" priority=\"3\"><colorScale><cfvo type=\"min\"/><cfvo type=\"max\"/><color rgb=\"FFFFFFFF\"/><color rgb=\"FF000000\"/></colorScale></cfRule>\
<cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"between\"><formula>2</formula><formula>$E$1</formula></cfRule>",
        ),
        block(
            "B1:B500",
            "<cfRule type=\"duplicateValues\" dxfId=\"1\" priority=\"2\"/>\
<cfRule type=\"containsText\" dxfId=\"0\" priority=\"4\" operator=\"containsText\" text=\"pen\"><formula>NOT(ISERROR(SEARCH(\"pen\",B1)))</formula></cfRule>",
        ),
        // Reaches another column, and past the cells with values.
        block(
            "D1:D500",
            "<cfRule type=\"expression\" dxfId=\"1\" priority=\"5\"><formula>AND($C1&lt;0,A1&gt;496)</formula></cfRule>",
        ),
        block(
            "C1:C500",
            "<cfRule type=\"top10\" dxfId=\"0\" priority=\"6\" rank=\"1\" bottom=\"1\"/>",
        ),
    ]
    .concat();
    let styles = format!(
        "<styleSheet xmlns=\"{MAIN}\"><fonts><font/><font><i/></font></fonts><cellXfs><xf/><xf fontId=\"1\"/></cellXfs><dxfs><dxf><font><b/><color rgb=\"FF9C0006\"/></font><fill><patternFill><bgColor rgb=\"FFFFC7CE\"/></patternFill></fill></dxf><dxf><fill><patternFill><bgColor rgb=\"FF00FF00\"/></patternFill></fill></dxf></dxfs></styleSheet>"
    );
    let rels = |list: &[(&str, &str, &str)]| {
        let inner: String = list
            .iter()
            .map(|(id, kind, target)| {
                format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>")
            })
            .collect();
        format!("<Relationships xmlns=\"x\">{inner}</Relationships>")
    };
    let parts = [
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "xl/workbook.xml")])),
        (
            "xl/workbook.xml",
            format!("<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"A\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[("rId1", "worksheet", "sheet1.xml"), ("rId2", "styles", "styles.xml")]),
        ),
        ("xl/styles.xml", styles),
        (
            "xl/sheet1.xml",
            format!("<worksheet xmlns=\"{MAIN}\"><sheetData>{data}<row r=\"501\"><c r=\"E501\"><v>0</v></c></row></sheetData>{formats}</worksheet>")
                .replacen("</row>", "<c r=\"E1\"><v>3</v></c></row>", 1),
        ),
    ];
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in parts {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn look(model: &Value, cells: &Value, at: &str) -> Value {
    match cells[at]["s"].as_u64() {
        Some(i) => model["styles"][i as usize].clone(),
        None => Value::Null,
    }
}

#[test]
fn rules_become_cell_styles_in_every_window() {
    let bytes = fixture();
    let model = open(book(), &bytes).unwrap().model;
    let head = &model["sheets"][0]["cells"];
    let red = |italic: bool| {
        let mut look = json!({"b": true, "color": "#9c0006", "fill": "#ffc7ce"});
        if italic {
            look["i"] = json!(true);
        }
        look
    };
    // The stronger rule wins the fill, and the cell keeps its own font.
    assert_eq!(look(&model, head, "A2"), red(true));
    assert_eq!(look(&model, head, "A3"), red(true));
    assert_eq!(
        look(&model, head, "A1"),
        json!({"i": true, "fill": "#ffffff"})
    );
    assert_eq!(look(&model, head, "B1"), json!({"fill": "#00ff00"}));
    assert_eq!(look(&model, head, "B3"), json!({"fill": "#00ff00"}));
    assert_eq!(look(&model, head, "B2"), red(false));
    assert_eq!(look(&model, head, "B4"), Value::Null);
    assert_eq!(look(&model, head, "C2"), red(false));
    assert_eq!(look(&model, head, "C1"), Value::Null);
    assert_eq!(look(&model, head, "D2"), Value::Null);

    // Rows beyond the first window use the same list of styles.
    let window = cells(book(), &bytes, "A", 401, 500).unwrap();
    let rows = &window["cells"];
    assert_eq!(
        look(&model, rows, "A500"),
        json!({"i": true, "fill": "#000000"})
    );
    assert_eq!(look(&model, rows, "D498"), json!({"fill": "#00ff00"}));
    assert_eq!(look(&model, rows, "D497"), Value::Null);
    assert_eq!(look(&model, rows, "D500"), json!({"fill": "#00ff00"}));
    assert_eq!(rows["D500"]["text"], "");
}
