//! Excel number formats, producing the text a cell shows.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn builtin(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"$\"#,##0_);(\"$\"#,##0)",
        6 => "\"$\"#,##0_);[Red](\"$\"#,##0)",
        7 => "\"$\"#,##0.00_);(\"$\"#,##0.00)",
        8 => "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 | 27..=31 | 36 | 50..=54 | 57 | 58 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 | 32..=35 | 55 | 56 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        41 => "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)",
        42 => "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)",
        44 => "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => "General",
    }
}

/// Digits of a non-negative number rounded half away from zero at `places`
/// after the point, as (integer digits, fraction digits). Works from 15
/// significant digits, as Excel does, so 1.005 rounds up.
pub fn digits(x: f64, places: i32) -> (String, String) {
    let text = format!("{:.14e}", x.abs());
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let mut all: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    // Digit i has weight 10^(exponent - i). Keep down to 10^-places.
    let keep = exponent as i64 + places as i64 + 1;
    let mut point = exponent as i64 + 1;
    if keep < all.len() as i64 {
        let up = keep >= 0 && all[keep as usize] >= 5;
        all.truncate(keep.max(0) as usize);
        if up {
            let mut i = all.len();
            loop {
                if i == 0 {
                    all.insert(0, 1);
                    point += 1;
                    break;
                }
                i -= 1;
                all[i] = (all[i] + 1) % 10;
                if all[i] != 0 {
                    break;
                }
            }
        }
    }
    let digit = |i: i64| {
        let value = usize::try_from(i).ok().and_then(|i| all.get(i));
        char::from(b'0' + value.copied().unwrap_or(0))
    };
    let integer: String = (0..point.max(0)).map(digit).collect();
    let fraction = (0..places.max(0) as i64)
        .map(|i| digit(point + i))
        .collect();
    (integer.trim_start_matches('0').to_owned(), fraction)
}

pub fn round(x: f64, places: i32) -> f64 {
    if !x.is_finite() || places > 300 {
        return x;
    }
    let places = places.max(-310);
    let (integer, fraction) = digits(x, places);
    let text = format!("0{integer}.{fraction}0");
    let value: f64 = text.parse().unwrap_or(0.0);
    if x < 0.0 { -value } else { value }
}

