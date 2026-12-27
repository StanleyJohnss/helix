use helix_documents::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    path::Path,
};

fn book() -> &'static Path {
    Path::new("/tmp/book.xlsx")
}

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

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

fn rels(list: &[(&str, &str, &str)]) -> String {
    let inner: String = list
        .iter()
        .map(|(id, kind, target)| {
            format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("<Relationships xmlns=\"x\">{inner}</Relationships>")
}

fn sheet(before: &str, data: &str, after: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><worksheet xmlns=\"{MAIN}\" xmlns:r=\"{REL}\">{before}<sheetData>{data}</sheetData>{after}</worksheet>"
    )
}

/// A workbook with the features editing has to keep.
fn fixture() -> Vec<u8> {
    let workbook = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"Budget\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"Notes\" sheetId=\"2\" state=\"hidden\" r:id=\"rId2\"/></sheets><definedNames><definedName name=\"Rate\">Budget!$F$1</definedName></definedNames><calcPr calcId=\"1\"/></workbook>"
    );
    let strings = format!(
        "<sst xmlns=\"{MAIN}\"><si><t>Item</t></si><si><r><t>Re</t></r><r><rPr><b/></rPr><t xml:space=\"preserve\">nt </t></r><rPh sb=\"0\" eb=\"1\"><t>no</t></rPh></si><si><t>Food &amp; drink</t></si></sst>"
    );
    let styles = format!(
        "<styleSheet xmlns=\"{MAIN}\"><numFmts><numFmt numFmtId=\"164\" formatCode=\"#,##0.00\\ [$₽-419]\"/></numFmts><fonts><font><sz val=\"11\"/></font><font><b/><sz val=\"14\"/><color theme=\"4\"/></font></fonts><fills><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill><fill><patternFill patternType=\"solid\"><fgColor theme=\"4\" tint=\"0.8\"/></patternFill></fill></fills><borders><border/></borders><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"0\" fontId=\"1\" fillId=\"2\"><alignment horizontal=\"center\" wrapText=\"1\"/></xf><xf numFmtId=\"164\"/><xf numFmtId=\"14\"/><xf numFmtId=\"10\"/><xf numFmtId=\"0\" fontId=\"1\" fillId=\"2\"><alignment horizontal=\"center\" wrapText=\"1\"/></xf></cellXfs></styleSheet>"
    );
    let data = concat!(
        "<row r=\"1\" spans=\"1:6\"><c r=\"A1\" t=\"s\" s=\"1\"><v>0</v></c><c r=\"B1\" t=\"inlineStr\" s=\"5\"><is><t>Cost</t></is></c><c r=\"C1\" t=\"str\"><v>Double</v></c><c r=\"F1\" s=\"4\"><v>0.1</v></c></row>",
        "<row r=\"2\"><c r=\"A2\" t=\"s\"><v>1</v></c><c r=\"B2\" s=\"2\"><v>1200</v></c><c r=\"C2\"><f t=\"shared\" ref=\"C2:C4\" si=\"0\">B2*2</f><v>2400</v></c><c r=\"D2\" s=\"3\"><v>46023</v></c></row>",
        "<row r=\"3\" ht=\"30\" customHeight=\"1\"><c r=\"A3\" t=\"s\"><v>2</v></c><c r=\"B3\" s=\"2\"><v>450.5</v></c><c r=\"C3\"><f t=\"shared\" si=\"0\"/><v>901</v></c></row>",
        "<row r=\"4\" hidden=\"1\"><c r=\"B4\" s=\"2\"><v>80</v></c><c r=\"C4\"><f t=\"shared\" si=\"0\"/><v>160</v></c></row>",
        "<row r=\"6\"><c r=\"B6\" s=\"2\"><f>SUM(B2:B4)</f><v>1730.5</v></c><c r=\"C6\"><f>B6*Rate</f><v>173.05</v></c><c r=\"D6\"><f>CUBEVALUE(B6)</f><v>7</v></c><c r=\"E6\"><f>D6+1</f><v>8</v></c><c r=\"F6\"><f>F1*10</f><v>1</v></c></row>",
        "<row r=\"8\"><c r=\"A8\" t=\"str\"><v>merged</v></c></row>",
        "<row r=\"10\"><c r=\"A10\"><f t=\"array\" ref=\"A10:A11\">B2:B3*1</f><v>1200</v></c></row>",
        "<row r=\"11\"><c r=\"A11\"><v>450.5</v></c></row>",
    );
    let budget = sheet(
        "<dimension ref=\"A1:F11\"/><sheetViews><sheetView workbookViewId=\"0\"><pane xSplit=\"1\" ySplit=\"1\" state=\"frozen\"/></sheetView></sheetViews><cols><col min=\"1\" max=\"1\" width=\"20\" customWidth=\"1\"/><col min=\"5\" max=\"5\" hidden=\"1\"/><col min=\"7\" max=\"7\" style=\"4\"/></cols>",
        data,
        "<mergeCells count=\"1\"><mergeCell ref=\"A8:C8\"/></mergeCells><conditionalFormatting sqref=\"B2:B4\"><cfRule type=\"cellIs\" priority=\"1\" operator=\"greaterThan\"><formula>100</formula></cfRule></conditionalFormatting><drawing r:id=\"rId1\"/><unknownThing keep=\"yes\"/>",
    );
    let drawing = "<xdr:wsDr xmlns:xdr=\"x\" xmlns:a=\"a\" xmlns:c=\"c\" xmlns:r=\"r\"><xdr:twoCellAnchor><xdr:from><xdr:col>7</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>12700</xdr:rowOff></xdr:from><xdr:to><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><a:graphic><a:graphicData><c:chart r:id=\"rId1\"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor></xdr:wsDr>";
    let chart = "<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Costs</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:barChart><c:barDir val=\"bar\"/><c:ser><c:tx><c:v>Cost</c:v></c:tx><c:cat><c:strRef><c:f>Budget!$A$2:$A$3</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Budget!$B$2:$B$3</c:f><c:numCache><c:pt idx=\"0\"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>";
    let chain = format!(
        "<calcChain xmlns=\"{MAIN}\"><c r=\"C2\" i=\"1\"/><c r=\"C3\"/><c r=\"C4\"/><c r=\"B6\"/><c r=\"C6\"/></calcChain>"
    );
    let types =
        "<Types xmlns=\"x\"><Override PartName=\"/xl/calcChain.xml\" ContentType=\"c\"/></Types>";
    pack(&[
        ("[Content_Types].xml", types.into()),
        (
            "_rels/.rels",
            rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        ("xl/workbook.xml", workbook),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("rId1", "worksheet", "worksheets/sheet1.xml"),
                ("rId2", "worksheet", "/xl/worksheets/sheet2.xml"),
                ("rId3", "sharedStrings", "sharedStrings.xml"),
                ("rId4", "styles", "styles.xml"),
                ("rId5", "calcChain", "calcChain.xml"),
            ]),
        ),
        ("xl/sharedStrings.xml", strings),
        ("xl/styles.xml", styles),
        ("xl/calcChain.xml", chain),
        ("xl/vbaProject.bin", "macro bytes".into()),
        ("xl/worksheets/sheet1.xml", budget),
        (
            "xl/worksheets/sheet2.xml",
            sheet(
                "",
                "<row r=\"1\"><c r=\"A1\"><f>Budget!B6+1</f><v>1731.5</v></c></row>",
                "",
            ),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[
                ("rId1", "drawing", "../drawings/drawing1.xml"),
                ("rId2", "comments", "../comments1.xml"),
            ]),
        ),
        (
            "xl/comments1.xml",
            format!(
                r#"<comments xmlns="{MAIN}"><authors><author>Reviewer</author></authors><commentList><comment ref="A8" authorId="0"><text><t>Check totals</t></text></comment></commentList></comments>"#
            ),
        ),
        ("xl/drawings/drawing1.xml", drawing.into()),
        (
            "xl/drawings/_rels/drawing1.xml.rels",
            rels(&[("rId1", "chart", "../charts/chart1.xml")]),
        ),
        ("xl/charts/chart1.xml", chart.into()),
    ])
}

