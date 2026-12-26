//! Inserting and deleting whole rows and columns.
use helix_documents::{Change, create, edit, open};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    path::Path,
};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn book() -> &'static Path {
    Path::new("/tmp/moves.xlsx")
}

fn rels(list: &[(&str, &str, &str)]) -> String {
    let inner: String = list
        .iter()
        .map(|(id, kind, target)| {
            format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("<Relationships xmlns=\"x\">{inner}</Relationships>")
}

fn pack(parts: &[(&str, String)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn unpack(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).unwrap();
            let mut data = String::new();
            entry.read_to_string(&mut data).unwrap();
            (entry.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn text(at: &str, value: &str) -> String {
    format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{value}</t></is></c>")
}

fn number(at: &str, value: u32) -> String {
    format!("<c r=\"{at}\" s=\"0\"><v>{value}</v></c>")
}

fn formula(at: &str, f: &str, value: &str) -> String {
    format!("<c r=\"{at}\"><f>{f}</f><v>{value}</v></c>")
}

/// A table at A1:C5, merges, formats, a chart, comments and a second sheet
/// that reads the first.
fn fixture() -> Vec<u8> {
    let row = |n: u32, cells: Vec<String>| format!("<row r=\"{n}\">{}</row>", cells.concat());
    let data = [
        row(
            1,
            vec![text("A1", "Item"), text("B1", "Qty"), text("C1", "Price")],
        ),
        row(
            2,
            vec![
                text("A2", "ink"),
                number("B2", 1),
                number("C2", 10),
                "<c r=\"E2\"><f t=\"shared\" ref=\"E2:E4\" si=\"0\">B2*$C$2</f><v>10</v></c>"
                    .into(),
            ],
        ),
        row(
            3,
            vec![
                text("A3", "pen"),
                number("B3", 2),
                number("C3", 20),
                "<c r=\"E3\"><f t=\"shared\" si=\"0\"/><v>20</v></c>".into(),
            ],
        ),
        row(
            4,
            vec![
                text("A4", "pad"),
                number("B4", 3),
                number("C4", 30),
                "<c r=\"E4\"><f t=\"shared\" si=\"0\"/><v>30</v></c>".into(),
            ],
        ),
        row(
            5,
            vec![text("A5", "cap"), number("B5", 4), number("C5", 40)],
        ),
        row(
            7,
            vec![
                formula("B7", "SUM(B2:B5)", "10"),
                formula("C7", "SUM(Sales[Price])", "100"),
                formula("D7", "B3+C5", "42"),
                formula("E7", "SUM(B:B)", "20"),
                formula("F7", "CUBEVALUE(B2:B5)", "5"),
                formula("H7", "CUBEVALUE(B9)", "6"),
                formula("G7", "Total*2", "20"),
            ],
        ),
    ]
    .concat();
    let after = "<mergeCells count=\"2\"><mergeCell ref=\"A9:C9\"/><mergeCell ref=\"E9:E10\"/></mergeCells>\
<conditionalFormatting sqref=\"B2:B5\"><cfRule type=\"expression\" priority=\"1\"><formula>B2&gt;$C$2</formula></cfRule></conditionalFormatting>\
<dataValidations count=\"1\"><dataValidation type=\"list\" sqref=\"D2:D5 D9\"><formula1>$A$2:$A$5</formula1></dataValidation></dataValidations>\
<hyperlinks><hyperlink ref=\"A3\" location=\"Data!B7\"/></hyperlinks>\
<drawing r:id=\"rId2\"/><tableParts count=\"1\"><tablePart r:id=\"rId1\"/></tableParts>";
    let sheet = |before: &str, data: &str, after: &str| {
        format!(
            "<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\">{before}<sheetData>{data}</sheetData>{after}</worksheet>"
        )
    };
    let anchor = |tag: &str, col: u32, row: u32| {
        format!(
            "<xdr:{tag}><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{tag}>"
        )
    };
    pack(&[
        ("[Content_Types].xml", "<Types xmlns=\"x\"><Override PartName=\"/xl/comments1.xml\" ContentType=\"c\"/></Types>".into()),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", format!("<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"Other\" sheetId=\"2\" r:id=\"rId2\"/></sheets><definedNames><definedName name=\"Total\">Data!$B$7</definedName><definedName name=\"_xlnm.Print_Area\" localSheetId=\"0\">Data!$A$1:$G$10</definedName></definedNames></workbook>")),
        ("xl/_rels/workbook.xml.rels", rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "worksheet", "worksheets/sheet2.xml")])),
        ("xl/worksheets/sheet1.xml", sheet(
            "<dimension ref=\"A1:G10\"/><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" state=\"frozen\"/><selection activeCell=\"B4\" sqref=\"B4\"/></sheetView></sheetViews><cols><col min=\"2\" max=\"3\" width=\"20\" customWidth=\"1\"/><col min=\"6\" max=\"6\" width=\"5\" customWidth=\"1\"/></cols>",
            &data, after)),
        ("xl/worksheets/_rels/sheet1.xml.rels", rels(&[("rId1", "table", "../tables/table1.xml"), ("rId2", "drawing", "../drawings/drawing1.xml"), ("rId3", "comments", "../comments1.xml")])),
        ("xl/worksheets/sheet2.xml", sheet("", &row(1, vec![
            formula("A1", "Data!C5+1", "41"),
            formula("B1", "SUM(Data!B2:B5)", "10"),
        ]), "")),
        ("xl/comments1.xml", format!("<comments xmlns=\"{MAIN}\"><authors><author>a</author></authors><commentList><comment ref=\"C3\" authorId=\"0\"><text><t>why</t></text></comment></commentList></comments>")),
        ("xl/tables/table1.xml", format!("<table xmlns=\"{MAIN}\" id=\"1\" name=\"Sales\" displayName=\"Sales\" ref=\"A1:C5\"><autoFilter ref=\"A1:C5\"/><tableColumns count=\"3\"><tableColumn id=\"1\" name=\"Item\"/><tableColumn id=\"2\" name=\"Qty\"/><tableColumn id=\"3\" name=\"Price\"/></tableColumns></table>")),
        ("xl/drawings/drawing1.xml", format!("<xdr:wsDr xmlns:xdr=\"x\" xmlns:c=\"c\" xmlns:r=\"r\"><xdr:twoCellAnchor>{}{}<xdr:graphicFrame><c:chart r:id=\"rId1\"/></xdr:graphicFrame></xdr:twoCellAnchor></xdr:wsDr>", anchor("from", 7, 2), anchor("to", 9, 8))),
        ("xl/drawings/_rels/drawing1.xml.rels", rels(&[("rId1", "chart", "../charts/chart1.xml")])),
        ("xl/charts/chart1.xml", "<c:chartSpace xmlns:c=\"c\"><c:chart><c:plotArea><c:barChart><c:ser><c:cat><c:strRef><c:f>Data!$A$2:$A$5</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$5</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>".into()),
    ])
}

