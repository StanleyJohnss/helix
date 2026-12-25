//! The viewer model, the text Astra reads, and search.
use super::{
    book::{Book, COLS, Cell, ROWS, Rect, Sheet, Val},
    conditional::Overlay,
    formula,
};
use crate::{Excerpt, Location, Match, address::Place};
use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

/// Rows of each sheet in the opening model.
pub const HEAD: u32 = 400;
/// Rows one window may return.
pub const WINDOW: u32 = 5_000;
/// Blank columns that start a new line in the text form.
const GAP: u32 = 24;

/// A plain location. Only the characters that would break parsing are escaped.
pub fn place(sheet: &str, rect: Rect) -> String {
    let sheet = sheet.replace('%', "%25").replace('&', "%26");
    format!("cells={sheet}!{}", rect.name())
}

/// The formula as shown, with its `=`.
pub fn formula_of(sheet: &Sheet, row: u32, col: u32, cell: &Cell) -> Option<String> {
    let text = sheet.text_formula(row, col, cell)?;
    Some(format!("={}", formula::for_people(&text)))
}

pub fn blank(cell: &Cell) -> bool {
    cell.val == Val::Empty && cell.formula.is_none() && !cell.stale
}

pub fn value_json(val: &Val) -> Value {
    match val {
        Val::Empty => Value::Null,
        Val::Num(n) if n.fract() == 0.0 && n.abs() < 9e15 => json!(*n as i64),
        Val::Num(n) => json!(n),
        Val::Str(s) => json!(&**s),
        Val::Bool(b) => json!(b),
        Val::Err(e) => json!(&**e),
    }
}

fn cell_json(book: &Book, sheet: &Sheet, row: u32, col: u32, cell: &Cell) -> Value {
    let xf = book.styles.xf(cell.style);
    let kind = match cell.val {
        Val::Num(_) if xf.date => "d",
        Val::Num(_) => "n",
        Val::Str(_) => "s",
        Val::Bool(_) => "b",
        Val::Err(_) => "e",
        Val::Empty if cell.stale => "n",
        Val::Empty => "s",
    };
    let mut out = Map::new();
    out.insert("v".into(), value_json(&cell.val));
    out.insert("t".into(), json!(kind));
    out.insert("text".into(), json!(book.display(cell)));
    if let Some(f) = formula_of(sheet, row, col, cell) {
        out.insert("f".into(), json!(f));
    }
    if let Some(look) = xf.look {
        out.insert("s".into(), json!(look));
    }
    if cell.stale {
        out.insert("stale".into(), json!(true));
    }
    Value::Object(out)
}

pub fn window(
    book: &Book,
    formats: &Overlay,
    index: usize,
    from: u32,
    to: u32,
) -> (Value, [u32; 2]) {
    let sheet = &book.sheets[index];
    let from = from.clamp(1, ROWS);
    let to = to.min(ROWS).min(from.saturating_add(WINDOW - 1));
    let mut cells = Map::new();
    if from <= to {
        for (&(r, c), cell) in sheet.cells.range((from, 0)..=(to, COLS)) {
            if blank(cell) && !book.styles.xf(cell.style).painted {
                continue;
            }
            cells.insert(
                super::book::cell_name(r, c),
                cell_json(book, sheet, r, c, cell),
            );
        }
    }
    if from <= to {
        let painted = formats.cells.range((index, from, 0)..=(index, to, COLS));
        for (&(_, r, c), &look) in painted {
            let cell = cells
                .entry(super::book::cell_name(r, c))
                .or_insert_with(|| json!({"v": null, "t": "s", "text": ""}));
            cell["s"] = json!(look);
        }
    }
    (Value::Object(cells), [from, to])
}

fn sizes(of: &std::collections::BTreeMap<u32, f64>, limit: u32) -> Value {
    Value::Object(
        of.range(..=limit)
            .map(|(k, v)| (k.to_string(), json!((v * 100.0).round() / 100.0)))
            .collect(),
    )
}

pub fn model(book: &Book, formats: &Overlay, charts: Vec<Vec<Value>>) -> Value {
    let mut charts = charts.into_iter();
    let sheets: Vec<Value> = book
        .sheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| {
            let last = sheet.rows.min(HEAD);
            let (cells, _) = window(book, formats, index, 1, last);
            let mut out = Map::new();
            out.insert("name".into(), json!(sheet.name));
            if sheet.hidden {
                out.insert("hidden".into(), json!(true));
            }
            out.insert("rows".into(), json!(sheet.rows));
            out.insert("cols".into(), json!(sheet.cols));
            let widths = sizes(&sheet.widths, sheet.cols.saturating_add(64).min(COLS));
            if widths.as_object().is_some_and(|w| !w.is_empty()) {
                out.insert("widths".into(), widths);
            }
            if !sheet.heights.is_empty() {
                out.insert("heights".into(), sizes(&sheet.heights, ROWS));
            }
            if !sheet.merges.is_empty() {
                let merges: Vec<String> = sheet.merges.iter().map(Rect::name).collect();
                out.insert("merges".into(), json!(merges));
            }
            if sheet.freeze != (0, 0) {
                let (rows, cols) = sheet.freeze;
                out.insert("freeze".into(), json!({"rows": rows, "cols": cols}));
            }
            if let Some(charts) = charts.next().filter(|c| !c.is_empty()) {
                out.insert("charts".into(), json!(charts));
            }
            out.insert("window".into(), json!([1, last]));
            out.insert("cells".into(), cells);
            Value::Object(out)
        })
        .collect();
    json!({
        "kind": if book.csv { "csv" } else { "xlsx" },
        "styles": book.styles.looks.iter().chain(&formats.looks).collect::<Vec<_>>(),
        "sheets": sheets,
    })
}

