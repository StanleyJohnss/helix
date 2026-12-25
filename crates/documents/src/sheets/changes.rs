//! Turns a list of changes into what each cell has to hold.
use super::{
    book::{Book, COLS, ERRORS, Formula, ROWS, Rect, Val, parse_date},
    eval::{Key, TEXT, plain_number},
    formula,
    funcs::parse_number,
    model::{blank, place},
};
use crate::{Change, Location, address::Place};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::BTreeMap;

/// Cells one call may write.
const TARGETS: u64 = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Clear,
    /// Text taken as it is.
    Literal(String),
    /// Text as a person would type it: may be a formula, date or percent.
    Typed(String),
    Number(f64),
    Bool(bool),
    /// A long whole number that a cell holds exactly, with its digits.
    Whole(String),
    /// Without the leading `=`.
    Formula(String),
}

fn input(value: &Value) -> Result<Input> {
    Ok(match value {
        Value::Null => Input::Clear,
        Value::Bool(b) => Input::Bool(*b),
        // A cell keeps 15 digits. A longer whole number that would lose some
        // is an identifier.
        Value::Number(n) if (n.is_i64() || n.is_u64()) && digits(&n.to_string()) > 15 => {
            let text = n.to_string();
            let cut = text.trim_start_matches('-').bytes().skip(15);
            if { cut }.all(|d| d == b'0') {
                Input::Whole(text)
            } else {
                Input::Literal(text)
            }
        }
        Value::Number(n) => Input::Number(n.as_f64().context("That number is too large.")?),
        Value::String(s) => typed(s),
        _ => bail!("A cell takes a string, number, boolean or null."),
    })
}

fn digits(number: &str) -> usize {
    number.trim_start_matches('-').len()
}

fn typed(s: &str) -> Input {
    if let Some(rest) = s.strip_prefix('\'') {
        Input::Literal(rest.into())
    } else if let Some(f) = s.strip_prefix('=').filter(|f| !f.is_empty()) {
        Input::Formula(f.into())
    } else if s.is_empty() {
        Input::Clear
    } else {
        Input::Typed(s.into())
    }
}

/// What a typed string means in a cell with this kind of format.
pub fn coerce(text: &str, date: bool, percent: bool, date1904: bool) -> Val {
    if ERRORS.contains(&text) {
        return Val::Err(text.into());
    }
    if date && let Some(serial) = parse_date(text.trim(), date1904) {
        return Val::Num(serial);
    }
    if percent
        && text.trim().ends_with('%')
        && let Some(n) = parse_number(text, date1904)
    {
        return Val::Num(n);
    }
    Val::Str(text.into())
}

struct Target {
    sheet: usize,
    area: Rect,
}

fn target(book: &Book, at: &str) -> Result<Target> {
    let location = Location::parse(at)?;
    let Place::Cells(name, a, b) = location.place else {
        bail!("Use a location such as cells=Sheet1!B2 in a spreadsheet.")
    };
    Ok(Target {
        sheet: book.sheet_named(&name)?,
        area: Rect::new((a.0 as u32, a.1 as u32), (b.0 as u32, b.1 as u32)),
    })
}

fn add(out: &mut BTreeMap<Key, Input>, book: &Book, key: Key, value: Input) -> Result<()> {
    let name = || place(&book.sheets[key.0].name, Rect::one(key.1, key.2));
    if let Input::Literal(s) | Input::Typed(s) = &value {
        ensure!(
            s.chars().count() <= TEXT,
            "The text for {} is longer than a cell allows.",
            name()
        );
    }
    ensure!(
        out.insert(key, value).is_none(),
        "Two changes write {}.",
        name()
    );
    ensure!(out.len() as u64 <= TARGETS, "Too many cells in one edit.");
    Ok(())
}

fn replace(book: &Book, change: &Change, find: &str, out: &mut BTreeMap<Key, Input>) -> Result<()> {
    let with = change
        .replace
        .as_deref()
        .context("`find` needs `replace`.")?;
    ensure!(!find.is_empty(), "`find` is empty.");
    let scope = change
        .at
        .as_deref()
        .map(|at| target(book, at))
        .transpose()?;
    let mut hits = 0;
    for (index, sheet) in book.sheets.iter().enumerate() {
        if scope.as_ref().is_some_and(|s| s.sheet != index) {
            continue;
        }
        for (&(r, c), cell) in &sheet.cells {
            if cell.formula.is_some() || scope.as_ref().is_some_and(|s| !s.area.contains(r, c)) {
                continue;
            }
            let text = match (&cell.raw, &cell.val) {
                (Some(raw), _) => &**raw,
                (None, Val::Str(s)) => s,
                _ => continue,
            };
            let found = text.matches(find).count();
            if found == 0 {
                continue;
            }
            hits += found;
            ensure!(
                text.len() + found.saturating_mul(with.len()) <= TEXT * 4,
                "The replaced text is longer than a cell allows."
            );
            let new = text.replace(find, with);
            let new = if new.is_empty() {
                Input::Clear
            } else {
                Input::Literal(new)
            };
            add(out, book, (index, r, c), new)?;
        }
    }
    ensure!(hits > 0, "{find:?} was not found.");
    ensure!(
        hits == 1 || change.all,
        "{find:?} appears {hits} times. Set `all` or name a narrower place."
    );
    Ok(())
}

