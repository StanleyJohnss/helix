//! New workbooks and delimited files from `{sheets:[{name, rows, widths?}]}`.
use super::{
    book::{Book, COLS, Cell, Formula, ROWS, Sheet, Val, cell_name, parse_date},
    changes, csv, edit, recalc, styles, xml, zip,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashSet, path::Path};

const CELLS: usize = 1_000_000;
const SHEETS: usize = 200;
const HEADER: u32 = 1;
const DATE: u32 = 2;
const MOMENT: u32 = 3;

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="2"><numFmt numFmtId="164" formatCode="yyyy\-mm\-dd"/><numFmt numFmtId="165" formatCode="yyyy\-mm\-dd\ hh:mm"/></numFmts><fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font><font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFF2F2F2"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border><left/><right/><top/><bottom style="thin"><color rgb="FFBFBFBF"/></bottom><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="165" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;

#[derive(Deserialize)]
struct Content {
    sheets: Vec<Input>,
}

#[derive(Deserialize)]
struct Input {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    rows: Vec<Vec<Value>>,
    /// Column widths in points; null or zero keeps the fitted width.
    #[serde(default)]
    widths: Vec<Option<f64>>,
}

fn sheet_name(name: Option<&str>, index: usize, taken: &mut HashSet<String>) -> Result<String> {
    let name = name.map_or_else(|| format!("Sheet{}", index + 1), str::to_owned);
    ensure!(
        !name.trim().is_empty()
            && name.chars().count() <= 31
            && !name.contains(['\\', '/', '?', '*', '[', ']', ':'])
            && !name.starts_with('\'')
            && !name.ends_with('\'')
            && !name.chars().any(char::is_control),
        "{name:?} is not a valid sheet name: use up to 31 characters without \\ / ? * [ ] :"
    );
    ensure!(
        taken.insert(name.to_lowercase()),
        "Two sheets are named {name:?}."
    );
    Ok(name)
}

fn cell(value: &Value) -> Result<Option<Cell>> {
    let mut cell = Cell::default();
    cell.val = match value {
        Value::Null => return Ok(None),
        Value::Bool(b) => Val::Bool(*b),
        Value::Number(n) => Val::Num(n.as_f64().context("That number is too large.")?),
        Value::String(s) if s.is_empty() => return Ok(None),
        Value::String(s) => {
            ensure!(
                s.chars().count() <= super::eval::TEXT,
                "A cell's text is longer than Excel allows."
            );
            if let Some(literal) = s.strip_prefix('\'') {
                Val::Str(literal.into())
            } else if let Some(f) = s.strip_prefix('=').filter(|f| !f.is_empty()) {
                cell.formula = Some(changes::stored_formula(f, None)?);
                cell.stale = true;
                Val::Empty
            } else if let Some(serial) = iso(s) {
                cell.style = if s.len() > 10 { MOMENT } else { DATE };
                Val::Num(serial)
            } else {
                Val::Str(s.as_str().into())
            }
        }
        _ => bail!("A cell takes a string, number, boolean or null."),
    };
    Ok(Some(cell))
}

/// `2026-12-24`, optionally with a time. Other strings stay text.
fn iso(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let shaped = b.len() >= 10
        && b.len() <= 23
        && b.iter().enumerate().take(10).all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    shaped.then(|| parse_date(s, false)).flatten()
}

fn book(content: &Value) -> Result<(Book, Vec<Input>)> {
    let content = Content::deserialize(content)
        .context("Use {sheets:[{name, rows:[[…]], widths?}]} for a spreadsheet.")?;
    ensure!(
        !content.sheets.is_empty() && content.sheets.len() <= SHEETS,
        "A workbook needs between 1 and {SHEETS} sheets."
    );
    let parsed = xml::parse(STYLES.as_bytes())?;
    let mut book = Book {
        styles: styles::parse(&parsed, None),
        ..Book::default()
    };
    let (mut taken, mut total) = (HashSet::new(), 0);
    for (index, input) in content.sheets.iter().enumerate() {
        let mut sheet = Sheet {
            name: sheet_name(input.name.as_deref(), index, &mut taken)?,
            ..Sheet::default()
        };
        ensure!(input.rows.len() <= ROWS as usize, "Too many rows.");
        // A first row of labels above data reads as a header.
        let header = input.rows.len() > 1
            && input.rows[0].iter().all(|v| {
                v.as_str()
                    .is_some_and(|s| !s.is_empty() && !s.starts_with('=') && iso(s).is_none())
            })
            && !input.rows[0].is_empty();
        if header {
            sheet.freeze = (1, 0);
        }
        for (r, row) in input.rows.iter().enumerate() {
            ensure!(row.len() <= COLS as usize, "Too many columns.");
            total += row.len();
            ensure!(total <= CELLS, "Too many cells for a new workbook.");
            for (c, value) in row.iter().enumerate() {
                let Some(mut cell) = cell(value)? else {
                    continue;
                };
                if header && r == 0 {
                    cell.style = HEADER;
                }
                let (r, c) = (r as u32 + 1, c as u32 + 1);
                sheet.rows = sheet.rows.max(r);
                sheet.cols = sheet.cols.max(c);
                sheet.cells.insert((r, c), cell);
            }
        }
        book.sheets.push(sheet);
    }
    recalc::run(&mut book, &HashSet::new());
    Ok((book, content.sheets))
}

