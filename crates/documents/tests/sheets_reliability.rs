//! Regressions that damaged data or showed a wrong number as current.
use helix_documents::{Change, cells, compare, create, edit, open};
use serde_json::{Value, json};
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

fn made(name: &str, content: Value) -> Vec<u8> {
    create(Path::new(name), &content, &|_| unreachable!()).unwrap()
}

fn change(value: Value) -> Change {
    serde_json::from_value(value).unwrap()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut out = String::new();
    zip::ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    out
}

fn with_part(bytes: &[u8], name: &str, change: impl Fn(String) -> String) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let entry_name = entry.name().to_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if entry_name == name {
            data = change(String::from_utf8(data).unwrap()).into_bytes();
        }
        writer
            .start_file(entry_name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// The values of column A of the second sheet, `None` for a stale cell.
fn answers(data: Value, formulas: &[&str]) -> Vec<Option<Value>> {
    let rows: Vec<Value> = formulas.iter().map(|f| json!([f])).collect();
    let bytes = made(
        "a.xlsx",
        json!({"sheets":[{"name":"D","rows":data},{"name":"F","rows":rows}]}),
    );
    let model = open(Path::new("a.xlsx"), &bytes).unwrap().model;
    (1..=formulas.len())
        .map(|r| {
            let cell = &model["sheets"][1]["cells"][format!("A{r}")];
            (cell["stale"] != json!(true)).then(|| cell["v"].clone())
        })
        .collect()
}

fn check(data: Value, cases: &[(&str, Value)]) {
    let formulas: Vec<&str> = cases.iter().map(|c| c.0).collect();
    for ((formula, expected), got) in cases.iter().zip(answers(data, &formulas)) {
        assert_eq!(got.as_ref(), Some(expected), "{formula}");
    }
}

#[test]
fn rounding_keeps_small_numbers() {
    check(
        json!([[1]]),
        &[
            ("=ROUNDUP(0.000000001,-3)", json!(1000)),
            ("=ROUNDUP(0.0000000000001,0)", json!(1)),
            ("=ROUNDDOWN(2.9999999999,0)", json!(2)),
            ("=ROUNDUP(0.1*3*10,0)", json!(3)),
            ("=MOD(0.00000000000015,1)", json!(1.5e-13)),
            ("=MOD(0.3,0.1)", json!(0)),
            ("=ROUNDDOWN(MOD(-1,1.005),4)", json!(0.0049)),
        ],
    );
}

#[test]
fn errors_given_as_ranges_stay_errors() {
    check(
        json!([[1, 2], [3, 4]]),
        &[
            ("=SUMIF(#REF!,\">0\",D!B1:B2)", json!("#REF!")),
            ("=SUMIF(D!A1:A2,\">0\",#REF!)", json!("#REF!")),
            ("=COUNTIF(#REF!,\">0\")", json!("#REF!")),
            ("=SUMPRODUCT(#REF!,D!A1:A2)", json!("#REF!")),
            ("=ROWS(#REF!)", json!("#REF!")),
            ("=MATCH(1,#REF!,0)", json!("#REF!")),
            ("=VLOOKUP(1,#REF!,2,FALSE)", json!("#REF!")),
        ],
    );
}

#[test]
fn array_math_reaches_past_the_used_rows() {
    check(
        json!([[1, 2], [3, 4]]),
        &[
            ("=SUMPRODUCT(--(D!A1:A2=D!C9))", json!(0)),
            ("=SUMPRODUCT(--(D!A1:A10=\"\"))", json!(8)),
            ("=SUMPRODUCT(D!A1:A3,D!B2:B4)", json!(4)),
            ("=SUMPRODUCT((D!A1:A5>0)*D!B1:B5)", json!(6)),
        ],
    );
}

#[test]
fn dates_as_text_follow_the_workbook_and_reject_negatives() {
    check(
        json!([[1]]),
        &[("=TEXT(-1,\"yyyy-mm-dd\")", json!("#VALUE!"))],
    );
    let bytes = made(
        "a.xlsx",
        json!({"sheets":[{"rows":[["=\"2026-01-02\"-\"2026-01-01\"", "=\"2026-01-01\"+0"]]}]}),
    );
    let bytes = with_part(&bytes, "xl/workbook.xml", |x| {
        x.replace("<bookViews>", "<workbookPr date1904=\"1\"/><bookViews>")
    });
    // Saving calculates again under the 1904 calendar.
    let out = edit(
        Path::new("a.xlsx"),
        &bytes,
        &[change(
            json!({"at":"cells=Sheet1!C1","formula":"=\"2026-01-01\"+0"}),
        )],
    )
    .unwrap();
    let model = open(Path::new("a.xlsx"), &out).unwrap().model;
    assert_eq!(model["sheets"][0]["cells"]["C1"]["v"], json!(44561));
}

#[test]
fn shared_formulas_keep_external_and_3d_references_moving() {
    let bytes = made("a.xlsx", json!({"sheets":[{"rows":[[0],[0],[0]]}]}));
    let bytes = with_part(&bytes, "xl/worksheets/sheet1.xml", |x| {
        let start = x.find("<sheetData>").unwrap();
        let end = x.find("</sheetData>").unwrap();
        let rows = "<sheetData><row r=\"1\"><c r=\"A1\"><f t=\"shared\" ref=\"A1:A3\" si=\"0\">[1]Ext!B1+'[2]My sheet'!$C1</f><v>1</v></c></row>\
            <row r=\"2\"><c r=\"A2\"><f t=\"shared\" si=\"0\"/><v>2</v></c></row>\
            <row r=\"3\"><c r=\"A3\"><f t=\"shared\" si=\"0\"/><v>3</v></c></row>";
        format!("{}{rows}{}", &x[..start], &x[end..])
    });
    let out = edit(
        Path::new("a.xlsx"),
        &bytes,
        &[change(json!({"at":"cells=Sheet1!A1","value":5}))],
    )
    .unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("[1]Ext!B2+'[2]My sheet'!$C2"), "{sheet}");
    assert!(sheet.contains("[1]Ext!B3+'[2]My sheet'!$C3"), "{sheet}");
}

