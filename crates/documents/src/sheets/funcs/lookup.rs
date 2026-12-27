//! Vector matches, table lookups and array slices.
use super::{Check, compare, scalar, to_bool, to_number, wildcard};
use crate::sheets::{
    book::{Rect, Val},
    eval::{Array, Context, Engine, Eval, Stop, V},
    formula::Node,
};
use std::rc::Rc;

/// A row or column vector: the values along its longer side.
fn vector(e: &mut Engine, value: &V) -> Eval<Vec<Val>> {
    let grid = e.grid(value)?;
    if grid.rows > 1 && grid.cols > 1 {
        return Err(Stop::Unsupported);
    }
    Ok(grid.data.clone())
}

fn exact(key: &Val, v: &Val, wild: bool) -> bool {
    match (key, v) {
        (Val::Str(p), Val::Str(s)) if wild => wildcard(p, s),
        (Val::Empty, _) | (_, Val::Empty) => false,
        (Val::Num(_), Val::Num(_)) | (Val::Str(_), Val::Str(_)) | (Val::Bool(_), Val::Bool(_)) => {
            compare(key, v).is_eq()
        }
        _ => false,
    }
}

/// The position of `key`. Mode 0 is exact, 1 also takes the next smaller and
/// -1 the next larger value.
fn position(key: &Val, list: &[Val], mode: i64, wild: bool, reverse: bool) -> Option<usize> {
    let mut best: Option<usize> = None;
    for n in 0..list.len() {
        let i = if reverse { list.len() - 1 - n } else { n };
        let v = &list[i];
        if exact(key, v, wild) {
            return Some(i);
        }
        let comparable = matches!(
            (key, v),
            (Val::Num(_), Val::Num(_)) | (Val::Str(_), Val::Str(_))
        );
        if mode == 0 || !comparable {
            continue;
        }
        let side = compare(v, key);
        let fits = if mode > 0 { side.is_lt() } else { side.is_gt() };
        if fits
            && best.is_none_or(|b| {
                let against = compare(v, &list[b]);
                if mode > 0 {
                    against.is_gt()
                } else {
                    against.is_lt()
                }
            })
        {
            best = Some(i);
        }
    }
    best
}

/// Approximate match on sorted data: the last value not past the key.
fn sorted(key: &Val, list: &[Val], descending: bool) -> Option<usize> {
    let mut found = None;
    for (i, v) in list.iter().enumerate() {
        if !matches!(
            (key, v),
            (Val::Num(_), Val::Num(_)) | (Val::Str(_), Val::Str(_)) | (Val::Bool(_), Val::Bool(_))
        ) {
            continue;
        }
        let order = compare(v, key);
        let past = if descending {
            order.is_lt()
        } else {
            order.is_gt()
        };
        if past {
            break;
        }
        found = Some(i);
    }
    found
}

/// One cell, row or column of a range or array.
fn slice(e: &mut Engine, from: &V, row: Option<usize>, col: Option<usize>) -> Eval<V> {
    Ok(match from {
        V::Area(sheet, a) => {
            let pick = |i: Option<usize>, first: u32, last: u32| match i {
                Some(i) => {
                    let at = first.saturating_add(u32::try_from(i).unwrap_or(u32::MAX));
                    (at <= last).then_some((at, at))
                }
                None => Some((first, last)),
            };
            match (pick(row, a.r1, a.r2), pick(col, a.c1, a.c2)) {
                (Some(r), Some(c)) => V::Area(*sheet, Rect::new((r.0, c.0), (r.1, c.1))),
                _ => V::err("#REF!"),
            }
        }
        other => {
            let g = e.grid(other)?;
            if row.is_some_and(|r| r >= g.rows) || col.is_some_and(|c| c >= g.cols) {
                return Ok(V::err("#REF!"));
            }
            let rows: Vec<usize> = row.map_or((0..g.rows).collect(), |r| vec![r]);
            let cols: Vec<usize> = col.map_or((0..g.cols).collect(), |c| vec![c]);
            let data: Vec<Val> = rows
                .iter()
                .flat_map(|r| {
                    let (g, start) = (&g, r * g.cols);
                    cols.iter().map(move |c| g.data[start + c].clone())
                })
                .collect();
            if data.len() == 1 {
                V::Val(data[0].clone())
            } else {
                V::Array(Rc::new(Array::new(rows.len(), cols.len(), data)))
            }
        }
    })
}

