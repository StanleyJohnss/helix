//! Cases found by review: rules, table columns, links and panes under inserts
//! and deletes, the text budget and attribute escaping.
use helix_documents::{Change, edit, open};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    path::Path,
};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn book() -> &'static Path {
    Path::new("/tmp/review.xlsx")
}

fn rels(list: &[(&str, &str, &str)]) -> String {
    let inner: String = list
        .iter()
        .map(|(id, kind, target)| {
            let mode = if target.starts_with("http") {
                " TargetMode=\"External\""
            } else {
                ""
            };
            format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"{mode}/>")
        })
        .collect();
    format!("<Relationships xmlns=\"x\">{inner}</Relationships>")
}

fn sheet(before: &str, data: &str, after: &str) -> String {
    format!(
        "<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\">{before}<sheetData>{data}</sheetData>{after}</worksheet>"
    )
}

/// Sheets `Data` and `Other`, with any further parts.
fn workbook(data: String, other: String, extra: &[(&str, String)]) -> Vec<u8> {
    let mut parts = vec![
        (
            "_rels/.rels",
            rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"Other\" sheetId=\"2\" r:id=\"rId2\"/></sheets></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("rId1", "worksheet", "worksheets/sheet1.xml"),
                ("rId2", "worksheet", "worksheets/sheet2.xml"),
            ]),
        ),
        ("xl/worksheets/sheet1.xml", data),
        ("xl/worksheets/sheet2.xml", other),
    ];
    parts.extend(extra.iter().cloned());
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn apply(bytes: &[u8], list: Value) -> BTreeMap<String, String> {
    let changes: Vec<Change> = serde_json::from_value(list).unwrap();
    let out = edit(book(), bytes, &changes).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(out)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).unwrap();
            let mut data = String::new();
            entry.read_to_string(&mut data).unwrap();
            (entry.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn has(parts: &BTreeMap<String, String>, part: &str, pieces: &[&str]) {
    for piece in pieces {
        assert!(parts[part].contains(piece), "{piece}\n{}", parts[part]);
    }
}

fn rules(range: &str, formula: &str) -> Vec<u8> {
    let after = format!(
        "<conditionalFormatting sqref=\"{range}\"><cfRule type=\"expression\" priority=\"1\" dxfId=\"0\"><formula>{formula}</formula></cfRule></conditionalFormatting><dataValidations count=\"1\"><dataValidation type=\"custom\" sqref=\"{range}\"><formula1>{formula}</formula1></dataValidation></dataValidations>"
    );
    workbook(sheet("", "", &after), sheet("", "", ""), &[])
}

#[test]
fn rules_keep_their_relative_offsets() {
    let previous = "$A2&lt;&gt;$A1";
    for (range, formula, change, new_range, new_formula) in [
        (
            "A2:A6",
            previous,
            json!({"at": "cells=Data!2:2", "insert": "before"}),
            "A3:A7",
            "$A3&lt;&gt;$A2",
        ),
        (
            "A2:A6",
            previous,
            json!({"at": "cells=Data!2:2", "delete": true}),
            "A2:A5",
            previous,
        ),
        (
            "A2:A6",
            previous,
            json!({"at": "cells=Data!4:4", "delete": true}),
            "A2:A5",
            previous,
        ),
        (
            "A2:A6",
            previous,
            json!({"at": "cells=Data!4:4", "insert": "before"}),
            "A2:A7",
            previous,
        ),
        // The row above the first is written from the bottom, as Excel does.
        (
            "A2:A6",
            previous,
            json!({"at": "cells=Data!1:1", "delete": true}),
            "A1:A5",
            "$A1&lt;&gt;$A1048576",
        ),
        // Cells that move while the range stays are followed.
        (
            "B2:B6",
            "B2&gt;D10",
            json!({"at": "cells=Data!8:8", "insert": "before"}),
            "B2:B6",
            "B2&gt;D11",
        ),
        (
            "B2:B6",
            "B2&gt;$D$2+Other!A2",
            json!({"at": "cells=Data!2:2", "insert": "before"}),
            "B3:B7",
            "B3&gt;$D$3+Other!A2",
        ),
        (
            "B2:B4",
            "COUNTIF($A$5:$A$10,B2)&gt;0",
            json!({"at": "cells=Data!5:10", "delete": true}),
            "B2:B4",
            "COUNTIF(#REF!,B2)&gt;0",
        ),
        (
            "B2:B4",
            "COUNTIF($A$5:$A$10,B2)&gt;0",
            json!({"at": "cells=Data!8:12", "delete": true}),
            "B2:B4",
            "COUNTIF($A$5:$A$7,B2)&gt;0",
        ),
        (
            "B2:D2",
            "B2&gt;A2",
            json!({"at": "cells=Data!B:B", "insert": "before"}),
            "C2:E2",
            "C2&gt;B2",
        ),
    ] {
        let parts = apply(&rules(range, formula), json!([change]));
        has(
            &parts,
            "xl/worksheets/sheet1.xml",
            &[
                &format!("<conditionalFormatting sqref=\"{new_range}\">"),
                &format!("<formula>{new_formula}</formula>"),
                &format!("<formula1>{new_formula}</formula1>"),
            ],
        );
    }
}

#[test]
fn table_column_formulas_move_with_their_columns() {
    let cell = |at: &str, t: &str| format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{t}</t></is></c>");
    let data = format!(
        "<row r=\"1\">{}{}{}</row><row r=\"2\"><c r=\"A2\"><v>2</v></c><c r=\"B2\"><v>3</v></c><c r=\"C2\"><f>T[[#This Row],[Qty]]*B2</f><v>6</v></c></row>",
        cell("A1", "Qty"),
        cell("B1", "Price"),
        cell("C1", "Sum")
    );
    let table = format!(
        "<table xmlns=\"{MAIN}\" id=\"1\" name=\"T\" displayName=\"T\" ref=\"A1:C2\"><tableColumns count=\"3\"><tableColumn id=\"1\" name=\"Qty\"/><tableColumn id=\"2\" name=\"Price\"/><tableColumn id=\"3\" name=\"Sum\"><calculatedColumnFormula>T[[#This Row],[Qty]]*B2</calculatedColumnFormula></tableColumn></tableColumns></table>"
    );
    let bytes = workbook(
        sheet(
            "",
            &data,
            "<tableParts count=\"1\"><tablePart r:id=\"rId1\"/></tableParts>",
        ),
        sheet("", "", ""),
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                rels(&[("rId1", "table", "../tables/table1.xml")]),
            ),
            ("xl/tables/table1.xml", table),
        ],
    );
    let parts = apply(
        &bytes,
        json!([{"at": "cells=Data!B:B", "insert": "before"}]),
    );
    has(
        &parts,
        "xl/tables/table1.xml",
        &[">T[[#This Row],[Qty]]*C2<", "count=\"4\""],
    );
    let parts = apply(&bytes, json!([{"at": "cells=Data!A:A", "delete": true}]));
    has(
        &parts,
        "xl/tables/table1.xml",
        &[">#REF!*A2<", "count=\"2\""],
    );
}