fn changes(list: Value) -> Vec<Change> {
    serde_json::from_value(list).unwrap()
}

fn apply(bytes: &[u8], list: Value) -> Vec<u8> {
    edit(book(), bytes, &changes(list)).unwrap()
}

fn refused(bytes: &[u8], list: Value) -> String {
    format!("{:#}", edit(book(), bytes, &changes(list)).unwrap_err())
}

fn model(bytes: &[u8]) -> Value {
    open(book(), bytes).unwrap().model
}

fn cell(model: &Value, sheet: usize, at: &str) -> Value {
    model["sheets"][sheet]["cells"][at].clone()
}

fn text(model: &Value, at: &str) -> String {
    cell(model, 0, at)["text"].as_str().unwrap_or("").to_owned()
}

#[test]
fn opens_structure_values_and_styles() {
    let model = model(&fixture());
    assert_eq!(model["kind"], "xlsx");
    let budget = &model["sheets"][0];
    assert_eq!(budget["name"], "Budget");
    assert_eq!(model["sheets"][1]["hidden"], true);
    assert_eq!(
        (budget["rows"].as_u64(), budget["cols"].as_u64()),
        (Some(11), Some(6))
    );
    assert_eq!(budget["merges"], json!(["A8:C8"]));
    assert_eq!(budget["freeze"], json!({"rows": 1, "cols": 1}));
    assert_eq!(budget["widths"]["1"], 105.0);
    assert_eq!(budget["widths"]["5"], 0.0);
    assert_eq!(budget["heights"], json!({"3": 30.0, "4": 0.0}));
    assert_eq!(budget["window"], json!([1, 11]));
    assert_eq!(text(&model, "A2"), "Rent ");
    assert_eq!(text(&model, "A3"), "Food & drink");
    assert_eq!(text(&model, "B2"), "1,200.00 ₽");
    assert_eq!(text(&model, "F1"), "10.00%");
    assert_eq!(
        cell(&model, 0, "D2"),
        json!({"v": 46023, "t": "d", "text": "1/1/2026"})
    );
    assert_eq!(cell(&model, 0, "C3")["f"], "=B3*2");
    // The two identical formats share one style.
    assert_eq!(cell(&model, 0, "A1")["s"], cell(&model, 0, "B1")["s"]);
    assert_eq!(
        model["styles"],
        json!([{"align": "center", "b": true, "color": "#4472c4", "fill": "#dae3f3", "size": 14.0, "wrap": true}])
    );
    let chart = &budget["charts"][0];
    assert_eq!(
        (&chart["type"], &chart["title"], &chart["at"]),
        (&json!("bar"), &json!("Costs"), &json!("H2"))
    );
    assert_eq!(chart["labels"], json!(["Rent ", "Food & drink"]));
    // Taken from the cells, not from the older cache.
    assert_eq!(
        chart["series"],
        json!([{"name": "Cost", "values": [1200.0, 450.5]}])
    );
}