/// The General format: at most 11 characters of precision.
pub fn general(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return "#NUM!".into();
    }
    // Most cells hold plain integers.
    if x.fract() == 0.0 && x.abs() < 1e11 {
        return (x as i64).to_string();
    }
    let exponent = x.abs().log10().floor() as i32;
    let trim = |s: String| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s
        }
    };
    let places = (9 - exponent.max(0)).max(0);
    let lost = exponent < -4 && (round(x, places) - x).abs() > x.abs() * 1e-9;
    if !(-9..11).contains(&exponent) || lost {
        let text = format!("{:.5e}", x);
        let (mantissa, e) = text.split_once('e').unwrap_or((&text, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        return format!(
            "{}E{}{:02}",
            trim(mantissa.to_owned()),
            if e < 0 { '-' } else { '+' },
            e.abs()
        );
    }
    let (integer, fraction) = digits(x, places);
    let integer = if integer.is_empty() { "0" } else { &integer };
    let out = trim(format!("{integer}.{fraction}"));
    if x < 0.0 && out != "0" {
        format!("-{out}")
    } else {
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Literal(String),
    Digit(char),
    Point,
    Comma,
    Percent,
    Slash,
    Exponent(bool),
    At,
    General,
    /// y m d h s runs; `'M'` is a minute once disambiguated.
    Date(char, usize),
    Elapsed(char, usize),
    Fraction(usize),
    AmPm(bool),
}

struct Section {
    tokens: Vec<Token>,
    condition: Option<(String, f64)>,
}

/// Parsed once per code, since every cell of a column asks again.
fn sections(code: &str) -> Rc<Vec<Section>> {
    thread_local! {
        static CACHE: RefCell<HashMap<String, Rc<Vec<Section>>>> = RefCell::default();
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some(found) = cache.get(code) {
            return found.clone();
        }
        if cache.len() >= 512 {
            cache.clear();
        }
        let parsed = Rc::new(split(code));
        cache.insert(code.to_owned(), parsed.clone());
        parsed
    })
}

fn split(code: &str) -> Vec<Section> {
    let chars: Vec<char> = code.chars().take(1024).collect();
    let mut out = vec![Section {
        tokens: Vec::new(),
        condition: None,
    }];
    let mut i = 0;
    let literal = |tokens: &mut Vec<Token>, text: &str| match tokens.last_mut() {
        Some(Token::Literal(last)) => last.push_str(text),
        _ => tokens.push(Token::Literal(text.to_owned())),
    };
    while i < chars.len() {
        let c = chars[i];
        let Some(section) = out.last_mut() else { break };
        let tokens = &mut section.tokens;
        let rest: String = chars[i..chars.len().min(i + 7)].iter().collect();
        let upper = rest.to_ascii_uppercase();
        i += 1;
        match c {
            ';' => out.push(Section {
                tokens: Vec::new(),
                condition: None,
            }),
            '"' => {
                let start = i;
                while i < chars.len() && chars[i] != '"' {
                    i += 1;
                }
                literal(tokens, &chars[start..i].iter().collect::<String>());
                i += 1;
            }
            '\\' | '!' => {
                if let Some(next) = chars.get(i) {
                    literal(tokens, &next.to_string());
                    i += 1;
                }
            }
            '_' => {
                literal(tokens, " ");
                i += 1;
            }
            '*' => i += 1,
            '[' => {
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                let inner: String = chars[start..i].iter().collect();
                i += 1;
                let lower = inner.to_ascii_lowercase();
                if let Some(currency) = inner.strip_prefix('$') {
                    literal(tokens, currency.split('-').next().unwrap_or_default());
                } else if let Some(first) = lower.chars().next()
                    && matches!(first, 'h' | 'm' | 's')
                    && lower.chars().all(|c| c == first)
                {
                    tokens.push(Token::Elapsed(first, lower.len()));
                } else if inner.starts_with(['<', '>', '=']) {
                    let split = inner
                        .find(|c: char| !matches!(c, '<' | '>' | '='))
                        .unwrap_or(inner.len());
                    if let Ok(value) = inner[split..].trim().parse() {
                        section.condition = Some((inner[..split].to_owned(), value));
                    }
                }
            }
            '0' | '#' | '?' => tokens.push(Token::Digit(c)),
            '.' => {
                let zeros = chars[i..].iter().take_while(|c| **c == '0').count();
                let seconds = tokens
                    .iter()
                    .rev()
                    .find(|t| !matches!(t, Token::Literal(_)))
                    .is_some_and(|t| matches!(t, Token::Date('s', _) | Token::Elapsed('s', _)));
                if seconds && zeros > 0 {
                    tokens.push(Token::Fraction(zeros.min(3)));
                    i += zeros;
                } else {
                    tokens.push(Token::Point);
                }
            }
            ',' => tokens.push(Token::Comma),
            '%' => tokens.push(Token::Percent),
            '/' => tokens.push(Token::Slash),
            '@' => tokens.push(Token::At),
            'E' | 'e' if matches!(chars.get(i), Some('+' | '-')) => {
                tokens.push(Token::Exponent(chars[i] == '+'));
                i += 1;
            }
            _ if upper.starts_with("GENERAL") => {
                tokens.push(Token::General);
                i += 6;
            }
            _ if upper.starts_with("AM/PM") => {
                tokens.push(Token::AmPm(false));
                i += 4;
            }
            _ if upper.starts_with("A/P") => {
                tokens.push(Token::AmPm(true));
                i += 2;
            }
            'y' | 'm' | 'd' | 'h' | 's' | 'Y' | 'M' | 'D' | 'H' | 'S' => {
                let lower = c.to_ascii_lowercase();
                let mut n = 1;
                while chars
                    .get(i)
                    .is_some_and(|c| c.to_ascii_lowercase() == lower)
                {
                    n += 1;
                    i += 1;
                }
                tokens.push(Token::Date(lower, n));
            }
            other => literal(tokens, &other.to_string()),
        }
    }
    for section in &mut out {
        minutes(&mut section.tokens);
    }
    out
}

/// `m` means minutes right after hours or right before seconds.
fn minutes(tokens: &mut [Token]) {
    let dates: Vec<usize> = (0..tokens.len())
        .filter(|i| matches!(tokens[*i], Token::Date(..) | Token::Elapsed(..)))
        .collect();
    for (k, &i) in dates.iter().enumerate() {
        let Token::Date('m', n) = tokens[i] else {
            continue;
        };
        let near = |j: Option<&usize>, unit: char| {
            j.is_some_and(
                |j| matches!(&tokens[*j], Token::Date(c, _) | Token::Elapsed(c, _) if *c == unit),
            )
        };
        if n <= 2
            && (near(k.checked_sub(1).and_then(|k| dates.get(k)), 'h')
                || near(dates.get(k + 1), 's'))
        {
            tokens[i] = Token::Date('M', n);
        }
    }
}

pub fn is_date(code: &str) -> bool {
    sections(code).first().is_some_and(|s| {
        s.tokens
            .iter()
            .any(|t| matches!(t, Token::Date(..) | Token::Elapsed(..)))
    })
}

pub fn is_percent(code: &str) -> bool {
    sections(code)
        .first()
        .is_some_and(|s| s.tokens.contains(&Token::Percent))
}

/// The day after December 31, 9999 in the workbook's date system.
fn date_limit(date1904: bool) -> i64 {
    if date1904 { 2_957_004 } else { 2_958_466 }
}

/// Year, month, day and weekday (0 is Sunday) of a serial date.
pub fn date(serial: f64, date1904: bool) -> Option<(i32, u32, u32, u32)> {
    use chrono::{Datelike, Duration, NaiveDate};
    if !(0.0..date_limit(date1904) as f64).contains(&serial) {
        return None;
    }
    let mut days = serial.floor() as i64;
    // Excel's 1900 calendar has a February 29 that never happened.
    let base = if date1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else {
        let weekday = ((days + 6) % 7) as u32;
        match days {
            0 => return Some((1900, 1, 0, weekday)),
            60 => return Some((1900, 2, 29, weekday)),
            1..60 => days += 1,
            _ => {}
        }
        NaiveDate::from_ymd_opt(1899, 12, 30)?
    };
    let day = base.checked_add_signed(Duration::days(days))?;
    let weekday = if !date1904 && serial < 61.0 {
        ((serial as i64 + 6) % 7) as u32
    } else {
        day.weekday().num_days_from_sunday()
    };
    Some((day.year(), day.month(), day.day(), weekday))
}

/// The serial of a calendar date. Months and days may overflow, as in DATE().
pub fn serial(year: i64, month: i64, day: i64, date1904: bool) -> Option<f64> {
    use chrono::NaiveDate;
    let months = year.checked_mul(12)?.checked_add(month.checked_sub(1)?)?;
    let year = i32::try_from(months.div_euclid(12)).ok()?;
    let first = NaiveDate::from_ymd_opt(year, months.rem_euclid(12) as u32 + 1, 1)?;
    let base = if date1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)?
    };
    let mut start = (first - base).num_days();
    if !date1904 && first < NaiveDate::from_ymd_opt(1900, 3, 1)? {
        start -= 1;
    }
    let out = start.checked_add(day.checked_sub(1)?)?;
    (0..date_limit(date1904))
        .contains(&out)
        .then_some(out as f64)
}

