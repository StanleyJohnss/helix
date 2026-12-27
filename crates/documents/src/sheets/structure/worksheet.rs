//! Move worksheet cells, shared formulas, validation rules and view ranges.
use super::references::Rebase;
use super::{Axis, Ctx, Part, filter_columns, names};
use crate::sheets::{
    book::{self, COLS, ROWS, Rect, parse_cell},
    eval::Key,
    formula, xml,
};
use anyhow::{Result, bail, ensure};
use std::collections::{HashMap, HashSet};

/// A shared formula group of one sheet.
struct Group {
    text: String,
    row: u32,
    col: u32,
    changed: bool,
}

/// Where a cell and its formula element are.
struct Placed {
    element: usize,
    row: u32,
    col: u32,
    formula: Option<usize>,
}

/// Formulas and positions inside `sheetData`.
fn cells(
    part: &mut Part,
    ctx: &Ctx,
    index: usize,
    data: usize,
    affected: &mut HashSet<Key>,
) -> Result<()> {
    let moves = ctx.plan.get(&index);
    let sheet = &ctx.book.sheets[index].name;
    let mut rows: Vec<(usize, u32)> = Vec::new();
    let mut cells: Vec<Placed> = Vec::new();
    let (mut number, mut column) = (0u32, 0u32);
    for i in part.inside(data).collect::<Vec<_>>() {
        let e = part.elements[i];
        match (e.depth - part.elements[data].depth, e.local()) {
            (1, "row") => {
                let next = e.attr("r").and_then(|v| v.parse().ok());
                number = next.unwrap_or(number.saturating_add(1));
                column = 0;
                rows.push((i, number));
            }
            (2, "c") => {
                column = e
                    .attr("r")
                    .and_then(|r| parse_cell(&r))
                    .map_or(column + 1, |c| c.1);
                cells.push(Placed {
                    element: i,
                    row: number,
                    col: column,
                    formula: None,
                });
            }
            (3, "f") => {
                if let Some(cell) = cells.last_mut() {
                    cell.formula = Some(i);
                }
            }
            _ => {}
        }
    }
    let mut groups: HashMap<String, Group> = HashMap::new();
    for cell in &cells {
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        if e.attr("t").as_deref() == Some("shared")
            && let Some(si) = e.attr("si")
            && !part.content(f)?.is_empty()
        {
            let group = Group {
                text: part.content(f)?,
                row: cell.row,
                col: cell.col,
                changed: false,
            };
            groups.insert(si, group);
        }
    }
    // A group stays shared only if no member moves or changes.
    let shared = |groups: &HashMap<String, Group>, si: &str, row: u32, col: u32| {
        groups.get(si).map(|g| {
            formula::shift(
                &g.text,
                i64::from(row) - i64::from(g.row),
                i64::from(col) - i64::from(g.col),
            )
        })
    };
    for cell in &cells {
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        let Some(si) = e
            .attr("si")
            .filter(|_| e.attr("t").as_deref() == Some("shared"))
        else {
            continue;
        };
        let Some(text) = shared(&groups, &si, cell.row, cell.col) else {
            continue;
        };
        let key = (index, cell.row, cell.col);
        let moved = moves.is_some_and(|m| m.cell(cell.row, cell.col) != Some((cell.row, cell.col)));
        if (moved || ctx.formula(&text, Some(index), Some(key))?.text != text)
            && let Some(group) = groups.get_mut(&si)
        {
            group.changed = true;
        }
    }
    for cell in &cells {
        let (row, col) = match moves {
            Some(m) => match m.cell(cell.row, cell.col) {
                Some(at) => at,
                None => {
                    let pushed = m.rows.point(cell.row, u32::MAX).is_some_and(|r| r > ROWS)
                        || m.cols.point(cell.col, u32::MAX).is_some_and(|c| c > COLS);
                    let holds = part
                        .inside(cell.element)
                        .any(|i| matches!(part.local(i), "v" | "f" | "is"));
                    ensure!(
                        !(pushed && holds),
                        "That would push data off the end of {sheet}."
                    );
                    part.remove(cell.element);
                    continue;
                }
            },
            None => (cell.row, cell.col),
        };
        if moves.is_some() {
            part.set(cell.element, &[("r", Some(book::cell_name(row, col)))]);
        }
        let Some(f) = cell.formula else { continue };
        let e = part.elements[f];
        let key = (index, cell.row, cell.col);
        let kind = e.attr("t").unwrap_or_default();
        match kind.as_str() {
            "dataTable" => ensure!(
                moves.is_none(),
                "{sheet} holds a data table, which Helix can't move."
            ),
            "shared" => {
                let Some(si) = e.attr("si") else { continue };
                let Some(text) = shared(&groups, &si, cell.row, cell.col) else {
                    continue;
                };
                let adjusted = ctx.formula(&text, Some(index), Some(key))?;
                if adjusted.affected {
                    affected.insert((index, row, col));
                }
                if groups.get(&si).is_some_and(|g| g.changed) {
                    let name = e.name();
                    let text = xml::escape(&adjusted.text);
                    part.edits
                        .push((e.span(), format!("<{name}>{text}</{name}>")));
                }
            }
            _ => {
                let text = part.content(f)?;
                if text.is_empty() {
                    continue;
                }
                let adjusted = ctx.formula(&text, Some(index), Some(key))?;
                let mut hit = adjusted.affected;
                if kind == "array"
                    && let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse)
                    && let Some(m) = moves
                {
                    ensure!(
                        !m.touches(area) || m.rect(area).is_none(),
                        "That cuts through the array formula at {}.",
                        area.name()
                    );
                    hit |= m.touches(area);
                    if let Some(new) = m.rect(area) {
                        part.set(f, &[("ref", Some(new.name()))]);
                    }
                }
                if hit {
                    affected.insert((index, row, col));
                }
                if adjusted.text != text {
                    part.set_content(f, &adjusted.text);
                }
            }
        }
    }
    if let Some(m) = moves {
        for (i, number) in rows {
            match m.rows.point(number, ROWS) {
                Some(new) => part.set(i, &[("r", Some(new.to_string())), ("spans", None)]),
                None => part.remove(i),
            }
        }
    }
    Ok(())
}

