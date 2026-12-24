//! xlsx and delimited text as sheets of cells.
use crate::*;
use book::{Book, Keep, Source};
use std::collections::HashSet;

mod book;
mod changes;
mod chart;
mod compare;
mod create;
mod csv;
mod edit;
mod eval;
mod format;
mod formula;
mod funcs;
mod model;
mod recalc;
mod splice;
mod structure;
mod styles;
mod xml;
mod zip;

fn delimited(path: &Path, bytes: &[u8]) -> bool {
    kind(path, bytes) == Kind::Csv
}

/// An xlsx book holding the cells `keep` asks for in each sheet. When a
/// formula among them has no current value, everything is loaded and
/// calculated; the flag says so.
fn load_xlsx(
    bytes: &[u8],
    keep: impl Fn(usize) -> Option<Keep>,
) -> Result<(Book, Source<'_>, bool)> {
    let (mut book, mut source) = book::open(bytes)?;
    for i in 0..book.sheets.len() {
        if let Some(keep) = keep(i) {
            book::scan(&mut book, &mut source, i, &keep)?;
        }
    }
    let full = book.sheets.iter().any(|s| s.unsettled);
    if full {
        for i in 0..book.sheets.len() {
            book::scan(&mut book, &mut source, i, &Keep::All)?;
        }
        recalc::run(&mut book, &HashSet::new());
    }
    Ok((book, source, full))
}

/// The whole workbook, current.
fn load(path: &Path, bytes: &[u8]) -> Result<Book> {
    if delimited(path, bytes) {
        return csv::load(path, bytes);
    }
    Ok(load_xlsx(bytes, |_| Some(Keep::All))?.0)
}

pub fn open(path: &Path, bytes: &[u8]) -> Result<Opened> {
    let model = if delimited(path, bytes) {
        model::model(&csv::load(path, bytes)?, Vec::new())
    } else {
        let (book, mut source, full) = load_xlsx(bytes, |_| Some(Keep::Head(model::HEAD)))?;
        let charts = chart::read(bytes, &book, &mut source, full)?;
        model::model(&book, charts)
    };
    Ok(Opened {
        model,
        media: Default::default(),
    })
}

pub fn read(path: &Path, bytes: &[u8], at: Option<&Location>, limit: usize) -> Result<Excerpt> {
    model::read(&load(path, bytes)?, at, limit)
}

pub fn search(path: &Path, bytes: &[u8], query: &str, limit: usize) -> Result<Vec<Match>> {
    Ok(model::search(&load(path, bytes)?, query, limit))
}

pub fn edit(path: &Path, bytes: &[u8], changes: &[Change]) -> Result<Vec<u8>> {
    let mut moves = Vec::new();
    let mut rest = Vec::new();
    for change in changes {
        match structure::structural(change)? {
            Some(found) => moves.push(found),
            None => rest.push(change.clone()),
        }
    }
    // Cell changes are addressed as before the edit, so they go first.
    let csv = delimited(path, bytes);
    let written = match csv {
        true if !rest.is_empty() => csv::edit(path, bytes, &rest)?,
        false if !rest.is_empty() || moves.is_empty() => edit::edit(bytes, &rest)?,
        _ => bytes.to_vec(),
    };
    match csv {
        _ if moves.is_empty() => Ok(written),
        true => csv::restructure(path, &written, &moves),
        false => structure::apply(&written, &moves),
    }
}

pub fn compare(path: &Path, before: &[u8], after: &[u8]) -> Result<Vec<Difference>> {
    Ok(compare::compare(&load(path, before)?, &load(path, after)?))
}

pub fn create(path: &Path, content: &Value) -> Result<Vec<u8>> {
    create::create(path, content)
}

pub fn window(path: &Path, bytes: &[u8], sheet: &str, from: usize, to: usize) -> Result<Value> {
    let row = |n: usize| n.clamp(1, book::ROWS as usize) as u32;
    let (from, to) = (row(from), to.min(book::ROWS as usize) as u32);
    let (book, index) = if delimited(path, bytes) {
        let book = csv::load(path, bytes)?;
        let index = book.sheet_named(sheet)?;
        (book, index)
    } else {
        let index = book::open(bytes)?.0.sheet_named(sheet)?;
        let (book, ..) = load_xlsx(bytes, |i| (i == index).then_some(Keep::Rows(from, to)))?;
        (book, index)
    };
    let (cells, window) = model::window(&book, index, from, to);
    Ok(serde_json::json!({"cells": cells, "window": window}))
}