#[test]
fn reads_searches_and_pages() {
    let bytes = fixture();
    let all = read(book(), &bytes, None, 100_000).unwrap();
    assert!(all.next.is_none());
    assert_eq!(all.total, 12);
    assert!(all.text.starts_with(
        "## Budget (11 rows, 6 columns)\ncells=Budget!A1\tItem\tCost\tDouble\t\t\t10.00%\n"
    ));
    assert!(
        all.text
            .contains("cells=Budget!B6\t=SUM(B2:B4) → 1,730.50 ₽\t")
    );
    assert!(
        all.text.contains(
            "## Notes (1 rows, 1 columns, hidden)\ncells=Notes!A1\t=Budget!B6+1 → 1731.5\n"
        )
    );
    // Small limits cover every row exactly once.
    for limit in [60, 150, 400] {
        let (mut at, mut seen) = (None, String::new());
        for _ in 0..100 {
            let part = read(book(), &bytes, at.as_ref(), limit).unwrap();
            assert!(part.text.len() <= limit);
            seen.push_str(&part.text);
            match part.next {
                Some(next) => at = Some(Location::parse(&next).unwrap()),
                None => break,
            }
        }
        for row in ["A1", "A2", "A3", "B4", "B6", "A8", "A10", "A11"] {
            let lines = seen.matches(&format!("cells=Budget!{row}\t")).count();
            assert_eq!(lines, 1, "{row} at {limit}: {seen}");
        }
        assert!(seen.contains("cells=Notes!A1"));
    }
    let range = Location::parse("cells=Budget!B2:C3").unwrap();
    assert_eq!(
        read(book(), &bytes, Some(&range), 1000).unwrap().text,
        "## Budget (11 rows, 6 columns)\ncells=Budget!B2\t1,200.00 ₽\t=B2*2 → 2400\ncells=Budget!B3\t450.50 ₽\t=B3*2 → 901\n"
    );
    let at = |query| -> Vec<String> {
        let found = search(book(), &bytes, query, 10).unwrap();
        found.into_iter().map(|m| m.at).collect()
    };
    assert_eq!(at("FOOD"), ["cells=Budget!A3"]);
    assert_eq!(at("450.5"), ["cells=Budget!B3", "cells=Budget!A11"]);
    assert_eq!(at("b3*2"), ["cells=Budget!C3"]);
    assert_eq!(
        cells(book(), &bytes, "Budget", 3, 4).unwrap()["window"],
        json!([3, 4])
    );
    assert_eq!(
        cells(book(), &bytes, "budget", 3, 3).unwrap()["cells"]["C3"]["v"],
        901
    );
}

#[test]
fn edits_only_what_changed() {
    let source = fixture();
    let out = apply(&source, json!([{"at": "cells=Budget!B2", "value": 2000}]));
    let (before, after) = (unpack(&source), unpack(&out));
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    let changed: Vec<&String> = after.keys().filter(|k| before[*k] != after[*k]).collect();
    assert_eq!(
        changed,
        [
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml"
        ]
    );
    assert!(after["xl/workbook.xml"].contains("fullCalcOnLoad=\"1\""));
    let sheet = &after["xl/worksheets/sheet1.xml"];
    for kept in [
        "<unknownThing keep=\"yes\"/>",
        "<conditionalFormatting",
        "<mergeCells",
        "<c r=\"A2\" t=\"s\"><v>1</v></c>",
    ] {
        assert!(sheet.contains(kept), "{kept}");
    }
    let model = model(&out);
    assert_eq!(text(&model, "B2"), "2,000.00 ₽");
    assert_eq!(text(&model, "C2"), "4000");
    assert_eq!(text(&model, "B6"), "2,530.50 ₽");
    assert_eq!(text(&model, "C6"), "253.05");
    assert_eq!(cell(&model, 1, "A1")["v"], 2531.5);
    assert_eq!(
        model["sheets"][0]["charts"][0]["series"][0]["values"],
        json!([2000.0, 450.5])
    );
    // The array formula reads B2 and can't be calculated here.
    assert_eq!(cell(&model, 0, "A10")["stale"], true);
    assert_eq!(cell(&model, 0, "A11"), Value::Null);
}

