//! Match criteria across aligned ranges and aggregate the selected cells.
use super::{Check, compare, error, mean, parse_number, scalar, string, wildcard};
use crate::sheets::{
    book::{self, Rect, Val},
    eval::{Context, Engine, Eval, Stop, V, number},
    formula::Node,
};

struct Criterion {
    op: &'static str,
    value: Val,
    date1904: bool,
}

impl Criterion {
    fn new(v: &Val, date1904: bool) -> Self {
        let Val::Str(s) = v else {
            let value = if *v == Val::Empty {
                Val::Num(0.0)
            } else {
                v.clone()
            };
            return Self {
                op: "=",
                value,
                date1904,
            };
        };
        let (op, rest) = ["<=", ">=", "<>", "<", ">", "="]
            .iter()
            .find_map(|op| Some((*op, s.strip_prefix(op)?)))
            .unwrap_or(("=", s));
        let value = if rest.is_empty() {
            Val::Empty
        } else if let Some(n) = parse_number(rest, date1904) {
            Val::Num(n)
        } else if rest.eq_ignore_ascii_case("true") || rest.eq_ignore_ascii_case("false") {
            Val::Bool(rest.eq_ignore_ascii_case("true"))
        } else if book::ERRORS.contains(&rest) {
            error(rest)
        } else {
            string(rest)
        };
        Self {
            op,
            value,
            date1904,
        }
    }

    fn matches(&self, v: &Val) -> bool {
        let equal = match (&self.value, v) {
            (Val::Empty, v) => matches!(v, Val::Empty) || matches!(v, Val::Str(s) if s.is_empty()),
            (Val::Str(p), Val::Str(s)) => wildcard(p, s),
            (Val::Num(n), Val::Num(v)) => compare(&Val::Num(*n), &Val::Num(*v)).is_eq(),
            (Val::Num(n), Val::Str(s)) => {
                self.op != "<>" && parse_number(s, self.date1904) == Some(*n)
            }
            (a, b) => a == b,
        };
        match self.op {
            "=" => equal,
            "<>" => !equal,
            op => {
                let comparable = matches!(
                    (&self.value, v),
                    (Val::Num(_), Val::Num(_)) | (Val::Str(_), Val::Str(_))
                );
                let order = compare(v, &self.value);
                comparable
                    && match op {
                        "<" => order.is_lt(),
                        ">" => order.is_gt(),
                        "<=" => order.is_le(),
                        _ => order.is_ge(),
                    }
            }
        }
    }
}

/// Matching positions of `(range, criterion)` pairs inside a shape.
struct Selected {
    rows: usize,
    cols: usize,
    hits: Vec<bool>,
    /// Matching positions past the used range, which are all empty.
    beyond: u64,
}

fn select(e: &mut Engine, pairs: &[Node], cx: Context) -> Eval<Check<Selected>> {
    if pairs.is_empty() || !pairs.len().is_multiple_of(2) {
        return Err(Stop::Unsupported);
    }
    let mut ranges = Vec::new();
    for pair in pairs.chunks(2) {
        let range = e.eval(&pair[0], cx)?;
        if let V::Val(Val::Err(x)) = range {
            return Ok(Err(x));
        }
        let criterion = Criterion::new(&scalar(e, &pair[1], cx)?, e.book.date1904);
        ranges.push((range, criterion));
    }
    let size = |v: &V| match v {
        V::Area(_, a) => (u64::from(a.r2 - a.r1 + 1), u64::from(a.c2 - a.c1 + 1)),
        V::Array(a) => (a.full.0 as u64, a.full.1 as u64),
        _ => (1, 1),
    };
    let full = size(&ranges[0].0);
    if ranges.iter().any(|r| size(&r.0) != full) {
        return Ok(Err("#VALUE!".into()));
    }
    // The widest used part of any range covers every non-empty position.
    let (mut rows, mut cols) = (0, 0);
    for (range, _) in &ranges {
        let (r, c) = match range {
            V::Area(s, a) => e.extent(*s, *a),
            V::Array(a) => a.full,
            _ => (1, 1),
        };
        (rows, cols) = (rows.max(r), cols.max(c));
    }
    let empty = ranges.iter().all(|r| r.1.matches(&Val::Empty));
    let beyond = if empty {
        full.0 * full.1 - rows as u64 * cols as u64
    } else {
        0
    };
    let mut hits = Vec::new();
    for (i, (range, criterion)) in ranges.iter().enumerate() {
        let grid = match range {
            V::Area(s, a) => e.spread(*s, *a, rows, cols)?,
            other => e.grid(other)?,
        };
        e.spend(grid.data.len() as u64)?;
        if i == 0 {
            hits = grid.data.iter().map(|v| criterion.matches(v)).collect();
        } else {
            for (hit, v) in hits.iter_mut().zip(&grid.data) {
                *hit = *hit && criterion.matches(v);
            }
        }
    }
    Ok(Ok(Selected {
        rows,
        cols,
        hits,
        beyond,
    }))
}

/// The numbers of `target` at the selected positions.
fn picked(e: &mut Engine, target: &V, selected: &Selected) -> Eval<Check<Vec<f64>>> {
    let grid = match target {
        V::Area(sheet, area) => {
            let corner = Rect {
                r2: (area.r1 + (selected.rows.max(1) as u32) - 1).min(book::ROWS),
                c2: (area.c1 + (selected.cols.max(1) as u32) - 1).min(book::COLS),
                ..*area
            };
            e.spread(*sheet, corner, selected.rows, selected.cols)?
        }
        other => e.grid(other)?,
    };
    let mut out = Vec::new();
    for (v, hit) in grid.data.iter().zip(&selected.hits) {
        match v {
            Val::Num(n) if *hit => out.push(*n),
            Val::Err(x) if *hit => return Ok(Err(x.clone())),
            _ => {}
        }
    }
    Ok(Ok(out))
}

pub(super) fn conditional(e: &mut Engine, name: &str, args: &[Node], cx: Context) -> Eval<V> {
    let (target, selected) = match name {
        "COUNTIF" | "COUNTIFS" => {
            let s = check!(select(e, args, cx)?);
            let count = s.hits.iter().filter(|h| **h).count() as u64 + s.beyond;
            return Ok(V::num(count as f64));
        }
        "SUMIF" | "AVERAGEIF" => {
            if !(2..=3).contains(&args.len()) {
                return Err(Stop::Unsupported);
            }
            let selected = check!(select(e, &args[..2], cx)?);
            let target = e.eval(args.get(2).unwrap_or(&args[0]), cx)?;
            (target, selected)
        }
        _ => {
            let (first, rest) = args.split_first().ok_or(Stop::Unsupported)?;
            let selected = check!(select(e, rest, cx)?);
            (e.eval(first, cx)?, selected)
        }
    };
    if let V::Val(Val::Err(x)) = target {
        return Ok(V::Val(Val::Err(x)));
    }
    let all = check!(picked(e, &target, &selected)?);
    Ok(V::Val(match name {
        "SUMIF" | "SUMIFS" => number(all.iter().sum()),
        "MAXIFS" => number(all.iter().copied().reduce(f64::max).unwrap_or(0.0)),
        "MINIFS" => number(all.iter().copied().reduce(f64::min).unwrap_or(0.0)),
        _ => mean(&all),
    }))
}
