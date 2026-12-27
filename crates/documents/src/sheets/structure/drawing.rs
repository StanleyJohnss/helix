//! Keep drawing anchors, chart sources, comments and form controls aligned with moved cells.
use super::{Ctx, Moves, Part};
use crate::sheets::{
    book::{self, COLS, ROWS, parse_cell},
    xml,
};
use anyhow::Result;
use std::ops::Range;

/// Moves what floats over the sheet, if the sheet moves, and the cells its
/// shapes show. Anchors count from zero.
pub(super) fn drawing(
    text: &str,
    ctx: &Ctx,
    home: Option<usize>,
    moves: Option<&Moves>,
) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 1..part.elements.len() {
        part.relink(ctx, i, &["textlink"], home)?;
        let Some(moves) = moves else { continue };
        if !matches!(part.local(i), "twoCellAnchor" | "oneCellAnchor")
            || part.elements[i].attr("editAs").as_deref() == Some("absolute")
        {
            continue;
        }
        for j in part.inside(i).collect::<Vec<_>>() {
            let parent = part.local(part.parents[j]);
            let (axis, max) = match part.local(j) {
                "row" => (&moves.rows, ROWS),
                "col" => (&moves.cols, COLS),
                _ => continue,
            };
            // An anchor inside this one, which only a damaged file has, gets
            // its own turn.
            if !matches!(parent, "from" | "to") || part.parents[part.parents[j]] != i {
                continue;
            }
            let Ok(old) = part.content(j)?.trim().parse::<u32>() else {
                continue;
            };
            let at = old.saturating_add(1).min(max);
            // A deleted anchor closes up to where the rows were.
            let new = axis
                .point(axis.survivor(at), max)
                .unwrap_or(max)
                .saturating_sub(1);
            if new != old {
                part.set_content(j, &new.to_string());
            }
        }
    }
    Ok(part.finish())
}

/// Chart series. A lost range loses its cached points too.
pub(super) fn chart(text: &str, ctx: &Ctx) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 1..part.elements.len() {
        if part.local(i) != "f" || part.inside(i).next().is_some() {
            continue;
        }
        let old = part.content(i)?;
        let new = ctx.formula(&old, None, None)?.text;
        if new == old {
            continue;
        }
        part.set_content(i, &new);
        if new.contains("#REF!") {
            let parent = part.parents[i];
            for j in part.inside(parent).collect::<Vec<_>>() {
                if matches!(part.local(j), "numCache" | "strCache") {
                    part.remove(j);
                }
            }
        }
    }
    Ok(part.finish())
}

pub(super) fn notes(text: &str, moves: &Moves, name: &str) -> Result<(Option<String>, bool)> {
    let mut part = Part::new(text)?;
    let (mut all, mut gone) = (0, 0);
    for i in 1..part.elements.len() {
        if part.local(i) != name {
            continue;
        }
        all += 1;
        let Some((r, c)) = part.elements[i].attr("ref").and_then(|v| parse_cell(&v)) else {
            continue;
        };
        match moves.cell(r, c) {
            Some((r, c)) => part.set(i, &[("ref", Some(book::cell_name(r, c)))]),
            None => {
                part.remove(i);
                gone += 1;
            }
        }
    }
    Ok((part.finish(), all > 0 && all == gone))
}

/// The cells a form control is tied to.
pub(super) fn control(text: &str, ctx: &Ctx, home: usize) -> Result<Option<String>> {
    let mut part = Part::new(text)?;
    for i in 0..part.elements.len() {
        let names = ["fmlaLink", "fmlaRange", "fmlaTxbx", "fmlaGroup"];
        part.relink(ctx, i, &names, Some(home))?;
    }
    Ok(part.finish())
}

/// The same, as the drawn form of a control repeats them.
pub(super) fn vml_links(text: &str, ctx: &Ctx, home: usize) -> Result<Option<String>> {
    let mut out = text.to_owned();
    for tag in ["FmlaLink", "FmlaRange", "FmlaTxbx", "FmlaGroup"] {
        let (open, close) = (format!("<x:{tag}>"), format!("</x:{tag}>"));
        let mut from = 0;
        while let Some(found) = out[from..].find(&open) {
            let start = from + found + open.len();
            let Some(length) = out[start..].find(&close) else {
                break;
            };
            let old = quick_xml::escape::unescape(&out[start..start + length])?;
            let new = xml::escape(&ctx.formula(&old, Some(home), None)?.text);
            out.replace_range(start..start + length, &new);
            from = start + new.len();
        }
    }
    Ok((out != text).then_some(out))
}

/// Comment boxes. VML is often not well formed, so it is read as text.
pub(super) fn vml(text: &str, moves: &Moves) -> Option<String> {
    let value = |shape: &str, tag: &str| -> Option<Range<usize>> {
        let open = format!("<x:{tag}>");
        let start = shape.find(&open)? + open.len();
        Some(start..start + shape[start..].find('<')?)
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<v:shape ") {
        let Some(length) = rest[start..].find("</v:shape>") else {
            break;
        };
        let end = start + length + "</v:shape>".len();
        out.push_str(&rest[..start]);
        let mut shape = rest[start..end].to_owned();
        rest = &rest[end..];
        let number = |shape: &str, tag| shape[value(shape, tag)?].trim().parse::<u32>().ok();
        let (Some(row), Some(col)) = (number(&shape, "Row"), number(&shape, "Column")) else {
            out.push_str(&shape);
            continue;
        };
        let Some((r, c)) = moves.cell(row.saturating_add(1), col.saturating_add(1)) else {
            continue;
        };
        let by = (
            i64::from(r - 1) - i64::from(row),
            i64::from(c - 1) - i64::from(col),
        );
        for (tag, new) in [("Row", r - 1), ("Column", c - 1)] {
            if let Some(range) = value(&shape, tag) {
                shape.replace_range(range, &new.to_string());
            }
        }
        if by != (0, 0)
            && let Some(range) = value(&shape, "Anchor")
        {
            // Left column, offset, top row, offset, then the other corner.
            let anchor: Vec<String> = shape[range.clone()]
                .split(',')
                .enumerate()
                .map(|(n, v)| match (n % 4, v.trim().parse::<i64>()) {
                    (0, Ok(v)) => (v + by.1).max(0).to_string(),
                    (2, Ok(v)) => (v + by.0).max(0).to_string(),
                    _ => v.trim().to_owned(),
                })
                .collect();
            shape.replace_range(range, &anchor.join(", "));
        }
        out.push_str(&shape);
    }
    out.push_str(rest);
    (out != text).then_some(out)
}