pub(super) fn lookup(e: &mut Engine, name: &str, args: &[Node], cx: Context) -> Eval<V> {
    let arg = |e: &mut Engine, i: usize, default: f64| -> Eval<Check<f64>> {
        match args.get(i) {
            None | Some(Node::Missing) => Ok(Ok(default)),
            Some(node) => Ok(to_number(&scalar(e, node, cx)?, e.book.date1904)),
        }
    };
    let need = if name == "INDEX" || name == "MATCH" {
        2
    } else {
        3
    };
    if args.len() < need {
        return Err(Stop::Unsupported);
    }
    if name == "INDEX" {
        let from = e.eval(&args[0], cx)?;
        let mut row = check!(arg(e, 1, 0.0)?);
        let mut col = check!(arg(e, 2, 0.0)?);
        let (rows, cols) = match &from {
            V::Area(_, a) => ((a.r2 - a.r1 + 1) as usize, (a.c2 - a.c1 + 1) as usize),
            V::Array(a) => a.full,
            _ => (1, 1),
        };
        // A single row takes its only index as a column.
        if args.len() == 2 && rows == 1 && cols > 1 {
            (row, col) = (0.0, row);
        }
        if row < 0.0 || col < 0.0 {
            return Ok(V::err("#VALUE!"));
        }
        if row as usize > rows || col as usize > cols {
            return Ok(V::err("#REF!"));
        }
        let index = |n: f64| (n as usize).checked_sub(1);
        return slice(e, &from, index(row), index(col));
    }
    let key = scalar(e, &args[0], cx)?;
    if let Val::Err(_) = key {
        return Ok(V::Val(key));
    }
    let table = e.eval(&args[1], cx)?;
    if let V::Val(Val::Err(x)) = table {
        return Ok(V::Val(Val::Err(x)));
    }
    let missing = || Ok(V::err("#N/A"));
    match name {
        "MATCH" => {
            let kind = check!(arg(e, 2, 1.0)?);
            let list = vector(e, &table)?;
            let found = if kind == 0.0 {
                position(&key, &list, 0, true, false)
            } else {
                sorted(&key, &list, kind < 0.0)
            };
            match found {
                Some(i) => Ok(V::num((i + 1) as f64)),
                None => missing(),
            }
        }
        "XLOOKUP" => {
            let results = e.eval(&args[2], cx)?;
            let mode = check!(arg(e, 4, 0.0)?) as i64;
            let search = check!(arg(e, 5, 1.0)?) as i64;
            let list = vector(e, &table)?;
            let toward = match mode {
                -1 => 1,
                1 => -1,
                _ => 0,
            };
            match position(&key, &list, toward, mode == 2, search < 0) {
                Some(i) => {
                    let vertical = match &table {
                        V::Area(_, a) => a.c1 == a.c2,
                        V::Array(a) => a.full.1 == 1,
                        _ => true,
                    };
                    let (row, col) = if vertical {
                        (Some(i), None)
                    } else {
                        (None, Some(i))
                    };
                    slice(e, &results, row, col)
                }
                None => match args.get(3) {
                    None | Some(Node::Missing) => missing(),
                    Some(node) => e.eval(node, cx),
                },
            }
        }
        _ => {
            let horizontal = name == "HLOOKUP";
            let n = check!(arg(e, 2, 1.0)?);
            let approximate = match args.get(3) {
                None => true,
                Some(node) => check!(to_bool(&scalar(e, node, cx)?)),
            };
            if n < 1.0 {
                return Ok(V::err("#VALUE!"));
            }
            let (first_row, first_col) = if horizontal {
                (Some(0), None)
            } else {
                (None, Some(0))
            };
            let keys = slice(e, &table, first_row, first_col)?;
            let keys = vector(e, &keys)?;
            let found = if approximate {
                sorted(&key, &keys, false)
            } else {
                position(&key, &keys, 0, true, false)
            };
            let along = n as usize - 1;
            match found {
                Some(i) if horizontal => slice(e, &table, Some(along), Some(i)),
                Some(i) => slice(e, &table, Some(i), Some(along)),
                None => missing(),
            }
        }
    }
}