/// Conditional formats and validations, whose formulas are written for the
/// first cell of the ranges they apply to.
fn rule(part: &mut Part, ctx: &Ctx, index: usize, block: usize, list: Option<usize>) -> Result<()> {
    let value = match list {
        Some(i) => part.content(i)?,
        None => part.elements[block].attr("sqref").unwrap_or_default(),
    };
    let moves = ctx.plan.get(&index);
    let old: Vec<Rect> = value.split_whitespace().filter_map(Rect::parse).collect();
    let anchor = old
        .iter()
        .fold((ROWS, COLS), |a, r| (a.0.min(r.r1), a.1.min(r.c1)));
    let last = old
        .iter()
        .fold((1, 1), |a, r| (a.0.max(r.r2), a.1.max(r.c2)));
    let mut top = anchor;
    if let Some(m) = moves {
        let new = m.list(&value)?;
        if new.is_empty() && !old.is_empty() {
            part.remove(block);
            return Ok(());
        }
        top = new
            .iter()
            .fold((ROWS, COLS), |a, r| (a.0.min(r.r1), a.1.min(r.c1)));
        match list {
            Some(i) if new != old => part.set_content(i, &names(&new)),
            None if new != old => part.set(block, &[("sqref", Some(names(&new)))]),
            _ => {}
        }
    }
    let rebase = Rebase {
        old: anchor,
        new: top,
        last,
    };
    let adjust = |text: &str| -> Result<String> {
        Ok(ctx.rewritten(text, Some(index), None, Some(rebase))?.text)
    };
    for i in part.inside(block).collect::<Vec<_>>() {
        match part.local(i) {
            "formula" | "formula1" | "formula2" | "f" => {
                // `x14` wraps the text in another element.
                if part.inside(i).next().is_some() {
                    continue;
                }
                let text = part.content(i)?;
                let new = adjust(&text)?;
                if new != text {
                    part.set_content(i, &new);
                }
            }
            "cfvo" => {
                if let Some(text) = part.elements[i].attr("val") {
                    part.set(i, &[("val", Some(adjust(&text)?))]);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn worksheet(
    text: &str,
    ctx: &Ctx,
    index: usize,
    affected: &mut HashSet<Key>,
) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    let moves = ctx.plan.get(&index);
    let sheet = &ctx.book.sheets[index].name;
    let mut skip = 0;
    // A view that lost a split keeps one selection, in the pane that is left.
    let mut panes: Option<(usize, usize, Option<&str>)> = None;
    for i in 1..part.elements.len() {
        let e = part.elements[i];
        if e.start < skip {
            continue;
        }
        let parent = part.local(part.parents[i]);
        match (e.local(), moves) {
            ("sheetData", _) => {
                cells(&mut part, ctx, index, i, affected)?;
                skip = e.end;
            }
            ("conditionalFormatting", _) => {
                // `x14` keeps the ranges in a child.
                let list = part.inside(i).find(|&j| part.local(j) == "sqref");
                rule(&mut part, ctx, index, i, list)?;
                skip = e.end;
            }
            ("dataValidation", _) => {
                let list = part.inside(i).find(|&j| part.local(j) == "sqref");
                rule(&mut part, ctx, index, i, list)?;
                skip = e.end;
            }
            ("sparklineGroup", _) => {
                // The date axis of the group is a plain reference.
                for j in part.inside(i).collect::<Vec<_>>() {
                    if part.local(j) == "f" {
                        let old = part.content(j)?;
                        let new = ctx.formula(&old, Some(index), None)?.text;
                        if new != old {
                            part.set_content(j, &new);
                        }
                    } else if let Some(m) = moves
                        && part.local(j) == "sqref"
                    {
                        let new = m.list(&part.content(j)?)?;
                        if new.is_empty() {
                            part.remove(part.parents[j]);
                        } else {
                            part.set_content(j, &names(&new));
                        }
                    }
                }
                skip = e.end;
            }
            ("hyperlink", _) => {
                let mut attrs = Vec::new();
                // With a relationship it is a fragment of that address.
                if e.rel().is_none()
                    && let Some(location) = e.attr("location")
                    && let Ok(new) = ctx.formula(&location, Some(index), None)
                {
                    attrs.push(("location", Some(new.text)));
                }
                if let Some(m) = moves
                    && let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse)
                {
                    match m.rect(area) {
                        Some(new) => attrs.push(("ref", Some(new.name()))),
                        None => part.remove(i),
                    }
                }
                part.set(i, &attrs);
            }
            ("controlPr", _) => {
                part.relink(ctx, i, &["linkedCell", "listFillRange"], Some(index))?;
            }
            (_, None) => {}
            ("oleObjects" | "controls" | "scenarios" | "dataConsolidate", _) => {
                bail!("{sheet} holds embedded objects or scenarios, which Helix can't move.")
            }
            ("dimension" | "autoFilter" | "sortState" | "sortCondition" | "mergeCell", Some(m)) => {
                let Some(area) = e.attr("ref").as_deref().and_then(Rect::parse) else {
                    continue;
                };
                match m.rect(area) {
                    None if e.local() == "dimension" => part.set(i, &[("ref", Some("A1".into()))]),
                    None => part.remove(i),
                    // Merging one cell is not a thing.
                    Some(new) if e.local() == "mergeCell" && new.size() == 1 => part.remove(i),
                    Some(new) if new != area => part.set(i, &[("ref", Some(new.name()))]),
                    Some(_) => {}
                }
                if e.local() == "autoFilter"
                    && let Some(new) = m.rect(area)
                {
                    filter_columns(&mut part, i, m, area, new);
                }
            }
            ("col", Some(m)) => {
                let number = |name: &str| e.attr(name).and_then(|v| v.parse::<u32>().ok());
                let (Some(min), Some(max)) = (number("min"), number("max")) else {
                    continue;
                };
                match m.cols.span(min, max.min(COLS), COLS) {
                    Some((a, b)) => part.set(
                        i,
                        &[("min", Some(a.to_string())), ("max", Some(b.to_string()))],
                    ),
                    None => part.remove(i),
                }
            }
            ("brk", Some(m)) => {
                let (axis, max) = if parent == "rowBreaks" {
                    (&m.rows, ROWS)
                } else {
                    (&m.cols, COLS)
                };
                if let Some(id) = e.attr("id").and_then(|v| v.parse().ok()) {
                    match axis.point(id, max) {
                        Some(new) => part.set(i, &[("id", Some(new.to_string()))]),
                        None => part.remove(i),
                    }
                }
            }
            ("ignoredError" | "protectedRange", Some(m)) => {
                let Some(value) = e.attr("sqref") else {
                    continue;
                };
                let new = m.list(&value)?;
                if new.is_empty() {
                    part.remove(i);
                } else {
                    part.set(i, &[("sqref", Some(names(&new)))]);
                }
            }
            ("selection", Some(m)) => {
                let view = panes.filter(|p| p.0 == part.parents[i]);
                if view.is_some_and(|p| p.1 != i) {
                    part.remove(i);
                    continue;
                }
                let new = e
                    .attr("sqref")
                    .map(|v| m.list(&v))
                    .transpose()?
                    .filter(|n| !n.is_empty());
                let active = e.attr("activeCell").and_then(|v| parse_cell(&v));
                let active = active.map(|a| {
                    let (r, c) = m.cell(a.0, a.1).unwrap_or(a);
                    book::cell_name(r, c)
                });
                let sqref = match &new {
                    Some(new) => Some(names(new)),
                    None => active.clone(),
                };
                let mut attrs = vec![("sqref", sqref), ("activeCell", active)];
                if let Some((.., pane)) = view {
                    attrs.push(("pane", pane.map(str::to_owned)));
                }
                part.set(i, &attrs);
            }
            ("pane", Some(m)) => {
                if !e.attr("state").is_some_and(|s| s.starts_with("frozen")) {
                    continue;
                }
                let split = |name: &str, axis: &Axis, max: u32| {
                    let n: u32 = e.attr(name)?.parse().ok().filter(|n| *n > 0)?;
                    let kept = axis.span(1, n, max)?.1;
                    Some(kept)
                };
                let x = split("xSplit", &m.cols, COLS);
                let y = split("ySplit", &m.rows, ROWS);
                let had = |name: &str| e.attr(name).is_some_and(|v| v != "0");
                let left = match (x, y) {
                    (Some(_), None) => Some("topRight"),
                    (None, Some(_)) => Some("bottomLeft"),
                    _ => None,
                };
                let lost = (had("xSplit") && x.is_none()) || (had("ySplit") && y.is_none());
                if lost {
                    let view = part.parents[i];
                    let active = e.attr("activePane");
                    let selections = || part.inside(view).filter(|&j| part.local(j) == "selection");
                    let kept = selections()
                        .find(|&j| part.elements[j].attr("pane") == active)
                        .or_else(|| selections().last());
                    if let Some(kept) = kept {
                        panes = Some((view, kept, left));
                    }
                }
                if x.is_none() && y.is_none() {
                    part.remove(i);
                    continue;
                }
                let corner = book::cell_name(y.map_or(1, |y| y + 1), x.map_or(1, |x| x + 1));
                part.set(
                    i,
                    &[
                        ("xSplit", x.map(|x| x.to_string())),
                        ("ySplit", y.map(|y| y.to_string())),
                        ("topLeftCell", Some(corner)),
                        (
                            "activePane",
                            left.filter(|_| lost)
                                .map(str::to_owned)
                                .or_else(|| e.attr("activePane")),
                        ),
                    ],
                );
            }
            _ => {}
        }
    }
    Ok(part.finish())
}