#[test]
fn editing_a_merged_heading_and_undoing_it_preserves_attached_content() {
    let before = fixture();
    let parts = unpack(&before);
    let original = model(&before);
    let after = apply(&before, json!([{"at":"cells=Budget!A8","value":"Updated"}]));
    let reverts: Vec<_> = compare(book(), &before, &after)
        .unwrap()
        .into_iter()
        .filter_map(|d| d.revert)
        .collect();
    let restored = edit(book(), &after, &reverts).unwrap();
    for (bytes, heading) in [(&after, "Updated"), (&restored, "merged")] {
        let shown = model(bytes);
        assert_eq!(text(&shown, "A8"), heading);
        assert_eq!(shown["sheets"][0]["merges"], json!(["A8:C8"]));
        assert_eq!(
            shown["sheets"][0]["charts"],
            original["sheets"][0]["charts"]
        );
        let saved = unpack(bytes);
        for name in [
            "xl/styles.xml",
            "xl/worksheets/_rels/sheet1.xml.rels",
            "xl/comments1.xml",
            "xl/drawings/drawing1.xml",
            "xl/drawings/_rels/drawing1.xml.rels",
            "xl/charts/chart1.xml",
        ] {
            assert_eq!(saved[name], parts[name], "{name}");
        }
    }
    assert!(compare(book(), &before, &restored).unwrap().is_empty());
}

#[test]
fn what_cannot_be_calculated_stays_stale() {
    let out = apply(&fixture(), json!([{"at": "cells=Budget!B4", "value": 100}]));
    let model = model(&out);
    for at in ["D6", "E6"] {
        let cell = cell(&model, 0, at);
        assert_eq!(
            (&cell["stale"], &cell["text"], &cell["v"]),
            (&json!(true), &json!(""), &Value::Null)
        );
    }
    // Formulas the change does not reach keep their values.
    assert_eq!(cell(&model, 0, "F6")["text"], "1");
    assert!(!unpack(&out)["xl/worksheets/sheet1.xml"].contains("<v>7</v>"));
    assert!(
        read(book(), &out, None, 10_000)
            .unwrap()
            .text
            .contains("=D6+1 → (stale)")
    );
    // A later edit still shows them stale.
    let again = apply(&out, json!([{"at": "cells=Budget!A2", "value": "Flat"}]));
    assert_eq!(cell(&self::model(&again), 0, "E6")["stale"], true);
}

#[test]
fn shared_formulas_calc_chain_and_new_cells() {
    let out = apply(
        &fixture(),
        json!([
            {"at": "cells=Budget!C2", "value": 5},
            {"at": "cells=Budget!G3", "value": "15%"},
            {"at": "cells=Budget!D2", "value": "2026-12-24"},
            {"at": "cells=Budget!H20", "value": "2026-12-24"},
            {"at": "cells=Budget!I1", "formula": "=XLOOKUP(\"Rent \",A2:A3,B2:B3)"},
        ]),
    );
    let model = model(&out);
    assert_eq!(cell(&model, 0, "C3")["f"], "=B3*2");
    assert_eq!(cell(&model, 0, "C4")["f"], "=B4*2");
    assert_eq!(text(&model, "C4"), "160");
    // The column's percent format applies to the new cell.
    assert_eq!(cell(&model, 0, "G3")["v"], 0.15);
    assert_eq!(text(&model, "D2"), "12/24/2026");
    assert_eq!(cell(&model, 0, "H20")["t"], "s");
    assert_eq!(text(&model, "I1"), "1200");
    let parts = unpack(&out);
    assert!(parts["xl/worksheets/sheet1.xml"].contains("_xlfn.XLOOKUP"));
    assert!(parts["xl/worksheets/sheet1.xml"].contains("<dimension ref=\"A1:I20\"/>"));
    let chain = &parts["xl/calcChain.xml"];
    assert!(!chain.contains("\"C2\""));
    assert!(chain.contains("<c r=\"C3\" i=\"1\"/>"), "{chain}");

    // Removing every formula removes the chain and its references.
    let mut all: Vec<Value> = ["C2", "C3", "C4", "B6", "C6"]
        .iter()
        .map(|at| json!({"at": format!("cells=Budget!{at}"), "value": 1}))
        .collect();
    all.push(json!({"at": "cells=Budget!A2", "value": "x"}));
    let parts = unpack(&apply(&fixture(), Value::Array(all)));
    assert!(!parts.contains_key("xl/calcChain.xml"));
    assert!(!parts["[Content_Types].xml"].contains("calcChain"));
    assert!(!parts["xl/_rels/workbook.xml.rels"].contains("calcChain"));
}

