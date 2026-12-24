//! xlsx and delimited text as sheets of cells.
use crate::*;
use book::{Book, Keep, Rect, Source};
use std::collections::HashSet;

mod book;
mod changes;
mod chart;
mod compare;
mod conditional;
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

/// Loads what `keep` asks for plus what conditional formats look at, and
/// works them out. `keep` may skip a sheet that has no formats of its own.
fn formatted<'a>(
    bytes: &'a [u8],
    keep: impl Fn(usize) -> Option<Keep>,
) -> Result<(Book, Source<'a>, bool, conditional::Overlay)> {
    let (book, mut source) = book::open(bytes)?;
    let mut rules = Vec::new();
    for sheet in &book.sheets {
        let found = match sheet.part.contains("chartsheets/") {
            true => Vec::new(),
            false => conditional::read(&mut source.package, &sheet.part, &book.styles.theme)?,
        };
        rules.push(found);
    }
    let mut extra: Vec<Vec<Rect>> = vec![Vec::new(); book.sheets.len()];
    let mut all = false;
    for (i, list) in rules.iter().enumerate() {
        match conditional::reads(&book, i, list) {
            Some(areas) => areas.into_iter().for_each(|(s, a)| extra[s].push(a)),
            None => all = true,
        }
    }
    let (book, source, full) = load_xlsx(bytes, |i| {
        let rects = &extra[i];
        match keep(i) {
            _ if all => Some(Keep::All),
            Some(kept) if rects.is_empty() => Some(kept),
            Some(kept) => Some(Keep::With(Box::new(kept), rects.clone())),
            None => (!rects.is_empty()).then(|| Keep::Rects(rects.clone())),
        }
    })?;
    let formats = conditional::apply(&book, &rules);
    Ok((book, source, full, formats))
}

pub fn open(path: &Path, bytes: &[u8]) -> Result<Opened> {
    let model = if delimited(path, bytes) {
        model::model(&csv::load(path, bytes)?, &Default::default(), Vec::new())
    } else {
        let head = |_| Some(Keep::Head(model::HEAD));
        let (book, mut source, full, formats) = formatted(bytes, head)?;
        let charts = chart::read(bytes, &book, &mut source, full)?;
        model::model(&book, &formats, charts)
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
    let (book, index, formats) = if delimited(path, bytes) {
        let book = csv::load(path, bytes)?;
        let index = book.sheet_named(sheet)?;
        (book, index, Default::default())
    } else {
        let index = book::open(bytes)?.0.sheet_named(sheet)?;
        let rows = |i| (i == index).then_some(Keep::Rows(from, to));
        let (book, _, _, formats) = formatted(bytes, rows)?;
        (book, index, formats)
    };
    let (cells, window) = model::window(&book, &formats, index, from, to);
    Ok(serde_json::json!({"cells": cells, "window": window}))
}
