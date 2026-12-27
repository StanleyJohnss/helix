//! Worksheet function dispatch, argument coercion and shared aggregates.
use super::{
    book::{self, Rect, Val},
    eval::{Context, Engine, Eval, Stop, TEXT, V, number, plain_number},
    format,
    formula::Node,
};
use std::cmp::Ordering;
use std::rc::Rc;

macro_rules! check {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(x) => return Ok(V::Val(Val::Err(x))),
        }
    };
}

mod criteria;
mod lookup;
mod single;

use criteria::conditional;
use lookup::lookup;
use single::single;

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

fn mean(all: &[f64]) -> Val {
    if all.is_empty() {
        error("#DIV/0!")
    } else {
        number(all.iter().sum::<f64>() / all.len() as f64)
    }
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