/// What one cell says in the text form.
pub fn describe(book: &Book, sheet: &Sheet, row: u32, col: u32, cell: &Cell) -> String {
    let flat = |s: String| s.replace('\r', "").replace('\n', "\\n").replace('\t', " ");
    match formula_of(sheet, row, col, cell) {
        Some(f) if cell.stale => flat(format!("{f} → (stale)")),
        Some(f) => flat(format!("{f} → {}", book.display(cell))),
        None if cell.stale => "(stale)".into(),
        None => flat(book.display(cell)),
    }
}

/// Lines of one row: (columns covered, text).
fn lines(book: &Book, sheet: &Sheet, row: u32, cols: (u32, u32)) -> Vec<(Rect, String)> {
    let mut out: Vec<(Rect, String)> = Vec::new();
    for (&(r, c), cell) in sheet.cells.range((row, cols.0)..=(row, cols.1)) {
        if blank(cell) {
            continue;
        }
        let text = describe(book, sheet, r, c, cell);
        match out.last_mut().filter(|l| c - l.0.c2 <= GAP) {
            Some((rect, line)) => {
                line.extend(std::iter::repeat_n('\t', (c - rect.c2) as usize));
                line.push_str(&text);
                rect.c2 = c;
            }
            None => out.push((Rect::one(r, c), text)),
        }
    }
    out
}

fn next_row(sheet: &Sheet, from: u32, cols: (u32, u32), last: u32) -> Option<u32> {
    if from > last {
        return None;
    }
    sheet
        .cells
        .range((from, 0)..=(last, COLS))
        .find(|(k, cell)| (cols.0..=cols.1).contains(&k.1) && !blank(cell))
        .map(|(k, _)| k.0)
}

pub fn read(book: &Book, at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    let total = book.sheets.iter().map(|s| s.rows as usize).sum();
    // (sheet, area, whether later sheets follow)
    let (mut index, mut area, onwards) = match at.map(|a| &a.place) {
        None | Some(Place::Whole) => (0, Rect::new((1, 1), (ROWS, COLS)), true),
        Some(Place::Cells(name, a, b)) => {
            let area = Rect::new((a.0 as u32, a.1 as u32), (b.0 as u32, b.1 as u32));
            let onwards = area.r2 == ROWS && area.c2 == COLS;
            (book.sheet_named(name)?, area, onwards)
        }
        Some(_) => bail!("Use a location such as cells=Sheet1!A1:D20 in a spreadsheet."),
    };
    let mut out = String::new();
    let mut shown = false;
    loop {
        let sheet = &book.sheets[index];
        let hidden = if sheet.hidden { ", hidden" } else { "" };
        let header = format!(
            "## {} ({} rows, {} columns{hidden})\n",
            sheet.name, sheet.rows, sheet.cols
        );
        let cols = (area.c1, area.c2);
        let here = |row: u32| {
            let end = if onwards {
                (ROWS, COLS)
            } else {
                (area.r2, area.c2)
            };
            place(&sheet.name, Rect::new((row, area.c1), end))
        };
        if shown && out.len() + header.len() > limit {
            return Ok(Excerpt {
                text: out,
                next: Some(here(area.r1)),
                total,
            });
        }
        push_cut(&mut out, &header, limit);
        let mut from = area.r1;
        while let Some(row) = next_row(sheet, from, cols, area.r2) {
            let block: String = lines(book, sheet, row, cols)
                .into_iter()
                .map(|(rect, text)| {
                    format!("{}\t{text}\n", place(&sheet.name, Rect::one(row, rect.c1)))
                })
                .collect();
            if out.len() + block.len() > limit {
                let next = if shown {
                    Some(here(row))
                } else {
                    // One row is longer than the limit: cut it and move on.
                    push_cut(&mut out, &block, limit);
                    next_row(sheet, row + 1, cols, area.r2)
                        .map(here)
                        .or_else(|| {
                            let after = book.sheets.get(index + 1).filter(|_| onwards)?;
                            Some(place(&after.name, Rect::new((1, 1), (ROWS, COLS))))
                        })
                };
                return Ok(Excerpt {
                    text: out,
                    next,
                    total,
                });
            }
            out.push_str(&block);
            shown = true;
            from = row + 1;
        }
        index += 1;
        if !onwards || index >= book.sheets.len() {
            return Ok(Excerpt {
                text: out,
                next: None,
                total,
            });
        }
        area = Rect::new((1, 1), (ROWS, COLS));
    }
}

fn push_cut(out: &mut String, text: &str, limit: usize) {
    let mut end = limit.saturating_sub(out.len()).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&text[..end]);
}

pub fn search(book: &Book, query: &str, limit: usize) -> Vec<Match> {
    let query = query.to_lowercase();
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let has = |s: &str| s.to_lowercase().contains(&query);
    for sheet in &book.sheets {
        for (&(r, c), cell) in &sheet.cells {
            if out.len() >= limit {
                return out;
            }
            if blank(cell) {
                continue;
            }
            let shown = book.display(cell);
            let formula = formula_of(sheet, r, c, cell);
            let raw = match &cell.val {
                Val::Num(n) => super::eval::plain_number(*n),
                _ => String::new(),
            };
            if has(&shown) || has(&raw) || formula.as_deref().is_some_and(has) {
                let text = match formula {
                    Some(f) => format!("{shown} ({f})"),
                    None => shown,
                };
                out.push(Match {
                    at: place(&sheet.name, Rect::one(r, c)),
                    text,
                });
            }
        }
    }
    out
}