#[test]
fn refuses_what_would_break_the_file() {
    let bytes = fixture();
    let merged = refused(&bytes, json!([{"at": "cells=Budget!B8", "value": 1}]));
    assert!(merged.contains("merged area A8:C8"), "{merged}");
    let array = refused(&bytes, json!([{"at": "cells=Budget!A11", "value": 1}]));
    assert!(array.contains("array formula"), "{array}");
    apply(&bytes, json!([{"at": "cells=Budget!A8", "value": "ok"}]));
    apply(
        &bytes,
        json!([{"at": "cells=Budget!A10:A11", "values": [[1], [2]]}]),
    );
    refused(
        &bytes,
        json!([{"at": "cells=Budget!A1", "formula": "SUM("}]),
    );
    refused(
        &bytes,
        json!([{"at": "cells=Budget!A1", "insert": "after", "text": "x"}]),
    );
    refused(&bytes, json!([{"at": "cells=Nope!A1", "value": 1}]));
    refused(
        &bytes,
        json!([{"at": "cells=Budget!A1", "value": 1}, {"at": "cells=Budget!A1:B1", "delete": true}]),
    );
    refused(&bytes, json!([{"find": "o", "replace": "0"}]));
    let out = apply(&bytes, json!([{"find": "drink", "replace": "water"}]));
    assert_eq!(text(&model(&out), "A3"), "Food & water");
    // A whole column, of which only the filled cells are written.
    let out = apply(
        &bytes,
        json!([{"at": "cells=Budget!A1:A1048576", "delete": true}]),
    );
    assert_eq!(cell(&model(&out), 0, "A2"), Value::Null);
}

/// Applying every revert from `compare` must give back the old content.
fn undone(before: &[u8], after: &[u8]) -> Vec<Difference> {
    let found = compare(book(), before, after).unwrap();
    let reverts: Vec<Change> = found.iter().filter_map(|d| d.revert.clone()).collect();
    let restored = edit(book(), after, &reverts).unwrap();
    let left: Vec<String> = compare(book(), before, &restored)
        .unwrap()
        .iter()
        .map(|d| serde_json::to_string(d).unwrap())
        .collect();
    assert!(left.is_empty(), "{left:?}");
    found
}

#[test]
fn compare_and_revert() {
    let content = json!({"sheets": [{"name": "Budget", "rows": [
        ["Item", "Cost", "When", "Note"],
        ["Rent", 1200, "2026-01-05", "'=not a formula"],
        ["Food", 450.5, "2026-02-01", "'2026-01-01"],
        ["Total", "=SUM(B2:B3)", null, true],
    ]}]});
    let before = create(book(), &content, &|_| anyhow::bail!("none")).unwrap();
    let after = apply(
        &before,
        json!([
            {"at": "cells=Budget!A2", "value": "Flat"},
            {"at": "cells=Budget!B3", "value": null},
            {"at": "cells=Budget!C2", "value": "2027-03-03"},
            {"at": "cells=Budget!D2", "value": 1},
            {"at": "cells=Budget!D3", "value": "x"},
            {"at": "cells=Budget!D4", "value": false},
            {"at": "cells=Budget!B4", "formula": "B2*2"},
            {"at": "cells=Budget!F9", "value": "new"},
        ]),
    );
    let found = undone(&before, &after);
    let labels: Vec<&str> = found.iter().map(|d| d.label.as_str()).collect();
    assert_eq!(
        labels,
        ["A2", "C2", "D2", "B3", "D3", "B4", "D4", "F9"].map(|at| format!("Budget · {at}"))
    );
    let total = found.iter().find(|d| d.label.ends_with("B4")).unwrap();
    assert_eq!(total.before.as_deref(), Some("=SUM(B2:B3) → 1650.5"));
    assert_eq!(total.after.as_deref(), Some("=B2*2 → 2400"));
}

#[test]
fn large_differences_collapse_into_blocks() {
    let rows: Vec<Value> = (0..400)
        .map(|i| json!([i, i * 2, format!("=A{}+1", i + 1)]))
        .collect();
    let content =
        json!({"sheets": [{"name": "Data", "rows": rows}, {"name": "Old", "rows": [[1]]}]});
    let before = create(book(), &content, &|_| anyhow::bail!("none")).unwrap();
    let values: Vec<Value> = (0..400).map(|i| json!([i + 1000, "x"])).collect();
    let after = apply(
        &before,
        json!([{"at": "cells=Data!A1:B400", "values": values}]),
    );
    let found = undone(&before, &after);
    // Two edited columns and the column that depends on one of them.
    let labels: Vec<_> = found.iter().map(|d| d.label.as_str()).collect();
    assert_eq!(labels, ["Data · A1:B400", "Data · C1:C400"]);
    assert!(found[0].revert.is_some() && found[1].revert.is_none());

    let other = create(
        book(),
        &json!({"sheets": [{"name": "New", "rows": [[1]]}]}),
        &|_| anyhow::bail!("none"),
    )
    .unwrap();
    let found = compare(book(), &before, &other).unwrap();
    let kinds: Vec<_> = found.iter().map(|d| (d.label.as_str(), d.change)).collect();
    assert_eq!(
        kinds,
        [("Data", "removed"), ("Old", "removed"), ("New", "added")]
    );
}

