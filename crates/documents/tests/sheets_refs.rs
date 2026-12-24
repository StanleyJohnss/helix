//! Structured table references, INDIRECT and OFFSET.
use helix_documents::{Change, edit, open};
use serde_json::{Value, json};
use std::{io::Write, path::Path};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn book() -> &'static Path {
    Path::new("/tmp/refs.xlsx")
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

fn formula(at: &str, text: &str, value: &str) -> String {
    let text = text.replace('&', "&amp;").replace('"', "&quot;");
    format!("<c r=\"{at}\"><f>{text}</f><v>{value}</v></c>")
}

fn word(at: &str, text: &str) -> String {
    format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{text}</t></is></c>")
}

fn number(at: &str, value: u32) -> String {
    format!("<c r=\"{at}\"><v>{value}</v></c>")
}

/// A table `Sales` at A1:C5 with a totals row, and formulas beside it.
fn fixture() -> Vec<u8> {
    let price = |r: u32, value: &str| {
        let text = "Sales[[#This Row],[Qty]]*Sales[[#This Row],[Unit price]]";
        formula(&format!("D{r}"), text, value)
    };
    let rows = [
        [
            word("A1", "Item"),
            word("B1", "Qty"),
            word("C1", "Unit price"),
            word("D1", "Total"),
            // Reaches a formula further down before it is calculated.
            formula("F1", "INDIRECT(\"F9\")", "60"),
        ]
        .concat(),
        [
            word("A2", "ink"),
            number("B2", 1),
            number("C2", 10),
            price(2, "10"),
            formula("F2", "SUM(Sales[Qty])", "6"),
            formula("G2", "COUNTA(Sales[#Headers])", "4"),
        ]
        .concat(),
        [
            word("A3", "pen"),
            number("B3", 2),
            number("C3", 20),
            price(3, "40"),
            formula("F3", "Sales[[#Totals],[Qty]]", "6"),
            "<c r=\"G3\" t=\"str\"><f>ROWS(Sales[#All])&amp;\"/\"&amp;ROWS(Sales)</f><v>5/3</v></c>".to_string(),
        ]
        .concat(),
        [
            word("A4", "pad"),
            number("B4", 3),
            number("C4", 30),
            price(4, "90"),
            formula("F4", "SUM(OFFSET(A1,1,1,3,2))", "66"),
            formula("G4", "SUM(Sales[[Qty]:[Unit price]])", "66"),
        ]
        .concat(),
        [
            word("A5", "Total"),
            formula("B5", "SUBTOTAL(109,Sales[Qty])", "6"),
            formula("D5", "SUBTOTAL(109,[Total])", "140"),
            formula("F5", "SUM(INDIRECT(\"Sales[Total]\"))", "140"),
            formula("G5", "INDIRECT(\"'Data'!B\"&(1+2))+OFFSET(B5,-1,0)", "5"),
        ]
        .concat(),
        formula("F6", "SUM(Grow)", "6"),
        formula("F7", "OFFSET(B2,2,0)", "3"),
        formula("F8", "INDIRECT(\"nowhere\")", "#REF!"),
        formula("F9", "SUM(OFFSET(B4,0,0,-3))*10", "60"),
    ];
    let data: String = rows
        .iter()
        .enumerate()
        .map(|(i, cells)| format!("<row r=\"{}\">{cells}</row>", i + 1))
        .collect();
    let parts = [
        ("[Content_Types].xml", "<Types xmlns=\"x\"/>".to_owned()),
        (
            "_rels/.rels",
            rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"rId1\"/></sheets><definedNames><definedName name=\"Grow\">OFFSET(Data!$B$2,0,0,COUNTA(Data!$A$2:$A$4),1)</definedName></definedNames></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                "<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheetData>{data}</sheetData><tableParts count=\"1\"><tablePart r:id=\"rId1\"/></tableParts></worksheet>"
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[("rId1", "table", "../tables/table1.xml")]),
        ),
        (
            "xl/tables/table1.xml",
            format!(
                "<table xmlns=\"{MAIN}\" id=\"1\" name=\"Sales\" displayName=\"Sales\" ref=\"A1:D5\" totalsRowCount=\"1\"><tableColumns count=\"4\"><tableColumn id=\"1\" name=\"Item\"/><tableColumn id=\"2\" name=\"Qty\"/><tableColumn id=\"3\" name=\"Unit price\"/><tableColumn id=\"4\" name=\"Total\"/></tableColumns></table>"
            ),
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

fn changes(list: Value) -> Vec<Change> {
    serde_json::from_value(list).unwrap()
}

fn apply(bytes: &[u8], list: Value) -> Vec<u8> {
    edit(book(), bytes, &changes(list)).unwrap()
}

fn shown(bytes: &[u8], cells: &[&str]) -> Vec<String> {
    let model = open(book(), bytes).unwrap().model;
    cells
        .iter()
        .map(|at| {
            let cell = &model["sheets"][0]["cells"][*at];
            if cell["stale"] == true {
                "STALE".into()
            } else {
                cell["text"].as_str().unwrap_or("").to_owned()
            }
        })
        .collect()
}

const WATCHED: [&str; 16] = [
    "F1", "F2", "G2", "F3", "G3", "F4", "G4", "B5", "D5", "F5", "G5", "F6", "F7", "F8", "F9", "D2",
];

#[test]
fn edits_recalculate_table_references_indirect_and_offset() {
    let out = apply(&fixture(), json!([{"at": "cells=Data!B2", "value": 5}]));
    assert_eq!(
        shown(&out, &WATCHED),
        [
            "100", "10", "4", "10", "5/3", "70", "70", "10", "180", "180", "5", "10", "3", "#REF!",
            "100", "50"
        ]
    );
    // An edit nothing refers to leaves all of them current.
    let again = apply(&out, json!([{"at": "cells=Data!J20", "value": "x"}]));
    assert_eq!(shown(&again, &WATCHED), shown(&out, &WATCHED));
    // What OFFSET reaches is only known while calculating.
    let moved = apply(&again, json!([{"at": "cells=Data!B4", "value": 7}]));
    assert_eq!(
        shown(&moved, &["F7", "F9", "F1", "F6"]),
        ["7", "140", "140", "14"]
    );
}

#[test]
fn column_references_are_typed_short_and_stored_in_full() {
    let out = apply(
        &fixture(),
        json!([{"at": "cells=Data!D3", "formula": "=[@Qty]*100"},
               {"at": "cells=Data!H1", "formula": "=SUM(Sales[@Qty])"},
               {"at": "cells=Data!H2", "formula": "=Sales[@[Unit price]]+1"}]),
    );
    let model = open(book(), &out).unwrap().model;
    let cells = &model["sheets"][0]["cells"];
    assert_eq!(cells["D3"]["f"], "=Sales[[#This Row],[Qty]]*100");
    assert_eq!(cells["D3"]["text"], "200");
    // Row 1 holds the headers, so there is no current row.
    assert_eq!(cells["H1"]["text"], "#VALUE!");
    assert_eq!(cells["H2"]["text"], "11");
    let error = edit(
        book(),
        &fixture(),
        &changes(json!([{"at": "cells=Data!J1", "formula": "=[@Qty]"}])),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("not in a table"), "{error:#}");
}

#[test]
fn renaming_a_referenced_column_is_refused() {
    let change = changes(json!([{"at": "cells=Data!C1", "value": "Cost"}]));
    let error = edit(book(), &fixture(), &change).unwrap_err();
    assert!(format!("{error:#}").contains("Unit price"), "{error:#}");
}
