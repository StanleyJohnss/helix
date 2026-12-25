//! Cell by cell differences, each undoable through `edit` where that is exact.
use super::{
    book::{Book, Cell, Formula, Rect, Sheet, Val},
    changes,
    model::{blank, describe, place, value_json},
};
use crate::{Change, Difference};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Differences listed one by one before blocks are joined.
const SINGLE: usize = 500;
/// The largest block that can still be undone at once.
const BLOCK: u64 = 10_000;

struct Cellwise {
    row: u32,
    col: u32,
    change: &'static str,
    before: Option<String>,
    after: Option<String>,
    /// What `edit` has to write to bring the old content back.
    undo: Option<Undo>,
}

#[derive(Clone)]
enum Undo {
    Formula(String),
    Value(Value),
}

/// Cheap equality of stored content, so that unchanged cells are never
/// formatted. `false` only means they need a closer look.
fn same(books: (&Book, &Book), sheets: (&Sheet, &Sheet), a: &Cell, b: &Cell) -> bool {
    let formula = match (&a.formula, &b.formula) {
        (Some(Formula::Shared(x)), Some(Formula::Shared(y))) => {
            let master =
                |sheet: &Sheet, si| sheet.shared.get(si).map(|m| (m.text.clone(), m.row, m.col));
            master(sheets.0, x) == master(sheets.1, y)
        }
        (x, y) => x == y,
    };
    formula
        && a.val == b.val
        && a.raw == b.raw
        && a.stale == b.stale
        && books.0.styles.xf(a.style).code == books.1.styles.xf(b.style).code
}

/// The old content as a `value`, escaped where typing it would change it.
fn old_value(book: &Book, cell: &Cell, style: u32) -> Value {
    let text = match (&cell.raw, &cell.val) {
        (Some(raw), _) => raw.to_string(),
        (None, Val::Str(s)) => s.to_string(),
        (None, other) => return value_json(other),
    };
    let xf = book.styles.xf(style);
    let reread = text.is_empty()
        || text.starts_with(['=', '\''])
        || changes::coerce(&text, xf.date, xf.percent, book.date1904)
            != Val::Str(text.as_str().into());
    json!(if reread { format!("'{text}") } else { text })
}

fn differ(books: (&Book, &Book), sheets: (&Sheet, &Sheet)) -> Vec<Cellwise> {
    let (before, after) = books;
    let mut old_cells = sheets.0.cells.iter().filter(|c| !blank(c.1)).peekable();
    let mut new_cells = sheets.1.cells.iter().filter(|c| !blank(c.1)).peekable();
    let mut out = Vec::new();
    // Both maps are ordered, so one pass pairs the cells.
    loop {
        let (row, col) = match (old_cells.peek(), new_cells.peek()) {
            (Some(a), Some(b)) => *a.0.min(b.0),
            (Some(a), None) => *a.0,
            (None, Some(b)) => *b.0,
            (None, None) => break,
        };
        let old = old_cells.next_if(|c| *c.0 == (row, col)).map(|c| c.1);
        let new = new_cells.next_if(|c| *c.0 == (row, col)).map(|c| c.1);
        if let (Some(a), Some(b)) = (old, new)
            && same(books, sheets, a, b)
        {
            continue;
        }
        let text = |book: &Book, sheet: &Sheet, cell: Option<&Cell>| {
            cell.map(|c| describe(book, sheet, row, col, c))
        };
        // As the file holds it, so that writing it back loses no prefix.
        let formula = |sheet: &Sheet, cell: Option<&Cell>| {
            let text = cell.and_then(|c| sheet.text_formula(row, col, c))?;
            Some(format!("={text}"))
        };
        let (old_text, new_text) = (text(before, sheets.0, old), text(after, sheets.1, new));
        let (old_f, new_f) = (formula(sheets.0, old), formula(sheets.1, new));
        let val = |c: Option<&Cell>| c.map(|c| (c.val.clone(), c.raw.clone()));
        let content = old_f != new_f || (old_f.is_none() && val(old) != val(new));
        if !content && old_text == new_text && val(old) == val(new) {
            continue;
        }
        let change = match (old, new) {
            (None, _) => "added",
            (_, None) => "removed",
            _ => "changed",
        };
        // Part of an array formula cannot be written on its own.
        let array = |sheet: &Sheet| {
            sheet
                .arrays
                .iter()
                .any(|a| a.size() > 1 && a.contains(row, col))
        };
        let undo = (content && !array(sheets.0) && !array(sheets.1)).then(|| {
            let style = sheets
                .1
                .cells
                .get(&(row, col))
                .map_or_else(|| sheets.1.inherited_style(row, col), |c| c.style);
            match (old_f, old) {
                (Some(f), _) => Undo::Formula(f),
                (None, Some(cell)) => Undo::Value(old_value(after, cell, style)),
                (None, None) => Undo::Value(Value::Null),
            }
        });
        out.push(Cellwise {
            row,
            col,
            change,
            before: old_text,
            after: new_text,
            undo,
        });
    }
    out
}

fn difference(sheet: &str, rect: Rect, change: &'static str) -> Difference {
    Difference {
        at: place(sheet, rect),
        change,
        before: None,
        after: None,
        label: format!("{sheet} · {}", rect.name()),
        revert: None,
    }
}