#[test]
fn linked_shapes_and_controls_follow_on_every_sheet() {
    let drawing = |link: &str| {
        format!(
            "<xdr:wsDr xmlns:xdr=\"x\"><xdr:twoCellAnchor><xdr:from><xdr:col>5</xdr:col><xdr:row>5</xdr:row></xdr:from><xdr:to><xdr:col>6</xdr:col><xdr:row>6</xdr:row></xdr:to><xdr:sp textlink=\"{link}\"/></xdr:twoCellAnchor></xdr:wsDr>"
        )
    };
    let bytes = workbook(
        sheet("", "", "<drawing r:id=\"rId1\"/>"),
        sheet(
            "",
            "",
            "<drawing r:id=\"rId1\"/><legacyDrawing r:id=\"rId3\"/><controls><control shapeId=\"1\" r:id=\"rId2\"><controlPr linkedCell=\"Data!B2\" listFillRange=\"Data!A1:A3\"/></control></controls>",
        ),
        &[
            ("xl/worksheets/_rels/sheet1.xml.rels", rels(&[("rId1", "drawing", "../drawings/drawing1.xml")])),
            (
                "xl/worksheets/_rels/sheet2.xml.rels",
                rels(&[
                    ("rId1", "drawing", "../drawings/drawing2.xml"),
                    ("rId2", "ctrlProp", "../ctrlProps/ctrlProp1.xml"),
                    ("rId3", "vmlDrawing", "../drawings/vmlDrawing1.vml"),
                ]),
            ),
            ("xl/drawings/drawing1.xml", drawing("$C$2")),
            ("xl/drawings/drawing2.xml", drawing("Data!$C$2")),
            ("xl/ctrlProps/ctrlProp1.xml", format!("<formControlPr xmlns=\"{MAIN}\" objectType=\"Drop\" fmlaLink=\"Data!$B$2\" fmlaRange=\"Data!$A$1:$A$3\"/>")),
            ("xl/drawings/vmlDrawing1.vml", "<xml><v:shape id=\"a\"><x:ClientData><x:FmlaLink>Data!$B$2</x:FmlaLink><x:FmlaRange>Data!$A$1:$A$3</x:FmlaRange></x:ClientData></v:shape></xml>".into()),
        ],
    );
    let parts = apply(
        &bytes,
        json!([{"at": "cells=Data!1:1", "insert": "before"}]),
    );
    has(
        &parts,
        "xl/drawings/drawing1.xml",
        &["textlink=\"$C$3\"", "<xdr:row>6</xdr:row>"],
    );
    has(
        &parts,
        "xl/drawings/drawing2.xml",
        &["textlink=\"Data!$C$3\"", "<xdr:row>5</xdr:row>"],
    );
    has(
        &parts,
        "xl/ctrlProps/ctrlProp1.xml",
        &["fmlaLink=\"Data!$B$3\"", "fmlaRange=\"Data!$A$2:$A$4\""],
    );
    has(
        &parts,
        "xl/worksheets/sheet2.xml",
        &["linkedCell=\"Data!B3\"", "listFillRange=\"Data!A2:A4\""],
    );
    has(
        &parts,
        "xl/drawings/vmlDrawing1.vml",
        &[">Data!$B$3<", ">Data!$A$2:$A$4<"],
    );
}

