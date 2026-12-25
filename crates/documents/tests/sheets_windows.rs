//! Rows read one window after another, in any order, match a fresh reading.
use helix_documents::{Windows, cells};
use serde_json::Value;
use std::{io::Write, path::Path};

const BOOK: &str = "book.xlsx";

fn package(sheet: &str, stored: bool) -> Vec<u8> {
    let method = match stored {
        true => zip::CompressionMethod::Stored,
        false => zip::CompressionMethod::Deflated,
    };
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in [
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{rels}"><Relationship Id="r1" Type="{kind}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{main}" xmlns:r="{kind}"><sheets><sheet name="Data" sheetId="1" r:id="r1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{rels}"><Relationship Id="r1" Type="{kind}/worksheet" Target="sheet.xml"/></Relationships>"#
            ),
        ),
        ("xl/sheet.xml", sheet.replace("MAIN", main)),
    ] {
        out.start_file(name, options).unwrap();
        out.write_all(text.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Text that doesn't pack well, so that the part spans many blocks.
fn noise(n: u32) -> String {
    let mut x = n.wrapping_mul(2_654_435_761) | 1;
    let step = |_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        format!("{x:08x}")
    };
    (0..24).map(step).collect()
}

fn check(bytes: &[u8], rows: usize) {
    let path = Path::new(BOOK);
    let mut book = Windows::open(path, bytes.to_vec()).unwrap();
    let step = rows / 7;
    // Ahead, back, over the end, and the same again.
    for i in [0, 1, 5, 2, 6, 3, 7, 4, 0, 6] {
        let (from, to) = (i * step + 1, i * step + 9);
        let kept = book.rows("Data", from, to).unwrap();
        let fresh: Value = cells(path, bytes, "Data", from, to).unwrap();
        assert_eq!(kept, fresh, "rows {from} to {to}");
        if i < 7 {
            let row = kept["cells"][format!("A{from}")]["v"].as_u64();
            assert_eq!(row, Some(from as u64), "row {from}");
        }
    }
}

#[test]
fn windows_in_any_order_match_a_fresh_reading() {
    let rows = 14_000;
    let numbered = |r: u32| {
        let formula = if r == 1 {
            r#"<f t="shared" ref="B1:B14000" si="0">A1*2</f>"#
        } else {
            r#"<f t="shared" si="0"/>"#
        };
        format!(
            "<row r=\"{r}\">\n <c r=\"A{r}\"><v>{r}</v></c><c r=\"B{r}\">{formula}<v>{}</v></c><c r=\"C{r}\" t=\"inlineStr\"><is><t>{}</t></is></c></row>\n",
            r * 2,
            noise(r)
        )
    };
    let body: String = (1..=rows).map(numbered).collect();
    let sheet = format!(
        r#"<worksheet xmlns="MAIN"><cols><col min="1" max="1" width="9"/></cols><sheetData>{body}</sheetData><mergeCells><mergeCell ref="D1:E1"/></mergeCells></worksheet>"#
    );
    for stored in [false, true] {
        let bytes = package(&sheet, stored);
        check(&bytes, rows as usize);
        let far = cells(Path::new(BOOK), &bytes, "Data", 13_000, 13_000).unwrap();
        assert_eq!(far["cells"]["B13000"]["f"], "=A13000*2");
    }
}

#[test]
fn rows_without_numbers_and_with_a_prefix_are_counted_on() {
    let body: String = (1..=14_000u32)
        .map(|r| {
            format!(
                r#"<x:row><x:c><x:v>{r}</x:v></x:c><x:c t="inlineStr"><x:is><x:t>{}</x:t></x:is></x:c></x:row>"#,
                noise(r)
            )
        })
        .collect();
    let sheet =
        format!(r#"<x:worksheet xmlns:x="MAIN"><x:sheetData>{body}</x:sheetData></x:worksheet>"#);
    check(&package(&sheet, false), 14_000);
}

#[test]
fn a_row_out_of_order_hides_nothing_that_a_fresh_reading_shows() {
    // Row 9,000 comes early, and 5 comes late.
    let mut order: Vec<u32> = (1..=20_000).filter(|r| *r != 5 && *r != 9_000).collect();
    order.insert(100, 9_000);
    order.insert(15_000, 5);
    let body: String = order
        .iter()
        .map(|r| {
            format!(
                r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}" t="inlineStr"><is><t>{}</t></is></c></row>"#,
                noise(*r)
            )
        })
        .collect();
    let sheet = format!(r#"<worksheet xmlns="MAIN"><sheetData>{body}</sheetData></worksheet>"#);
    let bytes = package(&sheet, false);
    let path = Path::new(BOOK);
    let mut book = Windows::open(path, bytes.clone()).unwrap();
    for from in [19_000, 8_995, 1, 12_000, 8_995, 14_998] {
        let kept = book.rows("Data", from, from + 9).unwrap();
        assert_eq!(kept, cells(path, &bytes, "Data", from, from + 9).unwrap());
    }
}

#[test]
fn a_shared_formula_defined_twice_reads_the_same_after_scrolling_back() {
    let body: String = (1..=8_000u32)
        .map(|r| {
            let formula = match r {
                1 => r#"<f t="shared" ref="B1:B4000" si="0">A1*2</f>"#,
                4_001 => r#"<f t="shared" ref="B4001:B8000" si="0">A4001*3</f>"#,
                _ => r#"<f t="shared" si="0"/>"#,
            };
            format!(
                r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}">{formula}<v>1</v></c><c r="C{r}" t="inlineStr"><is><t>{}</t></is></c></row>"#,
                noise(r)
            )
        })
        .collect();
    let sheet = format!(r#"<worksheet xmlns="MAIN"><sheetData>{body}</sheetData></worksheet>"#);
    let mut book = Windows::open(Path::new(BOOK), package(&sheet, false)).unwrap();
    for (row, by) in [(3_000, 2), (7_000, 3), (3_000, 2), (7_900, 3), (1, 2)] {
        let rows = book.rows("Data", row, row).unwrap();
        let formula = &rows["cells"][format!("B{row}")]["f"];
        assert_eq!(*formula, format!("=A{row}*{by}"));
    }
}

#[test]
fn text_in_whole_books_counts_as_weight() {
    let text = format!("a,b\n{}\n", "x".repeat(900_000));
    let book = Windows::open(Path::new("a.csv"), text.into_bytes()).unwrap();
    assert!(book.weight() > 900_000);
}

#[test]
fn a_formula_without_a_value_is_calculated_when_its_row_is_reached() {
    let body: String = (1..=5_000u32)
        .map(|r| {
            let value = if r == 4_000 { "" } else { "<v>1</v>" };
            format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><f>A{r}+1</f>{value}</c></row>"#)
        })
        .collect();
    let sheet = format!(r#"<worksheet xmlns="MAIN"><sheetData>{body}</sheetData></worksheet>"#);
    let bytes = package(&sheet, false);
    let mut book = Windows::open(Path::new(BOOK), bytes).unwrap();
    assert_eq!(book.rows("Data", 1, 2).unwrap()["cells"]["B1"]["v"], 1);
    let rows = book.rows("Data", 3_999, 4_001).unwrap();
    assert_eq!(rows["cells"]["B4000"]["v"], 4_001);
    assert_eq!(
        book.rows("data", 4_000, 4_000).unwrap()["cells"]["B4000"]["v"],
        4_001
    );
}
