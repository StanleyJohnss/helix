//! Plan table columns and update their XML definitions and formulas.
use super::{Ctx, Moves, Part, TableMove, filter_columns};
use crate::sheets::book::{Book, COLS, ROWS, Rect};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) fn table_moves(
    book: &Book,
    plan: &HashMap<usize, Moves>,
) -> Result<HashMap<String, TableMove>> {
    let mut out = HashMap::new();
    for table in &book.tables {
        let Some(moves) = plan.get(&table.sheet) else {
            continue;
        };
        if !moves.touches(table.area) {
            continue;
        }
        let name = &table.name;
        let old = table.area;
        let area = moves.rect(old).with_context(|| {
            format!("That removes the whole table {name}. Delete the table in Excel first.")
        })?;
        ensure!(
            table.header == 0 || moves.rows.point(old.r1, ROWS).is_some(),
            "That removes the header row of the table {name}."
        );
        let totals = u32::from(table.totals > 0 && moves.rows.point(old.r2, ROWS).is_some());
        let totals = totals * table.totals;
        ensure!(
            area.r2 - area.r1 + 1 > table.header + totals,
            "That removes every data row of the table {name}. Keep at least one."
        );
        let mut columns: Vec<(String, Option<usize>)> = Vec::new();
        let mut kept = BTreeMap::new();
        for (i, column) in table.columns.iter().enumerate() {
            if let Some(at) = moves.cols.point(old.c1 + i as u32, COLS) {
                kept.insert(at, (column.clone(), Some(i)));
            }
        }
        let mut taken: HashSet<String> = table.columns.iter().map(|c| c.to_lowercase()).collect();
        let mut number = 1;
        for at in area.c1..=area.c2 {
            columns.push(kept.remove(&at).unwrap_or_else(|| {
                while !taken.insert(format!("column{number}")) {
                    number += 1;
                }
                (format!("Column{number}"), None)
            }));
        }
        out.insert(
            name.to_lowercase(),
            TableMove {
                columns,
                area,
                totals,
            },
        );
    }
    Ok(out)
}

pub(super) fn table_part(
    text: &str,
    ctx: &Ctx,
    name: &str,
    sheet: usize,
) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    let moves = &ctx.plan[&sheet];
    let Some(table) = ctx.book.table(name) else {
        return Ok(None);
    };
    let old = table.area;
    let moved = ctx.tables.get(&name.to_lowercase());
    let area = match moved {
        Some(m) => m.area,
        None => moves.rect(old).context("A table would be lost.")?,
    };
    let root = part.elements[0];
    ensure!(
        !matches!(
            root.attr("tableType").as_deref(),
            Some("queryTable" | "xml")
        ) || moved.is_none(),
        "The table {name} is filled by a data connection, so Helix can't resize it."
    );
    let mut attrs = vec![("ref", Some(area.name()))];
    if moved.is_some_and(|m| m.totals == 0) && table.totals > 0 {
        attrs.push(("totalsRowCount", None));
        attrs.push(("totalsRowShown", Some("0".into())));
    }
    part.set(0, &attrs);
    let mut columns = Vec::new();
    for i in 1..part.elements.len() {
        let e = part.elements[i];
        match e.local() {
            "autoFilter" | "sortState" | "sortCondition" => {
                let Some(range) = e.attr("ref").as_deref().and_then(Rect::parse) else {
                    continue;
                };
                match moves.rect(range) {
                    Some(new) => {
                        part.set(i, &[("ref", Some(new.name()))]);
                        if e.local() == "autoFilter" {
                            filter_columns(&mut part, i, moves, range, new);
                        }
                    }
                    None => part.remove(i),
                }
            }
            "tableColumn" => columns.push(i),
            "calculatedColumnFormula" | "totalsRowFormula" => {
                let text = part.content(i)?;
                let at = Some((sheet, old.r1 + table.header, old.c1));
                let new = ctx.formula(&text, Some(sheet), at)?.text;
                if new != text {
                    part.set_content(i, &new);
                }
            }
            _ => {}
        }
    }
    if let Some(moved) = moved
        && !columns.is_empty()
        && moved
            .columns
            .iter()
            .map(|c| c.1)
            .ne((0..columns.len()).map(Some))
    {
        let parent = part.parents[columns[0]];
        let container = part.elements[parent];
        let mut id = columns
            .iter()
            .filter_map(|&i| part.elements[i].attr("id")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        let prefix = container.prefix();
        let body: String = moved
            .columns
            .iter()
            .map(|(name, was)| match was.and_then(|i| columns.get(i)) {
                Some(&i) => Ok(part.taken(i)),
                None => {
                    id = id
                        .checked_add(1)
                        .context("The table has no free column IDs.")?;
                    Ok(format!(
                        "<{prefix}tableColumn id=\"{id}\" name=\"{name}\"/>"
                    ))
                }
            })
            .collect::<Result<_>>()?;
        let mut tag = container.edit();
        tag.set("count", Some(moved.columns.len().to_string()));
        part.edits
            .retain(|(r, _)| r.start < container.start || r.start >= container.end);
        part.edits.push((
            container.span(),
            format!("{}{body}</{}>", tag.write(false), tag.name),
        ));
    }
    Ok(part.finish())
}