#[test]
fn external_hyperlinks_keep_their_fragment_and_newlines_survive() {
    let after = "<dataValidations count=\"1\"><dataValidation type=\"whole\" sqref=\"A5\" prompt=\"one&#10;two&#9;three\"><formula1>1</formula1></dataValidation></dataValidations><hyperlinks><hyperlink ref=\"D9\" r:id=\"rId1\" location=\"L10\"/></hyperlinks>";
    let bytes = workbook(
        sheet("", "", after),
        sheet("", "", ""),
        &[(
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[("rId1", "hyperlink", "https://example.com/a")]),
        )],
    );
    let parts = apply(
        &bytes,
        json!([{"at": "cells=Data!1:1", "insert": "before"}]),
    );
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &[
            "ref=\"D10\"",
            "location=\"L10\"",
            "prompt=\"one&#10;two&#9;three\"",
        ],
    );
}

#[test]
fn losing_frozen_panes_leaves_a_valid_view() {
    let view = |pane: &str, selections: &str| {
        workbook(
            sheet(
                &format!(
                    "<sheetViews><sheetView workbookViewId=\"0\">{pane}{selections}</sheetView></sheetViews>"
                ),
                "",
                "",
            ),
            sheet("", "", ""),
            &[],
        )
    };
    let one = view(
        "<pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/>",
        "<selection pane=\"bottomLeft\" activeCell=\"A3\" sqref=\"A3\"/>",
    );
    let parts = apply(&one, json!([{"at": "cells=Data!1:1", "delete": true}]));
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &["<selection activeCell=\"A2\" sqref=\"A2\"/>"],
    );
    assert!(!parts["xl/worksheets/sheet1.xml"].contains("pane"));

    let both = view(
        "<pane xSplit=\"1\" ySplit=\"1\" topLeftCell=\"B2\" activePane=\"bottomRight\" state=\"frozen\"/>",
        "<selection pane=\"topRight\" activeCell=\"B1\" sqref=\"B1\"/><selection pane=\"bottomLeft\" activeCell=\"A2\" sqref=\"A2\"/><selection pane=\"bottomRight\" activeCell=\"C3\" sqref=\"C3\"/>",
    );
    for (change, pane, gone) in [
        (
            json!({"at": "cells=Data!A:A", "delete": true}),
            "bottomLeft",
            "xSplit",
        ),
        (
            json!({"at": "cells=Data!1:1", "delete": true}),
            "topRight",
            "ySplit",
        ),
    ] {
        let parts = apply(&both, json!([change]));
        let text = &parts["xl/worksheets/sheet1.xml"];
        has(
            &parts,
            "xl/worksheets/sheet1.xml",
            &[
                &format!("activePane=\"{pane}\""),
                &format!("<selection pane=\"{pane}\""),
            ],
        );
        assert_eq!(text.matches("<selection").count(), 1, "{text}");
        assert!(!text.contains(gone), "{text}");
    }
}

