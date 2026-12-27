//! Numeric, date and text functions evaluated on individual values.
use super::{Check, error, parse_number, string, to_bool, to_number, to_text, wildcard};
use crate::sheets::{
    book::Val,
    eval::{Engine, Eval, Stop, TEXT, number},
    format,
};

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
pub(super) fn single(e: &Engine, name: &str, v: &[Val]) -> Eval<Val> {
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
            Some(Val::Str(s)) => parse_number(s, date1904).ok_or_else(|| "#VALUE!".into()),
            Some(v) => to_number(v),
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
                Val::Str(s) => parse_number(s, date1904).map_or_else(value_error, number),
                other => number(get!(to_number(other))),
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
                other => get!(shown(get!(to_number(other)), &code, date1904)),
            })
        }
        "DATE" => {
            args(3, 3)?;
            let (mut y, m, d) = (get!(n(0, 0.0)), get!(n(1, 0.0)), get!(n(2, 0.0)));
            if (0.0..1900.0).contains(&y) {
                y += 1900.0;
            }
            if y.abs() > 10_000.0 || m.abs() > 1e6 || d.abs() > 1e7 {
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
