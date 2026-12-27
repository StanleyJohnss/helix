//! Worksheet functions.
use super::{
    book::{self, Rect, Val},
    eval::{Array, Context, Engine, Eval, Stop, TEXT, V, number, plain_number},
    format,
    formula::Node,
};
use std::{cmp::Ordering, rc::Rc};

type Check<T> = Result<T, Rc<str>>;

fn error(e: &str) -> Val {
    Val::Err(e.into())
}

fn string(s: impl AsRef<str>) -> Val {
    Val::Str(s.as_ref().into())
}

/// Numbers as people type them, including percents and ISO dates.
pub fn parse_number(text: &str, date1904: bool) -> Option<f64> {
    let mut t = text.trim();
    let negative = t.starts_with('-') || (t.starts_with('(') && t.ends_with(')'));
    if t.starts_with('(') && t.ends_with(')') {
        t = &t[1..t.len() - 1];
    }
    let t = t.strip_prefix('-').unwrap_or(t);
    let t = t.strip_prefix('$').unwrap_or(t);
    let (t, scale) = match t.strip_suffix('%') {
        Some(t) => (t.trim_end(), 0.01),
        None => (t, 1.0),
    };
    let grouped = t.contains(',')
        && t.split('.').next().is_some_and(|i| {
            i.split(',').enumerate().all(|(n, g)| {
                if n == 0 {
                    (1..=3).contains(&g.len())
                } else {
                    g.len() == 3
                }
            })
        });
    let plain = if grouped {
        t.replace(',', "")
    } else {
        t.to_owned()
    };
    if plain.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && let Ok(n) = plain.parse::<f64>()
        && n.is_finite()
    {
        return Some(if negative { -n } else { n } * scale);
    }
    book::parse_date(text.trim(), date1904)
}

pub fn to_number(v: &Val, date1904: bool) -> Check<f64> {
    match v {
        Val::Empty => Ok(0.0),
        Val::Num(n) => Ok(*n),
        Val::Bool(b) => Ok(f64::from(u8::from(*b))),
        Val::Str(s) => parse_number(s, date1904).ok_or_else(|| "#VALUE!".into()),
        Val::Err(e) => Err(e.clone()),
    }
}

pub fn to_text(v: &Val) -> String {
    match v {
        Val::Empty => String::new(),
        Val::Num(n) => plain_number(*n),
        Val::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Val::Str(s) => s.to_string(),
        Val::Err(e) => e.to_string(),
    }
}

fn to_bool(v: &Val) -> Check<bool> {
    match v {
        Val::Str(s) if s.eq_ignore_ascii_case("true") => Ok(true),
        Val::Str(s) if s.eq_ignore_ascii_case("false") => Ok(false),
        Val::Str(_) => Err("#VALUE!".into()),
        Val::Empty => Ok(false),
        Val::Num(n) => Ok(*n != 0.0),
        Val::Bool(b) => Ok(*b),
        Val::Err(e) => Err(e.clone()),
    }
}