#[test]
fn newer_functions_keep_their_prefix_through_revert_and_typing() {
    let path = Path::new("a.xlsx");
    let before = made(
        "a.xlsx",
        json!({"sheets":[{"rows":[["=_xlfn.FORECAST.LINEAR(1,B1:B2,C1:C2)"]]}]}),
    );
    let after = edit(
        path,
        &before,
        &[change(json!({"at":"cells=Sheet1!A1","value":1}))],
    )
    .unwrap();
    let revert = compare(path, &before, &after)
        .unwrap()
        .remove(0)
        .revert
        .unwrap();
    let back = edit(path, &after, &[revert]).unwrap();
    assert!(part(&back, "xl/worksheets/sheet1.xml").contains("_xlfn.FORECAST.LINEAR("));
    let typed = edit(
        path,
        &before,
        &[change(
            json!({"at":"cells=Sheet1!D1","formula":"=DAYS(2,1)+XOR(TRUE)+SEC(0)+SUM(SORT(B1:B2))"}),
        )],
    )
    .unwrap();
    let sheet = part(&typed, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("_xlfn.DAYS(2,1)+_xlfn.XOR(TRUE)+_xlfn.SEC(0)+SUM(_xlfn._xlws.SORT("),
        "{sheet}"
    );
}

#[test]
fn hidden_rows_stay_hidden_after_many_sized_rows() {
    let bytes = made("a.xlsx", json!({"sheets":[{"rows":[[1]]}]}));
    let bytes = with_part(&bytes, "xl/worksheets/sheet1.xml", |x| {
        let start = x.find("<sheetData>").unwrap();
        let end = x.find("</sheetData>").unwrap();
        let mut rows = String::from("<sheetData>");
        for r in 1..=20_010 {
            let hidden = if r == 20_005 { " hidden=\"1\"" } else { "" };
            rows.push_str(&format!(
                "<row r=\"{r}\" ht=\"14\"{hidden}><c r=\"A{r}\"><v>1</v></c></row>"
            ));
        }
        format!("{}{rows}{}", &x[..start], &x[end..])
    });
    let out = edit(
        Path::new("a.xlsx"),
        &bytes,
        &[change(
            json!({"at":"cells=Sheet1!B1","formula":"=SUBTOTAL(109,A1:A20010)"}),
        )],
    )
    .unwrap();
    let window = cells(Path::new("a.xlsx"), &out, "Sheet1", 1, 1).unwrap();
    assert_eq!(window["cells"]["B1"]["v"], json!(20_009));
}

#[test]
fn a_new_delimited_file_keeps_every_digit_and_sheet() {
    let bytes = made(
        "a.csv",
        json!({"sheets":[{"rows":[[123456789012_u64, 1234567.891234, "a;b;c", true]]}]}),
    );
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        "123456789012,1234567.891234,\"a;b;c\",TRUE\n"
    );
    let two = json!({"sheets":[{"rows":[[1]]},{"rows":[[2]]}]});
    assert!(create(Path::new("a.csv"), &two, &|_| unreachable!()).is_err());
}

#[test]
fn a_delimited_edit_never_changes_how_the_rest_is_read() {
    let path = Path::new("a.csv");
    // A value full of another delimiter must not re-split the file.
    for (source, value) in [
        (&b"a,b\n"[..], "x;y;z;w"),
        (&b"name\nbob\n"[..], "x;y"),
        (&b"a,b\n1,2\n"[..], "p\tq\tr\ts"),
    ] {
        let out = edit(
            path,
            source,
            &[change(json!({"at":"cells=A1","value":value}))],
        )
        .unwrap();
        let model = open(path, &out).unwrap().model;
        assert_eq!(model["sheets"][0]["cells"]["A1"]["text"], json!(value));
        assert!(out.ends_with(&source[source.len() - 2..]), "{out:?}");
    }
    // Writing here would make the whole file read as another encoding.
    let cyrillic = [0xcc, 0xe8, 0xf0, b',', b'1', b'\n'];
    let out = edit(
        path,
        &cyrillic,
        &[change(json!({"at":"cells=A1","value":"ёж"}))],
    );
    assert!(out.is_err(), "{out:?}");
}

#[test]
fn a_typed_line_break_in_one_cell_leaves_other_bytes_alone() {
    let path = Path::new("a.csv");
    let source = b"a;\"b\"\r\n007;\r\n";
    let out = edit(
        path,
        source,
        &[change(json!({"at":"cells=B2","value":"x\ny"}))],
    )
    .unwrap();
    assert_eq!(out, b"a;\"b\"\r\n007;\"x\ny\"\r\n");
}

#[test]
fn a_whole_number_past_fifteen_digits_is_written_as_given() {
    let list = [change(
        json!({"at":"cells=A1","value":12345678901234567890_u64}),
    )];
    let out = edit(Path::new("a.csv"), b"a,b\n", &list).unwrap();
    assert_eq!(out, b"12345678901234567890,b\n");
    let book = made("a.xlsx", json!({"sheets":[{"rows":[[1]]}]}));
    let out = edit(Path::new("a.xlsx"), &book, &list).unwrap();
    let model = open(Path::new("a.xlsx"), &out).unwrap().model;
    assert_eq!(
        model["sheets"][0]["cells"]["A1"]["v"],
        json!("12345678901234567890")
    );
}