fn single(sheet: &str, cell: Cellwise) -> Difference {
    let rect = Rect::one(cell.row, cell.col);
    let mut out = difference(sheet, rect, cell.change);
    out.before = cell.before;
    out.after = cell.after;
    out.revert = cell.undo.map(|undo| {
        let mut change = Change {
            at: Some(out.at.clone()),
            ..Change::default()
        };
        match undo {
            Undo::Formula(f) => change.formula = Some(f),
            Undo::Value(v) => change.value = Some(v),
        }
        change
    });
    out
}

/// Joins neighbouring cells with the same kind of change into rectangles.
fn blocks(sheet: &str, cells: Vec<Cellwise>) -> Vec<Difference> {
    // (first column, last column, kind, undoable) of a run in one row. Results
    // that only follow from other cells stay apart from what can be undone.
    type Run = (u32, u32, &'static str, bool);
    let mut runs: Vec<(u32, Run, Vec<Cellwise>)> = Vec::new();
    for cell in cells {
        match runs.last_mut() {
            Some((row, run, members))
                if *row == cell.row
                    && run.1 + 1 == cell.col
                    && run.2 == cell.change
                    && run.3 == cell.undo.is_some() =>
            {
                run.1 = cell.col;
                members.push(cell);
            }
            _ => {
                let run = (cell.col, cell.col, cell.change, cell.undo.is_some());
                runs.push((cell.row, run, vec![cell]));
            }
        }
    }
    // Open rectangles by run shape: (first row, last row, cells by row).
    let mut open: BTreeMap<Run, (u32, u32, Vec<Vec<Cellwise>>)> = BTreeMap::new();
    let mut closed = Vec::new();
    for (row, run, members) in runs {
        match open.get_mut(&run) {
            Some(block) if block.1 + 1 == row => {
                block.1 = row;
                block.2.push(members);
            }
            _ => {
                if let Some(block) = open.insert(run, (row, row, vec![members])) {
                    closed.push((run, block));
                }
            }
        }
    }
    closed.extend(open);
    closed.sort_by_key(|(run, block)| (block.0, run.0));
    closed
        .into_iter()
        .map(|((first, last, change, _), (top, bottom, mut rows))| {
            let rect = Rect::new((top, first), (bottom, last));
            if rect.size() == 1
                && let Some(cell) = rows.pop().and_then(|mut r| r.pop())
            {
                return single(sheet, cell);
            }
            let mut out = difference(sheet, rect, change);
            let summary = Some(format!("{} cells", rect.size()));
            out.before = (change != "added").then(|| summary.clone()).flatten();
            out.after = (change != "removed").then_some(summary).flatten();
            let values: Option<Vec<Vec<Value>>> = (rect.size() <= BLOCK)
                .then(|| {
                    rows.iter()
                        .map(|row| {
                            row.iter()
                                .map(|c| match c.undo.clone()? {
                                    Undo::Formula(f) => Some(json!(f)),
                                    Undo::Value(v) => Some(v),
                                })
                                .collect()
                        })
                        .collect()
                })
                .flatten();
            out.revert = values.map(|values| Change {
                at: Some(out.at.clone()),
                values: Some(values),
                ..Change::default()
            });
            out
        })
        .collect()
}

fn whole(sheet: &Sheet, change: &'static str) -> Difference {
    let rect = Rect::new((1, 1), (sheet.rows.max(1), sheet.cols.max(1)));
    let count = sheet.cells.values().filter(|c| !blank(c)).count();
    let summary = Some(format!("sheet with {count} cells"));
    let mut out = difference(&sheet.name, rect, change);
    out.label = sheet.name.clone();
    if change == "added" {
        out.after = summary;
    } else {
        out.before = summary;
    }
    out
}

pub fn compare(before: &Book, after: &Book) -> Vec<Difference> {
    let mut out: Vec<Difference> = before
        .sheets
        .iter()
        .filter(|s| after.sheet_index(&s.name).is_none())
        .map(|s| whole(s, "removed"))
        .collect();
    let mut found = Vec::new();
    for sheet in &after.sheets {
        match before.sheet_index(&sheet.name) {
            Some(i) => {
                let cells = differ((before, after), (&before.sheets[i], sheet));
                if !cells.is_empty() {
                    found.push((sheet, cells));
                }
            }
            None => out.push(whole(sheet, "added")),
        }
    }
    let total: usize = found.iter().map(|f| f.1.len()).sum();
    let mut listed: Vec<(&Sheet, Vec<Difference>)> = found
        .into_iter()
        .map(|(sheet, cells)| {
            let list = if total <= SINGLE {
                cells.into_iter().map(|c| single(&sheet.name, c)).collect()
            } else {
                blocks(&sheet.name, cells)
            };
            (sheet, list)
        })
        .collect();
    // Scattered changes that do not join are summed up per sheet.
    if listed.iter().map(|l| l.1.len()).sum::<usize>() > SINGLE * 2 {
        for (sheet, list) in &mut listed {
            let count = list.len();
            let rect = Rect::new((1, 1), (sheet.rows.max(1), sheet.cols.max(1)));
            let mut summary = difference(&sheet.name, rect, "changed");
            summary.after = Some(format!("{count} places changed"));
            *list = vec![summary];
        }
    }
    out.extend(listed.into_iter().flat_map(|l| l.1));
    out
}