fn format_date(x: f64, tokens: &[Token], date1904: bool) -> Option<String> {
    let places = tokens
        .iter()
        .find_map(|t| match t {
            Token::Fraction(n) => Some(*n as u32),
            _ => None,
        })
        .unwrap_or(0);
    let scale = 10i64.pow(places);
    if !(0.0..date_limit(date1904) as f64).contains(&x) {
        return None;
    }
    let ticks = (x * 86_400.0 * scale as f64).round() as i64;
    let (day, rest) = (ticks / (86_400 * scale), ticks % (86_400 * scale));
    let (year, month, dom, weekday) = date(day as f64, date1904)?;
    let (hour, minute, second) = (
        rest / (3600 * scale),
        rest / (60 * scale) % 60,
        rest / scale % 60,
    );
    let ampm = tokens.iter().any(|t| matches!(t, Token::AmPm(_)));
    let mut out = String::new();
    let pad = |v: i64, n: usize| format!("{v:0width$}", width = n.min(2));
    for token in tokens {
        match token {
            Token::Date('y', n) if *n <= 2 => out.push_str(&format!("{:02}", year % 100)),
            Token::Date('y', _) => out.push_str(&year.to_string()),
            Token::Date('m', n) => {
                let name = MONTHS[(month as usize).clamp(1, 12) - 1];
                match n {
                    1 | 2 => out.push_str(&pad(month as i64, *n)),
                    3 => out.push_str(&name[..3]),
                    5 => out.push_str(&name[..1]),
                    _ => out.push_str(name),
                }
            }
            Token::Date('d', n) => match n {
                1 | 2 => out.push_str(&pad(dom as i64, *n)),
                3 => out.push_str(&DAYS[weekday as usize % 7][..3]),
                _ => out.push_str(DAYS[weekday as usize % 7]),
            },
            Token::Date('h', n) => {
                let shown = if ampm { (hour + 11) % 12 + 1 } else { hour };
                out.push_str(&pad(shown, *n));
            }
            Token::Date('M', n) => out.push_str(&pad(minute, *n)),
            Token::Date('s', n) => out.push_str(&pad(second, *n)),
            Token::Elapsed(unit, n) => {
                let size = match unit {
                    'h' => 3600,
                    'm' => 60,
                    _ => 1,
                };
                out.push_str(&format!("{:0n$}", ticks / (size * scale)));
            }
            Token::Fraction(n) => {
                out.push_str(&format!(".{:0n$}", ticks % scale));
            }
            Token::AmPm(short) => out.push_str(match (hour < 12, short) {
                (true, false) => "AM",
                (false, false) => "PM",
                (true, true) => "A",
                (false, true) => "P",
            }),
            Token::Literal(text) => out.push_str(text),
            Token::Slash => out.push('/'),
            Token::Point => out.push('.'),
            Token::Comma => out.push(','),
            _ => {}
        }
    }
    Some(out)
}