/// Numbers sort before text, text before booleans. Text ignores case.
pub fn compare(a: &Val, b: &Val) -> Ordering {
    let zero = |other: &Val| match other {
        Val::Str(_) => string(""),
        Val::Bool(_) => Val::Bool(false),
        _ => Val::Num(0.0),
    };
    let rank = |v: &Val| match v {
        Val::Str(_) => 1,
        Val::Bool(_) => 2,
        _ => 0,
    };
    match (a, b) {
        (Val::Empty, Val::Empty) => Ordering::Equal,
        (Val::Empty, other) => compare(&zero(other), other),
        (other, Val::Empty) => compare(other, &zero(other)),
        (Val::Num(a), Val::Num(b)) => {
            // Excel compares to 15 significant digits.
            if (a - b).abs() <= a.abs().max(b.abs()) * 1e-15 {
                Ordering::Equal
            } else {
                a.total_cmp(b)
            }
        }
        (Val::Str(a), Val::Str(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
        (Val::Bool(a), Val::Bool(b)) => a.cmp(b),
        (a, b) => rank(a).cmp(&rank(b)),
    }
}

/// `*`, `?` and `~` escapes, ignoring case. Linear in the worst case times `*`.
fn wildcard(pattern: &str, text: &str) -> bool {
    // Excel's own limit on a pattern, which also bounds the matching work.
    if pattern.len() > 1024 {
        return false;
    }
    let mut parts = Vec::new();
    let mut chars = pattern.chars().flat_map(char::to_lowercase);
    while let Some(c) = chars.next() {
        parts.push(match c {
            '~' => (false, chars.next().unwrap_or('~')),
            '*' | '?' => (true, c),
            c => (false, c),
        });
    }
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        match parts.get(p) {
            Some((true, '*')) => {
                star = Some((p, t));
                p += 1;
            }
            Some(&(special, c)) if special || c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    (p, t) = (sp + 1, st + 1);
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    parts[p..].iter().all(|x| *x == (true, '*'))
}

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

/// Numbers of the arguments. Text and booleans count only when written
/// directly, not when they sit in a range.
fn numbers(e: &mut Engine, args: &[Node], cx: Context) -> Eval<Check<Vec<f64>>> {
    let mut out = Vec::new();
    for arg in args {
        let value = e.eval(arg, cx)?;
        let inside: Vec<Val> = match &value {
            V::Area(sheet, area) => e.filled(*sheet, *area)?.into_iter().map(|c| c.2).collect(),
            V::Array(a) => e.unroll(a)?.data.clone(),
            V::Val(v) => match to_number(v, e.book.date1904) {
                Ok(n) => {
                    out.push(n);
                    continue;
                }
                Err(x) => return Ok(Err(x)),
            },
            V::Missing => continue,
        };
        for v in inside {
            match v {
                Val::Num(n) => out.push(n),
                Val::Err(x) => return Ok(Err(x)),
                _ => {}
            }
        }
    }
    Ok(Ok(out))
}

fn values(e: &mut Engine, args: &[Node], cx: Context) -> Eval<Vec<(Val, bool)>> {
    let mut out = Vec::new();
    for arg in args {
        match e.eval(arg, cx)? {
            V::Area(sheet, area) => {
                out.extend(e.filled(sheet, area)?.into_iter().map(|c| (c.2, false)))
            }
            V::Array(a) => out.extend(e.unroll(&a)?.data.iter().map(|v| (v.clone(), false))),
            V::Val(v) => out.push((v, true)),
            V::Missing => {}
        }
    }
    Ok(out)
}

fn scalar(e: &mut Engine, node: &Node, cx: Context) -> Eval<Val> {
    let value = e.eval(node, cx)?;
    e.scalar(&value, cx)
}

macro_rules! check {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(x) => return Ok(V::Val(Val::Err(x))),
        }
    };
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

fn mean(all: &[f64]) -> Val {
    if all.is_empty() {
        error("#DIV/0!")
    } else {
        number(all.iter().sum::<f64>() / all.len() as f64)
    }
}

fn conditional(e: &mut Engine, name: &str, args: &[Node], cx: Context) -> Eval<V> {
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

fn lookup(e: &mut Engine, name: &str, args: &[Node], cx: Context) -> Eval<V> {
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

fn ymd(serial: f64, date1904: bool) -> Check<(i64, i64, i64)> {
    format::date(serial, date1904)
        .map(|(y, m, d, _)| (y.into(), m.into(), d.into()))
        .ok_or_else(|| "#NUM!".into())
}

fn month_end(year: i64, month: i64, date1904: bool) -> Check<i64> {
    let serial = format::serial(year, month + 1, 0, date1904).ok_or("#NUM!")?;
    Ok(ymd(serial, date1904)?.2)
}

/// The same day `months` later, pulled back to the end of a shorter month.
fn add_months(serial: f64, months: f64, date1904: bool) -> Check<f64> {
    let (y, m, d) = ymd(serial, date1904)?;
    let months = m + months.clamp(-200_000.0, 200_000.0).trunc() as i64;
    let day = d.min(month_end(y, months, date1904)?);
    format::serial(y, months, day, date1904).ok_or_else(|| "#NUM!".into())
}

fn datedif(start: f64, end: f64, unit: &str, date1904: bool) -> Check<f64> {
    let (start, end) = (start.floor(), end.floor());
    if start > end {
        return Err("#NUM!".into());
    }
    let (y1, m1, d1) = ymd(start, date1904)?;
    let (y2, m2, d2) = ymd(end, date1904)?;
    let months = (y2 - y1) * 12 + m2 - m1 - i64::from(d2 < d1);
    let after = |months: i64| add_months(start, months as f64, date1904);
    Ok(match unit.to_ascii_uppercase().as_str() {
        "D" => end - start,
        "M" => months as f64,
        "Y" => (months / 12) as f64,
        "YM" => (months % 12) as f64,
        "YD" => end - after(months / 12 * 12)?,
        "MD" => end - after(months)?,
        _ => return Err("#NUM!".into()),
    })
}

fn chars(v: &Val) -> Vec<char> {
    to_text(v).chars().collect()
}

/// `TEXT` of a number. A date outside the calendar is an error.
fn shown(x: f64, code: &str, date1904: bool) -> Check<String> {
    if format::is_date(code) && format::date(x, date1904).is_none() {
        return Err("#VALUE!".into());
    }
    Ok(format::number(x, code, date1904))
}

const SINGLE: [&str; 28] = [
    "ABS",
    "INT",
    "SQRT",
    "MOD",
    "POWER",
    "ROUND",
    "ROUNDUP",
    "ROUNDDOWN",
    "TRUNC",
    "NOT",
    "LEN",
    "LEFT",
    "RIGHT",
    "MID",
    "TRIM",
    "UPPER",
    "LOWER",
    "EXACT",
    "REPT",
    "SUBSTITUTE",
    "FIND",
    "SEARCH",
    "VALUE",
    "TEXT",
    "DATE",
    "YEAR",
    "MONTH",
    "DAY",
];
const DATES: [&str; 4] = ["EDATE", "EOMONTH", "DATEDIF", "PMT"];

/// The functions that work on single values.
fn single(e: &Engine, name: &str, v: &[Val]) -> Eval<Val> {
    let date1904 = e.book.date1904;
    let count = v.len();
    let args = |min: usize, max: usize| {
        if (min..=max).contains(&count) {
            Ok(())
        } else {
            Err(Stop::Unsupported)
        }
    };
    // Looking at errors rather than passing them on.
    match name {
        "ISNUMBER" | "ISTEXT" | "ISBLANK" | "ISERROR" | "ISNA" | "ISLOGICAL" => {
            args(1, 1)?;
            return Ok(Val::Bool(match name {
                "ISNUMBER" => matches!(v[0], Val::Num(_)),
                "ISTEXT" => matches!(v[0], Val::Str(_)),
                "ISBLANK" => v[0] == Val::Empty,
                "ISERROR" => matches!(v[0], Val::Err(_)),
                "ISNA" => v[0] == error("#N/A"),
                _ => matches!(v[0], Val::Bool(_)),
            }));
        }
        _ => {}
    }
    // An error argument must not stand in for a function that is not here.
    if !SINGLE.contains(&name) && !DATES.contains(&name) {
        return Err(Stop::Unsupported);
    }
    if let Some(x) = v.iter().find(|v| matches!(v, Val::Err(_))) {
        return Ok(x.clone());
    }
    macro_rules! get {
        ($value:expr) => {
            match $value {
                Ok(value) => value,
                Err(x) => return Ok(Val::Err(x)),
            }
        };
    }
    let n = |i: usize, default: f64| -> Check<f64> {
        match v.get(i) {
            None => Ok(default),
            Some(v) => to_number(v, date1904),
        }
    };
    let value_error = || error("#VALUE!");
    Ok(match name {
        "ABS" => {
            args(1, 1)?;
            number(get!(n(0, 0.0)).abs())
        }
        "INT" => {
            args(1, 1)?;
            number(get!(n(0, 0.0)).floor())
        }
        "SQRT" => {
            args(1, 1)?;
            number(get!(n(0, 0.0)).sqrt())
        }
        "MOD" => {
            args(2, 2)?;
            let (a, b) = (get!(n(0, 0.0)), get!(n(1, 0.0)));
            if b == 0.0 {
                return Ok(error("#DIV/0!"));
            }
            // Binary noise must not decide the quotient, as in 0.3 / 0.1.
            // Whole numbers divide exactly, with the sign of the divisor.
            if a.fract() == 0.0 && b.fract() == 0.0 {
                let rest = a % b;
                let turned = rest != 0.0 && (rest < 0.0) != (b < 0.0);
                return Ok(number(if turned { rest + b } else { rest }));
            }
            let quotient = a / b;
            let near = quotient.round();
            let whole = if (quotient - near).abs() <= near.abs() * 1e-15 {
                near
            } else {
                quotient.floor()
            };
            let rest = a - b * whole;
            number(if rest.abs() <= a.abs() * 1e-15 {
                0.0
            } else {
                rest
            })
        }
        "POWER" => {
            args(2, 2)?;
            number(get!(n(0, 0.0)).powf(get!(n(1, 0.0))))
        }
        "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "TRUNC" => {
            args(1, 2)?;
            let x = get!(n(0, 0.0));
            let places = get!(n(1, 0.0)).clamp(-300.0, 300.0).trunc() as i32;
            number(if name == "ROUND" {
                format::round(x, places)
            } else {
                let scale = 10f64.powi(places);
                // Cancel binary noise before cutting, keeping 15 digits.
                let scaled: f64 = format!("{:.14e}", x * scale).parse().unwrap_or(x * scale);
                let cut = if name == "ROUNDUP" {
                    scaled.abs().ceil()
                } else {
                    scaled.abs().floor()
                };
                format::round(cut.copysign(x) / scale, places)
            })
        }
        "NOT" => {
            args(1, 1)?;
            Val::Bool(!get!(to_bool(&v[0])))
        }
        "LEN" => {
            args(1, 1)?;
            Val::Num(chars(&v[0]).len() as f64)
        }
        "LEFT" | "RIGHT" => {
            args(1, 2)?;
            let text = chars(&v[0]);
            let take = get!(n(1, 1.0));
            if take < 0.0 {
                return Ok(value_error());
            }
            let take = (take as usize).min(text.len());
            let out = if name == "LEFT" {
                &text[..take]
            } else {
                &text[text.len() - take..]
            };
            string(out.iter().collect::<String>())
        }
        "MID" => {
            args(3, 3)?;
            let text = chars(&v[0]);
            let (start, take) = (get!(n(1, 1.0)), get!(n(2, 0.0)));
            if start < 1.0 || take < 0.0 {
                return Ok(value_error());
            }
            let from = (start as usize - 1).min(text.len());
            let to = from.saturating_add(take as usize).min(text.len());
            string(text[from..to].iter().collect::<String>())
        }
        "TRIM" => {
            args(1, 1)?;
            let text = to_text(&v[0]);
            let words: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
            string(words.join(" "))
        }
        "UPPER" => {
            args(1, 1)?;
            string(to_text(&v[0]).to_uppercase())
        }
        "LOWER" => {
            args(1, 1)?;
            string(to_text(&v[0]).to_lowercase())
        }
        "EXACT" => {
            args(2, 2)?;
            Val::Bool(to_text(&v[0]) == to_text(&v[1]))
        }
        "REPT" => {
            args(2, 2)?;
            let (text, times) = (to_text(&v[0]), get!(n(1, 0.0)));
            if times < 0.0 || (text.len() as f64) * times > TEXT as f64 {
                return Ok(value_error());
            }
            string(if text.is_empty() {
                text
            } else {
                text.repeat(times as usize)
            })
        }
        "SUBSTITUTE" => {
            args(3, 4)?;
            let (text, old, new) = (to_text(&v[0]), to_text(&v[1]), to_text(&v[2]));
            if old.is_empty() {
                return Ok(string(text));
            }
            let found = text.matches(old.as_str()).count();
            if text.len() + found.saturating_mul(new.len()) > TEXT * 4 {
                return Ok(value_error());
            }
            string(match v.get(3) {
                None => text.replace(&old, &new),
                Some(_) => {
                    let which = get!(n(3, 1.0));
                    if which < 1.0 {
                        return Ok(value_error());
                    }
                    match text.match_indices(old.as_str()).nth(which as usize - 1) {
                        Some((at, _)) => {
                            format!("{}{new}{}", &text[..at], &text[at + old.len()..])
                        }
                        None => text,
                    }
                }
            })
        }
        "FIND" | "SEARCH" => {
            args(2, 3)?;
            let (needle, hay) = (to_text(&v[0]), chars(&v[1]));
            let start = get!(n(2, 1.0));
            if start < 1.0 || start as usize > hay.len() + 1 {
                return Ok(value_error());
            }
            let from = start as usize - 1;
            let rest: String = hay[from..].iter().collect();
            let found = if name == "FIND" {
                rest.find(&needle).map(|at| rest[..at].chars().count())
            } else if !needle.contains(['*', '?', '~']) {
                let lower = rest.to_lowercase();
                let at = lower.find(&needle.to_lowercase());
                at.map(|at| lower[..at].chars().count())
            } else if hay.len() <= 2_000 {
                let pattern = format!("{needle}*");
                (0..=hay.len() - from)
                    .find(|&i| wildcard(&pattern, &hay[from + i..].iter().collect::<String>()))
            } else {
                return Err(Stop::Unsupported);
            };
            found.map_or_else(value_error, |i| Val::Num((from + i + 1) as f64))
        }
        "VALUE" => {
            args(1, 1)?;
            match &v[0] {
                Val::Bool(_) => value_error(),
                other => number(get!(to_number(other, date1904))),
            }
        }
        "TEXT" => {
            args(2, 2)?;
            let code = to_text(&v[1]);
            string(match &v[0] {
                Val::Bool(_) => to_text(&v[0]),
                Val::Str(s) => match parse_number(s, date1904) {
                    Some(x) => get!(shown(x, &code, date1904)),
                    None => format::text(s, &code),
                },
                other => get!(shown(get!(to_number(other, date1904)), &code, date1904)),
            })
        }
        "DATE" => {
            args(3, 3)?;
            let (mut y, m, d) = (get!(n(0, 0.0)), get!(n(1, 0.0)), get!(n(2, 0.0)));
            if (0.0..1900.0).contains(&y) {
                y += 1900.0;
            }
            if !(0.0..10_000.0).contains(&y) || m.abs() > 1e6 || d.abs() > 1e7 {
                return Ok(error("#NUM!"));
            }
            let serial = format::serial(y as i64, m.floor() as i64, d.floor() as i64, date1904);
            serial.map_or_else(|| error("#NUM!"), Val::Num)
        }
        "YEAR" | "MONTH" | "DAY" => {
            args(1, 1)?;
            let (y, m, d) = get!(ymd(get!(n(0, 0.0)), date1904));
            Val::Num(match name {
                "YEAR" => y,
                "MONTH" => m,
                _ => d,
            } as f64)
        }
        "EDATE" | "EOMONTH" => {
            args(2, 2)?;
            let (from, months) = (get!(n(0, 0.0)).floor(), get!(n(1, 0.0)));
            let moved = get!(add_months(from, months, date1904));
            if name == "EDATE" {
                Val::Num(moved)
            } else {
                let (y, m, d) = get!(ymd(moved, date1904));
                Val::Num(moved + (get!(month_end(y, m, date1904)) - d) as f64)
            }
        }
        "DATEDIF" => {
            args(3, 3)?;
            number(get!(datedif(
                get!(n(0, 0.0)),
                get!(n(1, 0.0)),
                &to_text(&v[2]),
                date1904
            )))
        }
        "PMT" => {
            args(3, 5)?;
            let (rate, periods, present) = (get!(n(0, 0.0)), get!(n(1, 0.0)), get!(n(2, 0.0)));
            let (future, due) = (get!(n(3, 0.0)), get!(n(4, 0.0)) != 0.0);
            if periods == 0.0 {
                return Ok(error("#NUM!"));
            }
            number(if rate == 0.0 {
                -(present + future) / periods
            } else {
                let growth = (1.0 + rate).powf(periods);
                let early = if due { 1.0 + rate } else { 1.0 };
                -(present * growth + future) * rate / ((growth - 1.0) * early)
            })
        }
        _ => return Err(Stop::Unsupported),
    })
}

/// One value where a list of them would need an array formula.
fn one(e: &mut Engine, node: &Node, cx: Context) -> Eval<Val> {
    let value = e.eval(node, cx)?;
    match &value {
        V::Array(a) if a.data.len() > 1 => Err(Stop::Unsupported),
        V::Area(_, area) if cx.array && area.size() > 1 => Err(Stop::Unsupported),
        _ => e.scalar(&value, cx),
    }
}

fn offset(e: &mut Engine, args: &[Node], cx: Context) -> Eval<V> {
    if !(3..=5).contains(&args.len()) {
        return Err(Stop::Unsupported);
    }
    let (sheet, base) = match e.eval(&args[0], cx)? {
        V::Area(sheet, base) => (sheet, base),
        V::Val(Val::Err(x)) => return Ok(V::Val(Val::Err(x))),
        _ => return Ok(V::err("#VALUE!")),
    };
    let own = [
        i64::from(base.r2 - base.r1 + 1),
        i64::from(base.c2 - base.c1 + 1),
    ];
    let mut n = [0, 0, own[0], own[1]];
    for (slot, node) in n.iter_mut().zip(&args[1..]) {
        if !matches!(node, Node::Missing) {
            *slot = check!(to_number(&one(e, node, cx)?, e.book.date1904))
                .clamp(-2e9, 2e9)
                .trunc() as i64;
        }
    }
    let span = |first: u32, by: i64, size: i64, max: u32| {
        let start = i64::from(first) + by;
        // A negative size reaches up or left from the start.
        let (a, b) = match size.signum() {
            1 => (start, start + size - 1),
            -1 => (start + size + 1, start),
            _ => return None,
        };
        (a >= 1 && b <= i64::from(max)).then_some((a as u32, b as u32))
    };
    let rows = span(base.r1, n[0], n[2], book::ROWS);
    let cols = span(base.c1, n[1], n[3], book::COLS);
    Ok(match (rows, cols) {
        (Some(r), Some(c)) => V::Area(sheet, Rect::new((r.0, c.0), (r.1, c.1))),
        _ => V::err("#REF!"),
    })
}

/// Aggregates that leave out other subtotals and, from 101 up, hidden rows.
fn subtotal(e: &mut Engine, args: &[Node], cx: Context) -> Eval<V> {
    let [code, ranges @ ..] = args else {
        return Err(Stop::Unsupported);
    };
    let code = check!(to_number(&one(e, code, cx)?, e.book.date1904)) as i64;
    let (kind, visible) = (code % 100, code > 100);
    if ranges.is_empty() || !(1..=11).contains(&kind) || !matches!(code - kind, 0 | 100) {
        return Ok(V::err("#VALUE!"));
    }
    let book = e.book;
    let (mut all, mut filled) = (Vec::new(), 0u64);
    for node in ranges {
        let V::Area(s, area) = e.eval(node, cx)? else {
            return Ok(V::err("#VALUE!"));
        };
        let sheet = &book.sheets[s];
        let hidden = |r: u32| sheet.heights.get(&r) == Some(&0.0);
        // Below 100 Excel leaves out filtered rows but keeps hidden ones,
        // and the two look alike here.
        let hides = sheet.heights.range(area.r1..=area.r2).any(|h| *h.1 == 0.0);
        if !visible && hides {
            return Err(Stop::Unsupported);
        }
        for (r, c, value) in e.filled(s, area)? {
            let nested = sheet.cells.get(&(r, c)).is_some_and(|cell| {
                sheet
                    .text_formula(r, c, cell)
                    .is_some_and(|f| f.to_ascii_uppercase().contains("SUBTOTAL("))
            });
            if nested || hidden(r) {
                continue;
            }
            filled += 1;
            match value {
                Val::Num(n) => all.push(n),
                Val::Err(x) if kind != 3 && kind != 2 => return Ok(V::Val(Val::Err(x))),
                _ => {}
            }
        }
    }
    let count = all.len() as f64;
    let spread = |sample: bool| {
        let by = count - f64::from(u8::from(sample));
        if by <= 0.0 {
            return error("#DIV/0!");
        }
        let average = all.iter().sum::<f64>() / count;
        number(all.iter().map(|x| (x - average).powi(2)).sum::<f64>() / by)
    };
    let root = |v: Val| match v {
        Val::Num(n) => number(n.sqrt()),
        other => other,
    };
    Ok(V::Val(match kind {
        1 => mean(&all),
        2 => Val::Num(count),
        3 => Val::Num(filled as f64),
        4 => number(all.iter().copied().reduce(f64::max).unwrap_or(0.0)),
        5 => number(all.iter().copied().reduce(f64::min).unwrap_or(0.0)),
        6 if all.is_empty() => Val::Num(0.0),
        6 => number(all.iter().product()),
        7 => root(spread(true)),
        8 => root(spread(false)),
        9 => number(all.iter().fold(0.0, |a, b| a + b)),
        10 => spread(true),
        _ => spread(false),
    }))
}

pub fn call(e: &mut Engine, name: &str, args: &[Node], cx: Context) -> Eval<V> {
    let first = args.first();
    Ok(match name {
        "IF" => {
            if !(1..=3).contains(&args.len()) || cx.array {
                return Err(Stop::Unsupported);
            }
            let test = check!(to_bool(&scalar(e, &args[0], cx)?));
            match args.get(if test { 1 } else { 2 }) {
                Some(Node::Missing) => V::num(0.0),
                Some(node) => e.eval(node, cx)?,
                None => V::Val(Val::Bool(test)),
            }
        }
        "IFS" => {
            if !args.len().is_multiple_of(2) || cx.array {
                return Err(Stop::Unsupported);
            }
            for pair in args.chunks(2) {
                if check!(to_bool(&scalar(e, &pair[0], cx)?)) {
                    return e.eval(&pair[1], cx);
                }
            }
            V::err("#N/A")
        }
        "IFERROR" | "IFNA" => {
            let [value, other] = args else {
                return Err(Stop::Unsupported);
            };
            if cx.array {
                return Err(Stop::Unsupported);
            }
            let result = e.eval(value, cx)?;
            match e.scalar(&result, cx)? {
                Val::Err(x) if name == "IFERROR" || &*x == "#N/A" => e.eval(other, cx)?,
                _ => result,
            }
        }
        "SUM" | "AVERAGE" | "MIN" | "MAX" | "PRODUCT" | "MEDIAN" | "STDEV" | "STDEV.S" => {
            let mut all = check!(numbers(e, args, cx)?);
            V::Val(match name {
                "SUM" => number(all.iter().fold(0.0, |a, b| a + b)),
                "PRODUCT" if all.is_empty() => Val::Num(0.0),
                "PRODUCT" => number(all.iter().product()),
                "AVERAGE" => mean(&all),
                "MIN" => number(all.iter().copied().reduce(f64::min).unwrap_or(0.0)),
                "MAX" => number(all.iter().copied().reduce(f64::max).unwrap_or(0.0)),
                "MEDIAN" if all.is_empty() => error("#NUM!"),
                "MEDIAN" => {
                    all.sort_by(f64::total_cmp);
                    let mid = all.len() / 2;
                    let low = all[(all.len() - 1) / 2];
                    number((low + all[mid]) / 2.0)
                }
                _ if all.len() < 2 => error("#DIV/0!"),
                _ => {
                    let average = all.iter().sum::<f64>() / all.len() as f64;
                    let squares: f64 = all.iter().map(|x| (x - average).powi(2)).sum();
                    number((squares / (all.len() - 1) as f64).sqrt())
                }
            })
        }
        "COUNT" => {
            let all = values(e, args, cx)?;
            V::num(
                all.iter()
                    .filter(|(v, direct)| match v {
                        Val::Num(_) => true,
                        Val::Bool(_) => *direct,
                        Val::Str(s) => *direct && parse_number(s, e.book.date1904).is_some(),
                        _ => false,
                    })
                    .count() as f64,
            )
        }
        "COUNTA" => V::num(values(e, args, cx)?.len() as f64),
        "AND" | "OR" => {
            let mut all = Vec::new();
            for (v, direct) in values(e, args, cx)? {
                match v {
                    Val::Str(_) if !direct => {}
                    v => all.push(check!(to_bool(&v))),
                }
            }
            if all.is_empty() {
                V::err("#VALUE!")
            } else if name == "AND" {
                V::Val(Val::Bool(all.iter().all(|b| *b)))
            } else {
                V::Val(Val::Bool(all.iter().any(|b| *b)))
            }
        }
        "COUNTIF" | "COUNTIFS" | "SUMIF" | "SUMIFS" | "AVERAGEIF" | "AVERAGEIFS" | "MAXIFS"
        | "MINIFS" => conditional(e, name, args, cx)?,
        "SUMPRODUCT" => {
            let inner = Context { array: true, ..cx };
            let mut values = Vec::new();
            for arg in args {
                match e.eval(arg, inner)? {
                    V::Val(Val::Err(x)) => return Ok(V::Val(Val::Err(x))),
                    value => values.push(value),
                }
            }
            let grids = e.aligned(&values)?;
            let Some(full) = grids.first().map(|g| g.full) else {
                return Err(Stop::Unsupported);
            };
            if grids.iter().any(|g| g.full != full) {
                return Ok(V::err("#VALUE!"));
            }
            let rows = grids.iter().map(|g| g.rows).max().unwrap_or(1);
            let cols = grids.iter().map(|g| g.cols).max().unwrap_or(1);
            e.spend((rows.saturating_mul(cols)) as u64)?;
            // The last row and column held also count for all that follow.
            let times = |i: usize, held: usize, all: usize| {
                if i + 1 == held { all - i } else { 1 }
            };
            let mut sum = 0.0;
            for r in 0..rows {
                for c in 0..cols {
                    let mut product = 1.0;
                    for g in &grids {
                        product *= match g.at(r, c) {
                            Val::Num(n) => *n,
                            Val::Err(x) => return Ok(V::Val(Val::Err(x.clone()))),
                            _ => 0.0,
                        };
                    }
                    sum += product * (times(r, rows, full.0) * times(c, cols, full.1)) as f64;
                }
            }
            V::num(sum)
        }
        "VLOOKUP" | "HLOOKUP" | "XLOOKUP" | "INDEX" | "MATCH" => lookup(e, name, args, cx)?,
        "INDIRECT" => {
            if !(1..=2).contains(&args.len()) {
                return Err(Stop::Unsupported);
            }
            let text = one(e, &args[0], cx)?;
            if let Some(style) = args.get(1) {
                // R1C1 text is not read.
                if !check!(to_bool(&one(e, style, cx)?)) {
                    return Err(Stop::Unsupported);
                }
            }
            match text {
                Val::Err(x) => V::Val(Val::Err(x)),
                text => e.indirect(&to_text(&text), cx)?,
            }
        }
        "OFFSET" => offset(e, args, cx)?,
        "ROWS" | "COLUMNS" => {
            let [arg] = args else {
                return Err(Stop::Unsupported);
            };
            let (rows, cols) = match e.eval(arg, cx)? {
                V::Area(_, a) => (a.r2 - a.r1 + 1, a.c2 - a.c1 + 1),
                V::Array(a) => (a.full.0 as u32, a.full.1 as u32),
                V::Val(Val::Err(x)) => return Ok(V::Val(Val::Err(x))),
                _ => (1, 1),
            };
            V::num(f64::from(if name == "ROWS" { rows } else { cols }))
        }
        "ROW" | "COLUMN" => {
            let area = match args {
                [] => Rect::one(cx.row, cx.col),
                [arg] => match e.eval(arg, cx)? {
                    V::Area(_, a) => a,
                    V::Val(Val::Err(x)) => return Ok(V::Val(Val::Err(x))),
                    _ => return Ok(V::err("#VALUE!")),
                },
                _ => return Err(Stop::Unsupported),
            };
            let (from, to) = if name == "ROW" {
                (area.r1, area.r2)
            } else {
                (area.c1, area.c2)
            };
            // Each of several numbers needs an array formula.
            if cx.array && from != to {
                return Err(Stop::Unsupported);
            }
            V::num(f64::from(from))
        }
        "SUBTOTAL" => subtotal(e, args, cx)?,
        "CONCAT" | "CONCATENATE" | "TEXTJOIN" => {
            let mut out = Vec::new();
            let (mut delimiter, mut skip, mut rest) = (String::new(), false, args);
            if name == "TEXTJOIN" {
                let [d, ignore, tail @ ..] = args else {
                    return Err(Stop::Unsupported);
                };
                let separator = scalar(e, d, cx)?;
                if matches!(separator, Val::Err(_)) {
                    return Ok(V::Val(separator));
                }
                delimiter = to_text(&separator);
                skip = check!(to_bool(&scalar(e, ignore, cx)?));
                rest = tail;
            }
            let mut length = 0;
            for arg in rest {
                let value = e.eval(arg, cx)?;
                let items = match &value {
                    // Blank cells count as empty strings.
                    V::Area(..) if name != "CONCATENATE" => e.grid(&value)?.data.clone(),
                    _ => vec![e.scalar(&value, cx)?],
                };
                for item in items {
                    if let Val::Err(x) = item {
                        return Ok(V::Val(Val::Err(x)));
                    }
                    let text = to_text(&item);
                    if !(skip && text.is_empty()) {
                        length += text.len() + delimiter.len();
                        if length > TEXT {
                            return Ok(V::err("#VALUE!"));
                        }
                        out.push(text);
                    }
                }
            }
            V::str(out.join(&delimiter))
        }
        "LARGE" | "SMALL" => {
            let [range, k] = args else {
                return Err(Stop::Unsupported);
            };
            let mut all = check!(numbers(e, std::slice::from_ref(range), cx)?);
            let k = check!(to_number(&scalar(e, k, cx)?, e.book.date1904)).ceil();
            if k < 1.0 || k > all.len() as f64 {
                return Ok(V::err("#NUM!"));
            }
            all.sort_by(f64::total_cmp);
            if name == "LARGE" {
                all.reverse();
            }
            V::num(all[k as usize - 1])
        }
        "RANK" | "RANK.EQ" => {
            if !(2..=3).contains(&args.len()) {
                return Err(Stop::Unsupported);
            }
            let x = check!(to_number(&scalar(e, &args[0], cx)?, e.book.date1904));
            let all = check!(numbers(e, &args[1..2], cx)?);
            let ascending = match args.get(2) {
                Some(node) => check!(to_number(&scalar(e, node, cx)?, e.book.date1904)) != 0.0,
                None => false,
            };
            if !all.contains(&x) {
                return Ok(V::err("#N/A"));
            }
            let ahead = all
                .iter()
                .filter(|v| if ascending { **v < x } else { **v > x })
                .count();
            V::num((ahead + 1) as f64)
        }
        "NPV" => {
            let Some((rate, flows)) = args.split_first() else {
                return Err(Stop::Unsupported);
            };
            let rate = check!(to_number(&scalar(e, rate, cx)?, e.book.date1904));
            let flows = check!(numbers(e, flows, cx)?);
            let mut factor = 1.0;
            let total = flows.iter().fold(0.0, |total, flow| {
                factor *= 1.0 + rate;
                total + flow / factor
            });
            V::num(total)
        }
        "TODAY" | "NOW" => {
            if first.is_some() {
                return Err(Stop::Unsupported);
            }
            use chrono::{Datelike, Timelike};
            let now = e.now;
            let day = format::serial(
                now.year().into(),
                now.month().into(),
                now.day().into(),
                e.book.date1904,
            )
            .ok_or(Stop::Unsupported)?;
            let time = f64::from(now.num_seconds_from_midnight()) / 86_400.0;
            V::num(if name == "NOW" { day + time } else { day })
        }
        "TRUE" | "FALSE" if first.is_none() => V::Val(Val::Bool(name == "TRUE")),
        "NA" if first.is_none() => V::err("#N/A"),
        _ => {
            let values = args
                .iter()
                .map(|a| e.eval(a, cx))
                .collect::<Eval<Vec<_>>>()?;
            e.lift(&values, cx, &mut |e, v| single(e, name, v))?
        }
    })
}