fn sheet_xml(book: &Book, sheet: &Sheet, widths: &[Option<f64>], selected: bool) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    );
    let used = cell_name(sheet.rows.max(1), sheet.cols.max(1));
    out.push_str(&format!(
        "<dimension ref=\"A1:{used}\"/><sheetViews><sheetView workbookViewId=\"0\""
    ));
    if selected {
        out.push_str(" tabSelected=\"1\"");
    }
    if sheet.freeze.0 > 0 {
        out.push_str("><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/><selection pane=\"bottomLeft\" activeCell=\"A2\" sqref=\"A2\"/></sheetView></sheetViews>");
    } else {
        out.push_str("/></sheetViews>");
    }
    out.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>");
    let cols = sheet.cols.max(widths.len().min(COLS as usize) as u32);
    let mut fitted = vec![0usize; cols as usize];
    for (&(_, c), cell) in &sheet.cells {
        let shown = book.display(cell);
        let longest = shown.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        let extra = usize::from(cell.style == HEADER);
        fitted[c as usize - 1] = fitted[c as usize - 1].max(longest + extra);
    }
    if cols > 0 {
        out.push_str("<cols>");
        for (i, longest) in fitted.iter().enumerate() {
            let asked = widths
                .get(i)
                .copied()
                .flatten()
                .filter(|w| w.is_finite() && *w > 0.0);
            let width = match asked {
                Some(points) => (points / 0.75 / 7.0).clamp(1.0, 255.0),
                // Letters are often wider than the digits this unit is based on.
                None => (*longest as f64 * 1.15 + 3.0).clamp(10.0, 60.0),
            };
            out.push_str(&format!(
                "<col min=\"{0}\" max=\"{0}\" width=\"{width:.2}\" customWidth=\"1\"/>",
                i + 1
            ));
        }
        out.push_str("</cols>");
    }
    out.push_str("<sheetData>");
    let mut open = 0;
    for (&(r, c), cell) in &sheet.cells {
        if r != open {
            if open != 0 {
                out.push_str("</row>");
            }
            out.push_str(&format!("<row r=\"{r}\">"));
            open = r;
        }
        out.push_str(&edit::cell_xml("", &cell_name(r, c), cell));
    }
    if open != 0 {
        out.push_str("</row>");
    }
    out.push_str("</sheetData><pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/></worksheet>");
    out
}

fn package(book: &Book, inputs: &[Input]) -> Result<Vec<u8>> {
    const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
    const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let mut types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{TYPE}.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"{TYPE}.styles+xml\"/>"
    );
    let mut sheets = String::new();
    let mut links = format!("{HEAD}<Relationships xmlns=\"{PACKAGE}\">");
    let mut parts = Vec::new();
    for (i, (sheet, input)) in book.sheets.iter().zip(inputs).enumerate() {
        let n = i + 1;
        types.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"{TYPE}.worksheet+xml\"/>"));
        sheets.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
            xml::escape(&sheet.name)
        ));
        links.push_str(&format!("<Relationship Id=\"rId{n}\" Type=\"{OFFICE}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
        parts.push((
            format!("xl/worksheets/sheet{n}.xml"),
            sheet_xml(book, sheet, &input.widths, i == 0),
        ));
    }
    types.push_str("</Types>");
    links.push_str(&format!("<Relationship Id=\"rId{}\" Type=\"{OFFICE}/styles\" Target=\"styles.xml\"/></Relationships>", book.sheets.len() + 1));
    let workbook = format!(
        "{HEAD}<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"{OFFICE}\"><bookViews><workbookView/></bookViews><sheets>{sheets}</sheets><calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>"
    );
    let root = format!(
        "{HEAD}<Relationships xmlns=\"{PACKAGE}\"><Relationship Id=\"rId1\" Type=\"{OFFICE}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
    );
    let mut all = vec![
        ("[Content_Types].xml".to_owned(), types),
        ("_rels/.rels".to_owned(), root),
        ("xl/workbook.xml".to_owned(), workbook),
        ("xl/_rels/workbook.xml.rels".to_owned(), links),
        ("xl/styles.xml".to_owned(), STYLES.to_owned()),
    ];
    all.extend(parts);
    zip::pack(&all)
}

fn delimited(book: &Book, input: &Input, delimiter: u8) -> Vec<u8> {
    let sheet = &book.sheets[0];
    let mut out = String::new();
    for (r, row) in input.rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            if c > 0 {
                out.push(delimiter as char);
            }
            let text = match (sheet.cells.get(&(r as u32 + 1, c as u32 + 1)), value) {
                (Some(cell), _) if matches!(cell.formula, Some(Formula::Own(_))) && !cell.stale => {
                    match &cell.val {
                        Val::Num(n) => super::eval::plain_number(*n),
                        _ => book.display(cell),
                    }
                }
                (_, Value::String(s)) => s.strip_prefix('\'').unwrap_or(s).to_owned(),
                // General would round long numbers.
                (Some(cell), Value::Number(n)) => match cell.val {
                    Val::Num(x) if n.is_f64() => super::eval::plain_number(x),
                    _ => n.to_string(),
                },
                (Some(cell), _) => book.display(cell),
                (None, _) => String::new(),
            };
            out.push_str(&csv::field(&text, delimiter, false, delimiter != b'\t'));
        }
        out.push('\n');
    }
    // Excel needs the mark to read anything beyond ASCII.
    if !out.is_ascii() {
        out.insert(0, '\u{feff}');
    }
    out.into_bytes()
}

pub fn create(path: &Path, content: &Value) -> Result<Vec<u8>> {
    let (book, inputs) = book(content)?;
    if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("csv" | "tsv")
    ) {
        ensure!(
            inputs.len() == 1,
            "A CSV or TSV file holds one sheet. Use .xlsx for several."
        );
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("csv") => Ok(delimited(&book, &inputs[0], b',')),
        Some("tsv") => Ok(delimited(&book, &inputs[0], b'\t')),
        _ => package(&book, &inputs),
    }
}