/// Fills the integer placeholders from the right. Literals keep their places.
fn integer(tokens: &[Token], mut value: String, grouped: bool) -> String {
    let slots = tokens
        .iter()
        .filter(|t| matches!(t, Token::Digit(_)))
        .count();
    let zeros = tokens
        .iter()
        .skip_while(|t| !matches!(t, Token::Digit('0')))
        .filter(|t| matches!(t, Token::Digit(_)))
        .count()
        .min(64);
    while value.len() < zeros {
        value.insert(0, '0');
    }
    let mut digits: Vec<char> = value.chars().collect();
    let mut out: Vec<char> = Vec::new();
    let mut count = 0;
    let mut push = |out: &mut Vec<char>, c: char| {
        if grouped && count > 0 && count % 3 == 0 && c != ' ' {
            out.push(',');
        }
        out.push(c);
        count += 1;
    };
    let mut seen = 0;
    for token in tokens.iter().rev() {
        match token {
            Token::Digit(kind) => {
                seen += 1;
                match digits.pop() {
                    Some(d) => push(&mut out, d),
                    None if *kind == '?' => push(&mut out, ' '),
                    None => {}
                }
                if seen == slots {
                    while let Some(d) = digits.pop() {
                        push(&mut out, d);
                    }
                }
            }
            Token::Literal(text) => out.extend(text.chars().rev()),
            Token::Percent => out.push('%'),
            _ => {}
        }
    }
    out.iter().rev().collect()
}