/// Every change refers to the workbook as it is now.
pub fn targets(book: &Book, changes: &[Change]) -> Result<BTreeMap<Key, Input>> {
    let mut out = BTreeMap::new();
    for change in changes {
        ensure!(
            change.insert.is_none(),
            "Rows and columns can only be inserted in workbooks."
        );
        if let Some(find) = &change.find {
            replace(book, change, find, &mut out)?;
            continue;
        }
        let at = change
            .at
            .as_deref()
            .context("A change needs `at` or `find`.")?;
        let Target { sheet, area } = target(book, at)?;
        let given = [
            change.value.is_some(),
            change.values.is_some(),
            change.formula.is_some(),
            change.text.is_some(),
            change.delete,
        ];
        ensure!(
            given.iter().filter(|g| **g).count() == 1,
            "A cell change needs one of value, values, formula or delete."
        );
        if change.delete || change.value == Some(Value::Null) {
            // Only cells that hold something, so that whole columns are fine.
            for (&(r, c), cell) in book.sheets[sheet]
                .cells
                .range((area.r1, area.c1)..=(area.r2, area.c2))
            {
                if area.contains(r, c) && !blank(cell) {
                    add(&mut out, book, (sheet, r, c), Input::Clear)?;
                }
            }
            continue;
        }
        if let Some(rows) = &change.values {
            let height = rows.len();
            let width = rows.iter().map(Vec::len).max().unwrap_or(0);
            ensure!(height > 0 && width > 0, "`values` is empty.");
            let shape = (area.r2 - area.r1 + 1, area.c2 - area.c1 + 1);
            ensure!(
                area.size() == 1
                    || (shape == (height as u32, width as u32)
                        && rows.iter().all(|r| r.len() == width)),
                "`values` does not have the shape of {at}."
            );
            ensure!(
                area.r1 as usize + height - 1 <= ROWS as usize
                    && area.c1 as usize + width - 1 <= COLS as usize,
                "`values` runs past the edge of the sheet."
            );
            for (i, row) in rows.iter().enumerate() {
                for (j, value) in row.iter().enumerate() {
                    let key = (sheet, area.r1 + i as u32, area.c1 + j as u32);
                    add(&mut out, book, key, input(value)?)?;
                }
            }
            continue;
        }
        ensure!(area.size() <= TARGETS, "{at} is too large to fill.");
        let value = match (&change.formula, &change.value, &change.text) {
            (Some(f), _, _) => {
                let f = f.strip_prefix('=').unwrap_or(f);
                ensure!(!f.trim().is_empty(), "The formula is empty.");
                Input::Formula(f.into())
            }
            (_, Some(v), _) => input(v)?,
            (_, _, Some(t)) => typed(t),
            _ => bail!("Nothing to write."),
        };
        for r in area.r1..=area.r2 {
            for c in area.c1..=area.c2 {
                // A filled formula moves with each cell, as Ctrl+Enter does.
                let value = match &value {
                    Input::Formula(f) => Input::Formula(formula::shift(
                        f,
                        i64::from(r - area.r1),
                        i64::from(c - area.c1),
                    )),
                    other => other.clone(),
                };
                add(&mut out, book, (sheet, r, c), value)?;
            }
        }
    }
    Ok(out)
}

/// The text a plain text file takes for an input.
pub fn as_text(input: &Input) -> String {
    match input {
        Input::Clear => String::new(),
        Input::Literal(s) | Input::Typed(s) | Input::Whole(s) => s.clone(),
        Input::Number(n) => plain_number(*n),
        Input::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Input::Formula(f) => format!("={f}"),
    }
}

/// Checks a formula Excel would have to open and spells it as files do.
pub fn stored_formula(text: &str, table: Option<&str>) -> Result<Formula> {
    ensure!(
        text.len() <= formula::LENGTH && formula::parse(text).is_ok(),
        "The formula ={text} is not valid."
    );
    ensure!(
        table.is_some() || !formula::unqualified(text),
        "The formula ={text} names a table column, but the cell is not in a table."
    );
    Ok(Formula::Own(formula::for_file(text, table).into()))
}