#[test]
fn long_texts_are_bounded_in_total() {
    let data: String = (1..=20_000)
        .map(|r| format!("<row r=\"{r}\"><c r=\"A{r}\"><f>REPT(\"x\",32767)</f></c></row>"))
        .collect();
    let bytes = workbook(sheet("", &data, ""), sheet("", "", ""), &[]);
    let model = open(book(), &bytes).unwrap().model;
    assert_eq!(
        model["sheets"][0]["cells"]["A1"]["text"]
            .as_str()
            .unwrap()
            .len(),
        32_767
    );
    let last = helix_documents::cells(book(), &bytes, "Data", 20_000, 20_000).unwrap();
    assert_eq!(last["cells"]["A20000"]["stale"], true);
}

#[test]
fn an_anchor_inside_another_moves_once() {
    let from =
        |row: u32| format!("<xdr:from><xdr:col>5</xdr:col><xdr:row>{row}</xdr:row></xdr:from>");
    let drawing = format!(
        "<xdr:wsDr xmlns:xdr=\"x\"><xdr:oneCellAnchor>{}<xdr:oneCellAnchor>{}</xdr:oneCellAnchor></xdr:oneCellAnchor></xdr:wsDr>",
        from(5),
        from(7)
    );
    let bytes = workbook(
        sheet("", "", "<drawing r:id=\"rId1\"/>"),
        sheet("", "", ""),
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                rels(&[("rId1", "drawing", "../drawings/drawing1.xml")]),
            ),
            ("xl/drawings/drawing1.xml", drawing),
        ],
    );
    let parts = apply(
        &bytes,
        json!([{"at": "cells=Data!3:3", "insert": "before"}]),
    );
    let moved = ["<xdr:row>6</xdr:row>", "<xdr:row>8</xdr:row>"];
    has(&parts, "xl/drawings/drawing1.xml", &moved);
}

#[test]
fn a_table_without_free_column_ids_is_refused() {
    let table = format!(
        "<table xmlns=\"{MAIN}\" id=\"1\" name=\"T\" displayName=\"T\" ref=\"A1:B2\"><tableColumns count=\"2\"><tableColumn id=\"1\" name=\"Qty\"/><tableColumn id=\"{}\" name=\"Price\"/></tableColumns></table>",
        u32::MAX
    );
    let bytes = workbook(
        sheet(
            "",
            "",
            "<tableParts count=\"1\"><tablePart r:id=\"rId1\"/></tableParts>",
        ),
        sheet("", "", ""),
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                rels(&[("rId1", "table", "../tables/table1.xml")]),
            ),
            ("xl/tables/table1.xml", table),
        ],
    );
    let column: Vec<Change> =
        serde_json::from_value(json!([{"at": "cells=Data!B:B", "insert": "before"}])).unwrap();
    let error = edit(book(), &bytes, &column).unwrap_err().to_string();
    assert!(error.contains("no free column IDs"), "{error}");
}