fn fraction(x: f64, tokens: &[Token], slash: usize) -> String {
    let is_digit = |t: &Token| matches!(t, Token::Digit(_));
    // The numerator is the last run of placeholders before the slash.
    let mut start = slash;
    while start > 0 && is_digit(&tokens[start - 1]) {
        start -= 1;
    }
    let after = &tokens[slash + 1..];
    let places = after.iter().take_while(|t| is_digit(t)).count();
    let fixed: String = match after.first() {
        Some(Token::Literal(t)) => t.chars().take_while(char::is_ascii_digit).collect(),
        _ => String::new(),
    };
    let whole = tokens[..start].iter().any(is_digit);
    let mut int = if whole { x.trunc() } else { 0.0 };
    let part = x - int;
    let (mut num, mut den) = (0.0, 1.0);
    if let Ok(d) = fixed.parse::<f64>()
        && d > 0.0
    {
        den = d;
        num = (part * d).round();
    } else {
        let max = 10u32.pow(places.clamp(1, 4) as u32) - 1;
        let mut best = f64::MAX;
        for d in 1..=max {
            let n = (part * d as f64).round();
            let error = (part - n / d as f64).abs();
            if error < best - 1e-12 {
                (best, num, den) = (error, n, d as f64);
            }
        }
    }
    if whole && num >= den {
        int += 1.0;
        num -= den;
    }
    let mut out = String::new();
    if whole && (int != 0.0 || num == 0.0) {
        out.push_str(&format!("{int:.0}"));
    }
    for token in &tokens[..start] {
        if let Token::Literal(t) = token {
            out.push_str(t);
        }
    }
    if num != 0.0 || !whole {
        out.push_str(&format!("{num:.0}/{den:.0}"));
    }
    out.trim().to_owned()
}

fn scientific(x: f64, tokens: &[Token], at: usize, plus: bool) -> String {
    let is_digit = |t: &Token| matches!(t, Token::Digit(_));
    let point = tokens[..at].iter().position(|t| *t == Token::Point);
    let lead = tokens[..point.unwrap_or(at)]
        .iter()
        .filter(|t| is_digit(t))
        .count()
        .clamp(1, 15) as i32;
    let places = point.map_or(0, |p| tokens[p..at].iter().filter(|t| is_digit(t)).count()) as i32;
    let width = tokens[at..].iter().filter(|t| is_digit(t)).count();
    let mut exponent = if x == 0.0 {
        0
    } else {
        x.abs().log10().floor() as i32
    };
    // Engineering notation keeps the exponent a multiple of the lead digits.
    exponent = if lead > 1 {
        exponent.div_euclid(lead) * lead
    } else {
        exponent
    };
    let mut mantissa = round(x / 10f64.powi(exponent), places.min(20));
    if mantissa.abs() >= 10f64.powi(lead) {
        exponent += lead;
        mantissa = round(x / 10f64.powi(exponent), places.min(20));
    }
    let (int, frac) = digits(mantissa, places.min(20));
    let int = if int.is_empty() { "0".into() } else { int };
    let dot = if places > 0 { "." } else { "" };
    let sign = match (exponent < 0, plus) {
        (true, _) => "-",
        (false, true) => "+",
        _ => "",
    };
    format!("{int}{dot}{frac}E{sign}{:0width$}", exponent.abs())
}