fn changes(list: Value) -> Vec<Change> {
    serde_json::from_value(list).unwrap()
}

fn apply(list: Value) -> Vec<u8> {
    edit(book(), &fixture(), &changes(list)).unwrap()
}

fn refused(list: Value) -> String {
    format!(
        "{:#}",
        edit(book(), &fixture(), &changes(list)).unwrap_err()
    )
}

fn model(bytes: &[u8]) -> Value {
    open(book(), bytes).unwrap().model
}

/// (formula, shown value) of a cell.
fn cell(model: &Value, sheet: usize, at: &str) -> (String, String) {
    let cell = &model["sheets"][sheet]["cells"][at];
    let shown = if cell["stale"] == true {
        "STALE"
    } else {
        cell["text"].as_str().unwrap_or("")
    };
    (
        cell["f"].as_str().unwrap_or("").to_owned(),
        shown.to_owned(),
    )
}

fn pair(f: &str, shown: &str) -> (String, String) {
    (f.to_owned(), shown.to_owned())
}

fn has(parts: &BTreeMap<String, String>, part: &str, pieces: &[&str]) {
    for piece in pieces {
        assert!(parts[part].contains(piece), "{piece}\n{}", parts[part]);
    }
}

#[test]
fn deleting_rows_moves_everything_along() {
    let out = apply(json!([{"at": "cells=Data!3:4", "delete": true}]));
    let model = model(&out);
    assert_eq!(cell(&model, 0, "B5"), pair("=SUM(B2:B3)", "5"));
    assert_eq!(cell(&model, 0, "C5"), pair("=SUM(Sales[Price])", "50"));
    assert_eq!(cell(&model, 0, "D5"), pair("=#REF!+C3", "#REF!"));
    assert_eq!(cell(&model, 0, "E5"), pair("=SUM(B:B)", "10"));
    assert_eq!(cell(&model, 0, "F5"), pair("=CUBEVALUE(B2:B3)", "STALE"));
    assert_eq!(cell(&model, 0, "H5"), pair("=CUBEVALUE(B7)", "6"));
    assert_eq!(cell(&model, 0, "G5"), pair("=Total*2", "10"));
    assert_eq!(cell(&model, 0, "E2"), pair("=B2*$C$2", "10"));
    assert_eq!(cell(&model, 1, "A1"), pair("=Data!C3+1", "41"));
    assert_eq!(cell(&model, 1, "B1"), pair("=SUM(Data!B2:B3)", "5"));
    let data = &model["sheets"][0];
    assert_eq!(data["merges"], json!(["A7:C7", "E7:E8"]));
    let parts = unpack(&out);
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &[
            "<dimension ref=\"A1:G8\"/>",
            "<conditionalFormatting sqref=\"B2:B3\">",
            "<formula>B2&gt;$C$2</formula>",
            "sqref=\"D2:D3 D7\"",
            "<formula1>$A$2:$A$3</formula1>",
        ],
    );
    assert!(!parts["xl/worksheets/sheet1.xml"].contains("hyperlink ref"));
    has(
        &parts,
        "xl/tables/table1.xml",
        &["ref=\"A1:C3\"", "<autoFilter ref=\"A1:C3\"/>"],
    );
    has(
        &parts,
        "xl/charts/chart1.xml",
        &["Data!$A$2:$A$3", "Data!$B$2:$B$3"],
    );
    has(
        &parts,
        "xl/workbook.xml",
        &["Data!$B$5<", "Data!$A$1:$G$8<", "fullCalcOnLoad"],
    );
    has(
        &parts,
        "xl/drawings/drawing1.xml",
        &["<xdr:row>2</xdr:row>", "<xdr:row>6</xdr:row>"],
    );
    // The only comment went with its row.
    assert!(!parts.contains_key("xl/comments1.xml"));
    assert!(!parts["[Content_Types].xml"].contains("comments1"));
    assert!(!parts["xl/worksheets/_rels/sheet1.xml.rels"].contains("comments1"));
}

