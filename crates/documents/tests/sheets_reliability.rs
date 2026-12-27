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
        let entry_name = entry.name().unwrap().into_owned();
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
fn text_dates_and_serials_use_the_same_calendar_after_editing() {
    let path = Path::new("a.xlsx");
    let bytes = made("a.xlsx", json!({"sheets":[{"rows":[["'1904-01-02"]]}]}));
    for (date1904, jan_2_1904, day_sixty, last) in [
        (false, 1463, "1900-02-29", 2_958_465),
        (true, 1, "1904-03-01", 2_957_003),
    ] {
        let bytes = with_part(&bytes, "xl/workbook.xml", |x| {
            x.replace(
                "<bookViews>",
                &format!(r#"<workbookPr date1904="{date1904}"/><bookViews>"#),
            )
        });
        let cases = [
            ("=DATE(1904,1,2)", json!(jan_2_1904)),
            ("=--A1", json!(jan_2_1904)),
            ("=SUM(\"1904-01-02\")", json!(jan_2_1904)),
            ("=COUNTIF(A1:A1,DATE(1904,1,2))", json!(1)),
            ("=TEXT(60,\"yyyy-mm-dd\")", json!(day_sixty)),
            ("=DATE(9999,12,31)", json!(last)),
            ("=YEAR(DATE(9999,12,31)+1)", json!("#NUM!")),
            ("=DATE(9999,12,32)", json!("#NUM!")),
            ("=DATE(10000,0,1)", json!("#NUM!")),
        ];
        let formulas: Vec<_> = cases.iter().map(|(f, _)| json!([f])).collect();
        let insert = change(json!({"at":"cells=B1","values":formulas}));
        let out = edit(path, &bytes, &[insert]).unwrap();
        let shown = cells(path, &out, "Sheet1", 1, cases.len()).unwrap();
        for (i, (formula, expected)) in cases.iter().enumerate() {
            assert_eq!(
                &shown["cells"][format!("B{}", i + 1)]["v"],
                expected,
                "{formula}, date1904={date1904}"
            );
        }
    }
}

#[test]
fn formula_errors_keep_their_type_through_recalculation() {
    let path = Path::new("a.xlsx");
    let errors = ["#REF!", "#VALUE!", "#DIV/0!", "#N/A", "#NAME?"];
    let rows: Vec<_> = (1..=errors.len())
        .map(|i| {
            json!([
                1,
                format!("=SUM(A{i}:A{i})+1"),
                format!("=IFNA(B{i},7)"),
                format!("=IFERROR(B{i},9)"),
                format!("=TEXTJOIN(A{i},TRUE,\"a\",\"b\")")
            ])
        })
        .collect();
    let bytes = made("a.xlsx", json!({"sheets":[{"rows":rows}]}));
    let values: Vec<_> = errors.iter().map(|e| json!([e])).collect();
    let out = edit(
        path,
        &bytes,
        &[change(json!({"at":"cells=A1:A5","values":values}))],
    )
    .unwrap();
    let shown = cells(path, &out, "Sheet1", 1, 5).unwrap();
    for (i, error) in errors.iter().enumerate() {
        let row = i + 1;
        for column in ["B", "E"] {
            let cell = &shown["cells"][format!("{column}{row}")];
            assert_eq!(cell["t"], "e", "{column}{row}: {cell}");
            assert_eq!(&cell["v"], error);
        }
        let expected = if *error == "#N/A" {
            json!(7)
        } else {
            json!(error)
        };
        assert_eq!(shown["cells"][format!("C{row}")]["v"], expected);
        assert_eq!(shown["cells"][format!("D{row}")]["v"], 9);
    }
}

#[test]
fn undo_targets_the_same_sheet_when_its_name_contains_two_apostrophes() {
    let path = Path::new("a.xlsx");
    let before = made(
        "a.xlsx",
        json!({"sheets":[
            {"name":"Дані О'Ніл", "rows":[[11],[99]]},
            {"name":"Дані О''Ніл", "rows":[[4],[5]]},
            {"name":"Итоги", "rows":[["=SUM('дані О''''Ніл'!$A$1:A2)"]]}
        ]}),
    );
    let edited = edit(
        path,
        &before,
        &[change(json!({"at":"cells='Дані О''''Ніл'!A2","value":8}))],
    )
    .unwrap();
    assert_eq!(
        cells(path, &edited, "Итоги", 1, 1).unwrap()["cells"]["A1"]["v"],
        12
    );
    let undo: Vec<_> = compare(path, &before, &edited)
        .unwrap()
        .into_iter()
        .filter_map(|d| d.revert)
        .collect();
    let back = edit(path, &edited, &undo).unwrap();
    let remaining = compare(path, &before, &back).unwrap();
    assert!(remaining.is_empty(), "{remaining:?}");
}

#[test]
fn typing_the_displayed_formula_keeps_quoted_names_and_string_literals() {
    let path = Path::new("a.xlsx");
    let formula = r#"=IFNA('_xlfn.売上'!A1,"_xlpm.price")"#;
    let bytes = made(
        "a.xlsx",
        json!({"sheets":[
            {"name":"_xlfn.売上","rows":[["=NA()"]]},
            {"name":"Summary","rows":[[formula]]}
        ]}),
    );
    let shown = cells(path, &bytes, "Summary", 1, 1).unwrap();
    let cell = &shown["cells"]["A1"];
    assert_eq!(cell["f"], formula);
    let out = edit(
        path,
        &bytes,
        &[change(json!({"at":"cells=Summary!A1","formula":cell["f"]}))],
    )
    .unwrap();
    assert_eq!(
        cells(path, &out, "Summary", 1, 1).unwrap()["cells"]["A1"]["v"],
        "_xlpm.price"
    );
}

#[test]
fn breaking_a_cross_sheet_cycle_refreshes_its_dependents() {
    let path = Path::new("a.xlsx");
    let bytes = made(
        "a.xlsx",
        json!({"sheets":[
            {"name":"План","rows":[[3, "=Итого!A1*2", "=IF(FALSE,A1,9)"]]},
            {"name":"Итого","rows":[["=План!A1+1", "=SUM(A1:A2)"],[8]]}
        ]}),
    );
    let looped = edit(
        path,
        &bytes,
        &[change(json!({"at":"cells=План!A1","formula":"=Итого!A1"}))],
    )
    .unwrap();
    let shown = open(path, &looped).unwrap().model;
    for sheet in shown["sheets"].as_array().unwrap() {
        for at in ["A1", "B1"] {
            assert_eq!(sheet["cells"][at]["stale"], true);
            assert!(sheet["cells"][at]["v"].is_null());
        }
    }
    assert_eq!(shown["sheets"][0]["cells"]["C1"]["v"], 9);
    let repaired = edit(
        path,
        &looped,
        &[change(json!({"at":"cells=План!A1","value":6}))],
    )
    .unwrap();
    let shown = open(path, &repaired).unwrap().model;
    assert_eq!(shown["sheets"][0]["cells"]["B1"]["v"], 14);
    assert_eq!(shown["sheets"][1]["cells"]["B1"]["v"], 15);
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

#[test]
fn ranges_of_one_length_stay_one_length_whatever_their_width() {
    check(
        json!([["x", "x", 4], ["x", "y", 2], ["y", "x", 2]]),
        &[
            ("=SUMPRODUCT((D!A1:B60000=\"x\")*(D!C1:C60000))", json!(12)),
            ("=SUMPRODUCT((D!A1:B60000=\"\")*1)", json!(119_994)),
            ("=SUMPRODUCT((D!A:A=\"\")*1)", json!(1_048_573)),
            ("=SUMPRODUCT(--(D!A:A<>\"\"),D!C:C)", json!(8)),
            (
                "=SUMPRODUCT((D!A1:A60000=\"x\")*(D!C1:C60000)*(D!D1:D60000=\"\"))",
                json!(6),
            ),
            ("=SUMPRODUCT((D!A1:A5=D!A1:A3)*1)", json!("#N/A")),
        ],
    );
}

#[test]
fn many_formulas_over_long_empty_ranges_all_get_values() {
    let formula = "=SUMPRODUCT((D!$A$1:$A$50000=\"x\")*(D!$B$1:$B$50000))";
    let path = Path::new("a.xlsx");
    let bytes = made(
        "a.xlsx",
        json!({"sheets":[{"name":"D","rows":[["x",1],["y",2],["x",3]]},{"name":"F","rows":vec![[formula]; 1000]}]}),
    );
    // A window holds part of the sheet.
    for top in (1..=1000).step_by(100) {
        let window = cells(path, &bytes, "F", top, top + 99).unwrap();
        for row in top..top + 100 {
            let cell = &window["cells"][format!("A{row}")];
            assert_eq!(cell["v"], json!(4), "A{row} {cell}");
            assert_ne!(cell["stale"], json!(true), "A{row}");
        }
    }
}

#[test]
fn a_long_number_reverts_to_a_number_unless_digits_would_be_lost() {
    let path = Path::new("a.xlsx");
    let before = made(
        "a.xlsx",
        json!({"sheets":[{"rows":[[1234567890123450_u64, 1000000000000000_u64, "=SUM(A1:B1)"]]}]}),
    );
    let after = edit(
        path,
        &before,
        &[change(json!({"at":"cells=Sheet1!A1:B1","values":[[5, 6]]}))],
    )
    .unwrap();
    let reverts: Vec<Change> = compare(path, &before, &after)
        .unwrap()
        .into_iter()
        .filter_map(|d| d.revert)
        .collect();
    let back = edit(path, &after, &reverts).unwrap();
    let model = open(path, &back).unwrap().model;
    let cells = &model["sheets"][0]["cells"];
    assert_eq!(cells["A1"]["t"], json!("n"));
    assert_eq!(cells["B1"]["t"], json!("n"));
    assert_eq!(cells["C1"]["v"], json!(2_234_567_890_123_450_u64));
    // A delimited file takes the digits as given.
    let out = edit(
        Path::new("a.csv"),
        b"a,b\n",
        &[change(
            json!({"at":"cells=A1","value":1234567890123450_u64}),
        )],
    )
    .unwrap();
    assert_eq!(out, b"1234567890123450,b\n");
}

#[test]
fn deleting_from_a_delimited_file_quotes_what_would_resplit_it() {
    let path = Path::new("a.csv");
    let drop = |source: &str, at: &str| {
        let list = [change(json!({"at":at,"delete":true}))];
        String::from_utf8(edit(path, source.as_bytes(), &list).unwrap()).unwrap()
    };
    let prices = "Name;Price\nA;1,5\nB;2,5\n";
    assert_eq!(drop(prices, "cells=1:1"), "A;\"1,5\"\nB;\"2,5\"\n");
    assert_eq!(drop(prices, "cells=A:A"), "Price\n\"1,5\"\n\"2,5\"\n");
    assert_eq!(
        drop("id,tags\n1,a|b|c\n2,d|e|f\n", "cells=1:1"),
        "1,\"a|b|c\"\n2,\"d|e|f\"\n"
    );
    assert_eq!(
        drop("id,when\n1,a;b\n2,c;d\n", "cells=A:A"),
        "when\n\"a;b\"\n\"c;d\"\n"
    );
    // What already reads as meant keeps its bytes.
    let out = edit(
        path,
        b"Name;Price\nA;1,5\nB;2,5\n",
        &[change(json!({"at":"cells=A1:B1","values":[[null, null]]}))],
    )
    .unwrap();
    assert_eq!(out, b";\nA;1,5\nB;2,5\n");
    // A cleared header that tips the guess gets the same quoting.
    let out = edit(
        path,
        b"a;b\n1,2,3;x\n4,5,6;y\n",
        &[change(json!({"at":"cells=A1:B1","values":[["a", null]]}))],
    )
    .unwrap();
    assert_eq!(
        open(path, &out).unwrap().model["sheets"][0]["cells"]["A2"]["text"],
        json!("1,2,3")
    );
}

#[test]
fn remainders_of_very_large_whole_numbers_are_exact() {
    check(
        json!([[1]]),
        &[
            ("=MOD(999999999999999,2)", json!(1)),
            ("=MOD(1000000000000001,10)", json!(1)),
            ("=MOD(-999999999999999,2)", json!(1)),
            ("=MOD(999999999999999,-2)", json!(-1)),
        ],
    );
}

#[test]
fn lambda_helpers_and_their_parameters_are_spelled_as_excel_stores_them() {
    let path = Path::new("a.xlsx");
    let book = made("a.xlsx", json!({"sheets":[{"rows":[[1]]}]}));
    let typed = "=LET(x,A1,f,LAMBDA(y,y+x),f(x))+SUM(MAP(A1:A2,LAMBDA(v,v*2)))+REDUCE(0,A1,LAMBDA(a,b,a+b))";
    let out = edit(
        path,
        &book,
        &[change(json!({"at":"cells=Sheet1!B1","formula":typed}))],
    )
    .unwrap();
    let sheet = part(&out, "xl/worksheets/sheet1.xml");
    let stored = "_xlfn.LET(_xlpm.x,A1,_xlpm.f,_xlfn.LAMBDA(_xlpm.y,_xlpm.y+_xlpm.x),_xlpm.f(_xlpm.x))+SUM(_xlfn.MAP(A1:A2,_xlfn.LAMBDA(_xlpm.v,_xlpm.v*2)))+_xlfn.REDUCE(0,A1,_xlfn.LAMBDA(_xlpm.a,_xlpm.b,_xlpm.a+_xlpm.b))";
    assert!(sheet.contains(stored), "{sheet}");
    let model = open(path, &out).unwrap().model;
    assert_eq!(model["sheets"][0]["cells"]["B1"]["f"], json!(typed));
}

#[test]
fn undoing_a_cleared_cell_ignores_the_row_style() {
    let path = Path::new("a.xlsx");
    let bytes = made(
        path.to_str().unwrap(),
        json!({"sheets":[{"rows":[[1],[0.1]]}]}),
    );
    // The third style of a new workbook is a date.
    let bytes = with_part(&bytes, "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("<row r=\"2\">", "<row r=\"2\" s=\"2\" customFormat=\"1\">")
    });
    let cleared = edit(
        path,
        &bytes,
        &[change(json!({"at": "cells=A2", "value": null}))],
    )
    .unwrap();
    let undo: Vec<Change> = compare(path, &bytes, &cleared)
        .unwrap()
        .into_iter()
        .filter_map(|d| d.revert)
        .collect();
    let back = edit(path, &cleared, &undo).unwrap();
    let cell = cells(path, &back, "Sheet1", 2, 2).unwrap();
    assert_eq!(cell["cells"]["A2"]["text"], "0.1");
}

#[test]
fn a_quoted_line_break_is_not_the_line_ending() {
    let path = Path::new("a.csv");
    let run = |source: &str, value: Value| {
        String::from_utf8(edit(path, source.as_bytes(), &[change(value)]).unwrap()).unwrap()
    };
    let source = "\"two\nlines\",b\r\n1,2\r\n";
    assert_eq!(
        run(source, json!({"at": "cells=a!A3", "value": "x"})),
        format!("{source}x\r\n")
    );
    assert_eq!(
        run(source, json!({"at": "cells=a!2:2", "insert": "before"})),
        "\"two\nlines\",b\r\n,\r\n1,2\r\n"
    );
}