fn format_number(x: f64, tokens: &[Token]) -> String {
    let literal_only = !tokens.iter().any(|t| {
        matches!(
            t,
            Token::Digit(_) | Token::General | Token::At | Token::Slash
        )
    });
    if literal_only
        || tokens
            .iter()
            .any(|t| matches!(t, Token::General | Token::At))
    {
        return tokens
            .iter()
            .map(|t| match t {
                Token::General | Token::At => general(x),
                Token::Literal(s) => s.clone(),
                Token::Percent => "%".into(),
                _ => String::new(),
            })
            .collect();
    }
    let percent = tokens.iter().filter(|t| **t == Token::Percent).count();
    let mut x = x * 100f64.powi(percent.min(8) as i32);
    if let Some(at) = tokens.iter().position(|t| matches!(t, Token::Exponent(_))) {
        let plus = matches!(tokens[at], Token::Exponent(true));
        return scientific(x, tokens, at, plus);
    }
    if let Some(slash) = tokens.iter().position(|t| *t == Token::Slash)
        && tokens[..slash].iter().any(|t| matches!(t, Token::Digit(_)))
    {
        return fraction(x, tokens, slash);
    }
    let last = tokens
        .iter()
        .rposition(|t| matches!(t, Token::Digit(_)))
        .unwrap_or(0);
    // Commas after the last placeholder, or before the point, scale by 1000.
    let point = tokens.iter().position(|t| *t == Token::Point);
    let int_end = point.unwrap_or(tokens.len());
    let int_last = tokens[..int_end]
        .iter()
        .rposition(|t| matches!(t, Token::Digit(_)));
    let mut scale = tokens[last + 1..]
        .iter()
        .take_while(|t| **t == Token::Comma)
        .count();
    if point.is_some()
        && let Some(i) = int_last
        && i != last
    {
        scale += tokens[i + 1..]
            .iter()
            .take_while(|t| **t == Token::Comma)
            .count();
    }
    x /= 1000f64.powi(scale.min(8) as i32);
    let first = tokens[..int_end]
        .iter()
        .position(|t| matches!(t, Token::Digit(_)));
    let grouped = matches!((first, int_last), (Some(a), Some(b))
        if tokens[a..b].contains(&Token::Comma));
    let places = point.map_or(0, |p| {
        tokens[p..]
            .iter()
            .filter(|t| matches!(t, Token::Digit(_)))
            .count()
    });
    let (int, frac) = digits(x, places.min(30) as i32);
    let mut head: Vec<Token> = tokens[..int_end].to_vec();
    head.retain(|t| *t != Token::Comma);
    let mut out = if head.iter().any(|t| matches!(t, Token::Digit(_))) {
        integer(&head, int, grouped)
    } else {
        let literals: String = head
            .iter()
            .map(|t| match t {
                Token::Literal(s) => s.as_str(),
                Token::Percent => "%",
                _ => "",
            })
            .collect();
        literals + &int
    };
    if let Some(point) = point {
        out.push('.');
        let mut digits = frac.chars();
        let mut tail = String::new();
        // Optional placeholders drop trailing zeros.
        let mut pending = String::new();
        for token in &tokens[point + 1..] {
            match token {
                Token::Digit(kind) => {
                    let d = digits.next().unwrap_or('0');
                    if d != '0' || *kind == '0' {
                        tail.push_str(&pending);
                        pending.clear();
                        tail.push(d);
                    } else {
                        pending.push(if *kind == '?' { ' ' } else { '0' });
                    }
                }
                Token::Literal(s) => {
                    tail.push_str(&pending.replace('0', ""));
                    pending.clear();
                    tail.push_str(s);
                }
                Token::Percent => {
                    tail.push_str(&pending.replace('0', ""));
                    pending.clear();
                    tail.push('%');
                }
                _ => {}
            }
        }
        tail.push_str(&pending.replace('0', ""));
        out.push_str(&tail);
    }
    out
}

fn holds(condition: &(String, f64), x: f64) -> bool {
    let (op, v) = (condition.0.as_str(), condition.1);
    match op {
        "<" => x < v,
        "<=" => x <= v,
        ">" => x > v,
        ">=" => x >= v,
        "<>" => x != v,
        _ => x == v,
    }
}

pub fn number(x: f64, code: &str, date1904: bool) -> String {
    if code.is_empty() || code.eq_ignore_ascii_case("general") {
        return general(x);
    }
    let all = sections(code);
    let numeric = &all[..all.len().min(3)];
    let conditional = numeric.iter().any(|s| s.condition.is_some());
    let (index, minus) = if conditional {
        let found = numeric
            .iter()
            .position(|s| s.condition.as_ref().is_some_and(|c| holds(c, x)));
        let index = found.unwrap_or_else(|| {
            numeric
                .iter()
                .position(|s| s.condition.is_none())
                .unwrap_or(numeric.len() - 1)
        });
        (index, x < 0.0 && numeric[index].condition.is_none())
    } else if numeric.len() >= 2 && x < 0.0 {
        (1, false)
    } else if numeric.len() == 3 && x == 0.0 {
        (2, false)
    } else {
        (0, x < 0.0)
    };
    let tokens = &numeric[index].tokens;
    if tokens
        .iter()
        .any(|t| matches!(t, Token::Date(..) | Token::Elapsed(..)))
    {
        return format_date(x, tokens, date1904).unwrap_or_else(|| "########".into());
    }
    let out = format_number(x.abs(), tokens);
    let out = if minus { format!("-{out}") } else { out };
    out.trim().to_owned()
}