#[test]
fn inserting_rows_widens_ranges_and_shifts_the_rest() {
    let out = apply(json!([{"at": "cells=Data!3:3", "insert": "after"},
                           {"at": "cells=Data!1:1", "insert": "before"}]));
    let model = model(&out);
    // One row above everything, one between the third and fourth.
    assert_eq!(cell(&model, 0, "B9"), pair("=SUM(B3:B7)", "10"));
    assert_eq!(cell(&model, 0, "D9"), pair("=B4+C7", "42"));
    assert_eq!(cell(&model, 0, "E3"), pair("=B3*$C$3", "10"));
    assert_eq!(cell(&model, 0, "E6"), pair("=B6*$C$3", "30"));
    assert_eq!(cell(&model, 1, "A1"), pair("=Data!C7+1", "41"));
    assert_eq!(model["sheets"][0]["merges"], json!(["A11:C11", "E11:E12"]));
    let parts = unpack(&out);
    has(&parts, "xl/tables/table1.xml", &["ref=\"A2:C7\""]);
    has(&parts, "xl/comments1.xml", &["ref=\"C4\""]);
    has(&parts, "xl/charts/chart1.xml", &["Data!$B$3:$B$7"]);
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &["ySplit=\"2\"", "topLeftCell=\"A3\"", "activeCell=\"B6\""],
    );
}