fn computed(formulas: &[&str]) -> Vec<String> {
    let mut rows = vec![
        json!(["apple", 10, "2026-01-31", 2.5]),
        json!(["banana", 20, "2026-03-15", null]),
        json!(["cherry", 30, "2026-12-24", "7"]),
        json!(["apple", 40, null, true]),
    ];
    rows.extend(formulas.iter().map(|f| json!([format!("={f}")])));
    let content = json!({"sheets": [{"name": "Data", "rows": rows}, {"name": "Other sheet", "rows": [[100, "=Data!B1+A1"]]}]});
    let bytes = create(book(), &content, &|_| anyhow::bail!("none")).unwrap();
    let model = model(&bytes);
    (0..formulas.len())
        .map(|i| {
            let cell = cell(&model, 0, &format!("A{}", i + 5));
            if cell["stale"] == true {
                "STALE".into()
            } else {
                cell["text"].as_str().unwrap().to_owned()
            }
        })
        .collect()
}

#[test]
fn functions_match_excel() {
    let cases = [
        ("1+2*3^2", "19"),
        ("-2^2", "4"),
        ("50%*10", "5"),
        ("\"a\"&1&TRUE", "a1TRUE"),
        ("0.1+0.2=0.3", "TRUE"),
        ("1/0", "#DIV/0!"),
        ("A1+1", "#VALUE!"),
        ("SUM(B1:B4)", "100"),
        ("SUM($B$1:B2,D1,\"3\")", "35.5"),
        ("AVERAGE(B:B)", "25"),
        ("MIN(B1:B4)&\"-\"&MAX(B1:B4)", "10-40"),
        ("COUNT(B1:D4)", "8"),
        ("COUNTA(D1:D4)", "3"),
        ("COUNTIF(A1:A4,\"apple\")", "2"),
        ("COUNTIF(A1:A4,\"*an*\")", "1"),
        ("COUNTIF(B1:B4,\">15\")", "3"),
        ("COUNTIFS(A1:A4,\"apple\",B1:B4,\">10\")", "1"),
        ("SUMIF(A1:A4,\"apple\",B1:B4)", "50"),
        ("SUMIFS(B1:B4,A1:A4,\"apple\",B1:B4,\"<20\")", "10"),
        ("AVERAGEIF(B1:B4,\">10\")", "30"),
        ("IF(B1>5,\"big\",\"small\")", "big"),
        ("IF(FALSE,1)", "FALSE"),
        ("IFS(B1>50,1,B1>5,2)", "2"),
        ("IFERROR(1/0,\"oops\")", "oops"),
        ("AND(TRUE,1)&OR(FALSE,0)&NOT(TRUE)", "TRUEFALSEFALSE"),
        ("ROUND(2.675,2)", "2.68"),
        ("ROUNDUP(-1.21,1)", "-1.3"),
        ("ROUNDDOWN(1.29,1)", "1.2"),
        ("INT(-1.5)&\" \"&ABS(-3)&\" \"&MOD(-7,3)", "-2 3 2"),
        ("POWER(2,10)+SQRT(16)", "1028"),
        ("SUMPRODUCT(B1:B4,B1:B4)", "3000"),
        ("SUMPRODUCT((A1:A4=\"apple\")*B1:B4)", "50"),
        ("SUMPRODUCT(--(B1:B4>15))", "3"),
        ("SUMPRODUCT((MONTH(C1:C3)=3)*B1:B3)", "20"),
        ("VLOOKUP(\"banana\",A1:B4,2,FALSE)", "20"),
        ("VLOOKUP(\"zzz\",A1:B4,2,FALSE)", "#N/A"),
        ("VLOOKUP(25,B1:D4,1)", "20"),
        ("HLOOKUP(\"apple\",A1:B4,3,FALSE)", "cherry"),
        ("XLOOKUP(\"cherry\",A1:A4,B1:B4)", "30"),
        ("XLOOKUP(\"kiwi\",A1:A4,B1:B4,\"none\")", "none"),
        ("XLOOKUP(\"apple\",A1:A4,B1:B4,,0,-1)", "40"),
        ("INDEX(B1:B4,2)+INDEX(A1:B4,3,2)", "50"),
        ("MATCH(\"cherry\",A1:A4,0)+MATCH(25,B1:B4)", "5"),
        ("SUM(INDEX(A1:B4,0,2))", "100"),
        ("LEFT(A2,3)&RIGHT(A2,2)&MID(A2,2,3)&LEN(A2)", "bannaana6"),
        ("TRIM(\"  a   b \")&UPPER(\"x\")&LOWER(\"Y\")", "a bXy"),
        ("CONCAT(A1:A2)&CONCATENATE(\"-\",B1)", "applebanana-10"),
        ("TEXTJOIN(\",\",TRUE,D1:D4)", "2.5,7,TRUE"),
        (
            "TEXT(C1,\"dd.mm.yyyy\")&\" \"&TEXT(1234.5,\"#,##0.00\")",
            "31.01.2026 1,234.50",
        ),
        ("VALUE(\"1,234.5\")+VALUE(\"10%\")", "1234.6"),
        ("YEAR(C3)*10000+MONTH(C3)*100+DAY(C3)", "20261224"),
        ("TEXT(DATE(2026,13,1),\"yyyy-mm-dd\")", "2027-01-01"),
        ("TEXT(EOMONTH(C1,1),\"yyyy-mm-dd\")", "2026-02-28"),
        ("TEXT(EDATE(C1,1),\"yyyy-mm-dd\")", "2026-02-28"),
        ("DATEDIF(C1,C3,\"m\")&\"/\"&DATEDIF(C1,C3,\"d\")", "10/327"),
        ("TODAY()>DATE(2020,1,1)", "TRUE"),
        ("NOW()>=TODAY()", "TRUE"),
        ("MEDIAN(B1:B4)", "25"),
        ("ROUND(STDEV(B1:B4),4)", "12.9099"),
        ("LARGE(B1:B4,2)+SMALL(B1:B4,1)", "40"),
        ("RANK(B2,B1:B4)&RANK(B2,B1:B4,1)", "32"),
        ("ROUND(PMT(0.05/12,360,100000),2)", "-536.82"),
        ("ROUND(NPV(0.1,100,200),2)", "256.2"),
        ("SUM({1,2;3,4})", "10"),
        ("'Other sheet'!A1+'Other sheet'!B1", "210"),
        ("Z70", "0"),
        ("CUBEVALUE(1)", "STALE"),
        ("CUBEVALUE(B1:B4)", "STALE"),
        ("CUBEVALUE(1/0)", "STALE"),
        ("EDATE(1/0,1)", "#DIV/0!"),
        ("ROWS(B1:C4)*10+COLUMNS(B1:C4)", "42"),
        ("ROW(B7)&COLUMN(B7)&(ROW()>4)", "72TRUE"),
        ("SUM(OFFSET(B1,0,0,2,1))", "30"),
        ("OFFSET(B4,-1,0)", "30"),
        ("OFFSET(B1,-1,0)", "#REF!"),
        ("SUM(INDIRECT(\"B\"&2&\":B3\"))", "50"),
        ("INDIRECT(\"'Other sheet'!A1\")", "100"),
        ("INDIRECT(\"R1C1\",FALSE)", "STALE"),
        ("SUBTOTAL(9,B1:B4)+SUBTOTAL(101,B1:B4)", "125"),
    ];
    let got = computed(&cases.map(|c| c.0));
    let wrong: Vec<_> = cases
        .iter()
        .zip(&got)
        .filter(|(c, got)| c.1 != got.as_str())
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn cycles_and_long_chains() {
    let got = computed(&["A6", "A5", "A7", "IF(FALSE,A8,3)"]);
    assert_eq!(got, ["STALE", "STALE", "STALE", "3"]);
    // Written bottom up, so every formula has to wait for the next one.
    let mut rows: Vec<Value> = (1..30_000)
        .map(|i| json!([format!("=A{}+1", i + 1)]))
        .collect();
    rows.push(json!([1]));
    let bytes = create(book(), &json!({"sheets": [{"rows": rows}]}), &|_| {
        anyhow::bail!("none")
    })
    .unwrap();
    assert_eq!(
        cells(book(), &bytes, "Sheet1", 1, 1).unwrap()["cells"]["A1"]["v"],
        30_000
    );
}

#[test]
fn creates_workbooks_and_delimited_files() {
    let content = json!({"sheets": [{"name": "Итоги", "widths": [200], "rows": [
        ["Name", "Qty", "Total", "Date"],
        ["a, \"b\"", 3, "=B2*2", "2026-12-24"],
    ]}]});
    let none = |_: &str| -> anyhow::Result<Vec<u8>> { anyhow::bail!("none") };
    let bytes = create(book(), &content, &none).unwrap();
    let model = model(&bytes);
    assert_eq!(model["sheets"][0]["freeze"], json!({"rows": 1, "cols": 0}));
    assert_eq!(model["sheets"][0]["widths"]["1"], 200.25);
    assert_eq!(
        cell(&model, 0, "C2"),
        json!({"v": 6, "t": "n", "text": "6", "f": "=B2*2"})
    );
    assert_eq!(cell(&model, 0, "D2")["text"], "2026-12-24");
    assert_eq!(model["styles"][0]["b"], true);
    let csv = create(Path::new("/tmp/a.csv"), &content, &none).unwrap();
    // Not ASCII only because of the sheet name, which a CSV does not hold.
    assert_eq!(
        String::from_utf8(csv).unwrap(),
        "Name,Qty,Total,Date\n\"a, \"\"b\"\"\",3,6,2026-12-24\n"
    );
    for bad in [
        json!({}),
        json!({"sheets": []}),
        json!({"sheets": [{"name": "a/b"}]}),
        json!({"sheets": [{"name": "a"}, {"name": "A"}]}),
    ] {
        assert!(create(book(), &bad, &none).is_err(), "{bad}");
    }
}

#[test]
fn csv_round_trip_through_the_public_interface() {
    let path = Path::new("/tmp/Spend.csv");
    let source = b"item;cost\r\nrent;1200\r\nfood;\"45,5\"\r\n";
    let model = open(path, source).unwrap().model;
    assert_eq!(model["kind"], "csv");
    assert_eq!(model["sheets"][0]["name"], "Spend");
    assert_eq!(
        model["sheets"][0]["cells"]["B2"],
        json!({"v": 1200, "t": "n", "text": "1200"})
    );
    let out = edit(
        path,
        source,
        &changes(json!([{"at": "cells=Spend!B2", "value": 1300}])),
    )
    .unwrap();
    assert_eq!(out, b"item;cost\r\nrent;1300\r\nfood;\"45,5\"\r\n");
    let found = compare(path, source, &out).unwrap();
    let revert: Vec<Change> = found.iter().filter_map(|d| d.revert.clone()).collect();
    assert_eq!(edit(path, &out, &revert).unwrap(), source);
    assert_eq!(
        search(path, source, "45,5", 5).unwrap()[0].at,
        "cells=Spend!B3"
    );
}

#[test]
fn damaged_input_is_an_error_not_a_crash() {
    let good = fixture();
    let try_all = |bytes: &[u8]| {
        let _ = open(book(), bytes);
        let _ = read(book(), bytes, None, 1000);
        let _ = cells(book(), bytes, "Budget", 1, 10);
        let _ = edit(
            book(),
            bytes,
            &changes(json!([{"at": "cells=Budget!A1", "value": 1}])),
        );
    };
    for cut in (4..good.len()).step_by(97) {
        try_all(&good[..cut]);
    }
    for at in (4..good.len()).step_by(53) {
        let mut bytes = good.clone();
        bytes[at] ^= 0x5a;
        try_all(&bytes);
    }
    // Hostile text inside well formed packages.
    let parts = unpack(&good);
    let sheet_part = "xl/worksheets/sheet1.xml";
    for (from, to) in [
        ("<row r=\"2\">", "<row r=\"4294967295\">"),
        ("r=\"B2\"", "r=\"XFD1048576\""),
        ("r=\"B2\"", "r=\"ZZZZZZ9999999999\""),
        ("<v>1</v>", "<v>99999999999</v>"),
        ("<v>1200</v>", "<v>1e999</v>"),
        ("SUM(B2:B4)", "((((((((((((((((((((((((1"),
        ("SUM(B2:B4)", "{{{{{{{{{{{{{{{{1}}}}}}}}}}}}}}}}"),
        ("SUM(B2:B4)", "SUM(A1:XFD1048576)+B6"),
        ("ref=\"A10:A11\"", "ref=\"A1:XFD1048576\""),
        (
            "<sheetData>",
            "<!DOCTYPE a [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><sheetData>&x;",
        ),
        ("</worksheet>", ""),
    ] {
        let mut parts = parts.clone();
        let changed = parts[sheet_part].replacen(from, to, 1);
        assert_ne!(changed, parts[sheet_part], "{from}");
        parts.insert(sheet_part.into(), changed);
        let list: Vec<(&str, String)> =
            parts.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        try_all(&pack(&list));
    }
}

#[test]
fn legacy_encodings_open_through_the_public_interface() {
    let source = "Имя;Сумма\r\nАнна;5\r\n";
    let utf16: Vec<u8> = std::iter::once(0xfeff)
        .chain(source.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let cp1251 = encoding_rs::WINDOWS_1251.encode(source).0.into_owned();
    let path = Path::new("/tmp/Траты.csv");
    for bytes in [utf16, cp1251] {
        assert_eq!(kind(path, &bytes), Kind::Csv);
        let model = open(path, &bytes).unwrap().model;
        assert_eq!(model["sheets"][0]["cells"]["A2"]["text"], "Анна");
        let out = edit(
            path,
            &bytes,
            &changes(json!([{"at": "cells=A2", "value": "Яна"}])),
        )
        .unwrap();
        assert_eq!(
            cell(&open(path, &out).unwrap().model, 0, "A2")["text"],
            "Яна"
        );
        assert_eq!(
            out.len(),
            bytes.len() - if bytes[0] == 0xff { 2 } else { 1 }
        );
    }
}