/// Text passes through unless the format has a section for it.
pub fn text(value: &str, code: &str) -> String {
    if !code.contains('@') {
        return value.to_owned();
    }
    let all = sections(code);
    let section = if all.len() >= 4 { &all[3] } else { &all[0] };
    if !section.tokens.contains(&Token::At) {
        return value.to_owned();
    }
    let out: String = section
        .tokens
        .iter()
        .map(|t| match t {
            Token::At => value,
            Token::Literal(s) => s,
            _ => "",
        })
        .collect();
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_look_like_excel() {
        for (x, code, expected) in [
            (1234567.891, "#,##0.00", "1,234,567.89"),
            (0.1234, "0.0%", "12.3%"),
            (-5.0, "#,##0;[Red](#,##0)", "(5)"),
            (-5.0, "0.00", "-5.00"),
            (0.0, "0;-0;\"zero\"", "zero"),
            (1234.5, "\"$\"#,##0.00", "$1,234.50"),
            (1234.5, "[$€-407] #,##0", "€ 1,235"),
            (1234.5, "#,##0.00 [$₽-419]", "1,234.50 ₽"),
            (1.005, "0.00", "1.01"),
            (12_345_678.0, "#,##0.0,,\"M\"", "12.3M"),
            (5.0, "000-00", "000-05"),
            (0.5, "#.##", ".5"),
            (12345.678, "0.00E+00", "1.23E+04"),
            (0.000123, "##0.0E+0", "123.0E-6"),
            (2.5, "# ?/?", "2 1/2"),
            (0.3333, "# ??/??", "1/3"),
            (1.25, "?/4", "5/4"),
            (1234.0, "_(\"$\"* #,##0.00_)", "$1,234.00"),
            (45000.0, "m/d/yyyy", "3/15/2023"),
            (45000.5, "yyyy-mm-dd hh:mm", "2023-03-15 12:00"),
            (45000.75, "h:mm AM/PM", "6:00 PM"),
            (45000.0, "dddd, mmmm d, yyyy", "Wednesday, March 15, 2023"),
            (1.5, "[h]:mm:ss", "36:00:00"),
            (0.0012, "mm:ss.0", "01:43.7"),
            (60.0, "d-mmm-yy", "29-Feb-00"),
            (1.0, "yyyy-mm-dd", "1900-01-01"),
            (-1.0, "yyyy", "########"),
            (150.0, "[<100]0;0.0", "150.0"),
        ] {
            assert_eq!(number(x, code, false), expected, "{x} {code}");
        }
        assert_eq!(number(0.0, "yyyy-mm-dd", true), "1904-01-01");
    }

    #[test]
    fn general_and_text() {
        for (x, expected) in [
            (1.0 / 3.0, "0.333333333"),
            (0.1 + 0.2, "0.3"),
            (123456789012.0, "1.23457E+11"),
            (-42.0, "-42"),
            (1e-10, "1E-10"),
            (0.0000001, "0.0000001"),
        ] {
            assert_eq!(general(x), expected);
        }
        assert_eq!(text("a", "0;0;0;\"<\"@\">\""), "<a>");
        assert_eq!(text("a", "0.00"), "a");
        assert!(is_date("dd/mm/yy") && !is_date("0.00") && is_percent("0%"));
        assert_eq!(serial(1900, 1, 1, false), Some(1.0));
        assert_eq!(serial(2023, 3, 15, false), Some(45000.0));
    }
}