#[test]
fn columns_move_widths_tables_and_references() {
    let out = apply(json!([{"at": "cells=Data!B:B", "delete": true}]));
    let parts = unpack(&out);
    let shown = model(&out);
    assert_eq!(cell(&shown, 0, "A7"), pair("", ""));
    assert_eq!(cell(&shown, 0, "B7"), pair("=SUM(Sales[Price])", "100"));
    assert_eq!(cell(&shown, 0, "C7"), pair("=#REF!+B5", "#REF!"));
    assert_eq!(cell(&shown, 0, "D2"), pair("=#REF!*$B$2", "#REF!"));
    assert_eq!(cell(&shown, 1, "B1"), pair("=SUM(Data!#REF!)", "#REF!"));
    has(
        &parts,
        "xl/tables/table1.xml",
        &[
            "ref=\"A1:B5\"",
            "<tableColumns count=\"2\">",
            "name=\"Price\"",
        ],
    );
    assert!(!parts["xl/tables/table1.xml"].contains("Qty"));
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &[
            "<col min=\"2\" max=\"2\"",
            "<col min=\"5\" max=\"5\"",
            "<mergeCell ref=\"A9:B9\"/>",
        ],
    );

    let out = apply(json!([{"at": "cells=Data!C:D", "insert": "before"}]));
    let shown = model(&out);
    let parts = unpack(&out);
    // New table columns get names, and header cells to match.
    assert_eq!(cell(&shown, 0, "C1"), pair("", "Column1"));
    assert_eq!(cell(&shown, 0, "D1"), pair("", "Column2"));
    assert_eq!(cell(&shown, 0, "E7"), pair("=SUM(Sales[Price])", "100"));
    assert_eq!(cell(&shown, 0, "F7"), pair("=B3+E5", "42"));
    has(
        &parts,
        "xl/tables/table1.xml",
        &[
            "ref=\"A1:E5\"",
            "<tableColumns count=\"5\">",
            "name=\"Column2\"",
        ],
    );
    has(
        &parts,
        "xl/worksheets/sheet1.xml",
        &["<col min=\"2\" max=\"5\""],
    );
}

#[test]
fn what_cannot_be_moved_is_refused() {
    for (list, expected) in [
        (
            json!([{"at": "cells=Data!1:1", "delete": true}]),
            "header row",
        ),
        (
            json!([{"at": "cells=Data!2:5", "delete": true}]),
            "every data row",
        ),
        (
            json!([{"at": "cells=Data!1:5", "delete": true}]),
            "whole table",
        ),
        (
            json!([{"at": "cells=Data!B2", "insert": "after"}]),
            "whole rows",
        ),
        (
            json!([{"at": "cells=Data!2:2", "insert": "below"}]),
            "before",
        ),
        (
            json!([{"at": "cells=Data!2:3", "delete": true}, {"at": "cells=Data!3:3", "delete": true}]),
            "same rows",
        ),
        (
            json!([{"at": "cells=Data!2:2", "insert": "before", "text": "x"}]),
            "on their own",
        ),
    ] {
        let error = refused(list.clone());
        assert!(error.contains(expected), "{list}: {error}");
    }
}

#[test]
fn moves_and_writes_share_one_edit() {
    let out = apply(json!([{"at": "cells=Data!2:2", "delete": true},
                           {"at": "cells=Data!B5", "value": 100}]));
    assert_eq!(cell(&model(&out), 0, "B6"), pair("=SUM(B2:B4)", "105"));
}

#[test]
fn array_formulas_and_created_workbooks() {
    let content = json!({"sheets": [{"name": "A", "rows": [[1], [2], ["=SUM(A1:A2)"]]}]});
    let bytes = create(book(), &content, &|_| anyhow::bail!("none")).unwrap();
    let out = edit(
        book(),
        &bytes,
        &changes(json!([{"at": "cells=A!2:2", "insert": "before"}])),
    )
    .unwrap();
    assert_eq!(cell(&model(&out), 0, "A4"), pair("=SUM(A1:A3)", "3"));
    let csv = Path::new("a.csv");
    let run = |bytes: &[u8], list: Value| edit(csv, bytes, &changes(list)).unwrap();
    let source = b"a,\"b,c\",d\r\n1,2,3\r\n4\r\n";
    assert_eq!(
        run(source, json!([{"at": "cells=a!1:1", "delete": true}])),
        b"1,2,3\r\n4\r\n"
    );
    assert_eq!(
        run(
            source,
            json!([{"at": "cells=a!2:2", "insert": "before"}, {"at": "cells=a!A3", "value": 5}])
        ),
        b"a,\"b,c\",d\r\n,,\r\n1,2,3\r\n5\r\n"
    );
    assert_eq!(
        run(source, json!([{"at": "cells=a!B:B", "delete": true}])),
        b"a,d\r\n1,3\r\n4\r\n"
    );
    assert_eq!(
        run(source, json!([{"at": "cells=a!A:A", "insert": "after"}])),
        b"a,,\"b,c\",d\r\n1,,2,3\r\n4\r\n"
    );
    assert_eq!(
        run(source, json!([{"at": "cells=a!A:C", "delete": true}])),
        b"\r\n\r\n\r\n"
    );
}
